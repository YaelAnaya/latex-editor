# M0-03 findings: latexmk Build, incremental snapshot and shell-escape

Issue: #4 · Status: **macOS done.** Findings 1 and 3 were decided and recorded in ADR-0011 and TRD §5. Throwaway spike; nothing here is production code.

## What was built

```text
spikes/m0-03-latexmk-build/runner/      # Rust crate `build-runner`
├── src/magic.rs      # `% !TEX root` / `% !TEX program` (allowlisted engines), Main Document resolution
├── src/snapshot.rs   # Project Folder → <build>/src by SHA-256, limits, retry on mutation (ADR-0012)
├── src/process.rs    # process group, bounded output, timeout, cancel = SIGTERM → SIGKILL to the group
├── src/logparse.rs   # diagnostics from the TeX log; location only when the log states it
├── src/lib.rs        # closed argv, sanitized env, build(), Artifact promotion + manifest
└── tests/latex.rs    # integration tests against the installed TeX Live
tests/fixtures/{biber,build-error,malicious-rc,shell-escape,minted}/   # new fixtures
```

```text
build(request)
  snapshot::sync(Project Folder → build/src)        # copies only changed files, keeps _latex-editor-out
  latexmk <closed argv>  cwd=build/src  env_clear + allowlist
  parse <job>.log → diagnostics
  if exit 0 and %PDF-: copy PDF + SyncTeX → artifacts/<buildId>/ + manifest.json
```

Closed argv (pdfLaTeX, shell-escape off; the product always adds `-cd`, see finding 3):

```text
latexmk -norc -pdf -synctex=1 -interaction=nonstopmode -file-line-error -halt-on-error
        -outdir=_latex-editor-out -latexoption=-no-shell-escape main.tex
```

Environment: `PATH=<texbin>:/usr/bin:/bin`, `openout_any=p`, `shell_escape=f|p`, `LANG`, `max_print_line=10000`, `HOME`, `USER`. Nothing else is inherited.

## Versions

TeX Live 2026 (MacTeX 2026.0324, `mactex-no-gui`): latexmk 4.88, pdfTeX 1.40.29, XeTeX 0.999998, LuaHBTeX 1.24.0, BibTeX 0.99e, biber 2.21, SyncTeX 1.5, minted v3. macOS 27.2.1 arm64, Rust 1.100.1.

## Results

**21/21 (8 unit + 13 against real TeX Live)** ([`reports/runner-tests-macos-arm64.log`](reports/runner-tests-macos-arm64.log))

| Check | Result |
|---|---|
| pdfLaTeX + BibTeX, multi-file: PDF + SyncTeX + manifest (4 entries) | pass, 1.4 s cold |
| Biber (biblatex `backend=biber`) | pass, 2.4 s (see finding 2) |
| XeLaTeX and LuaLaTeX with the Unicode/CRLF/emoji fixture | pass; pdfLaTeX fails on U+1F600 as expected |
| Located error in an included file | `chapters/broken.tex:3: Undefined control sequence.` |
| Malicious `.latexmkrc` (writes a marker, hijacks `$pdflatex`) | not executed (`-norc`), no markers |
| `\write18{touch …}` with shell-escape off / restricted | `runsystem(…)...disabled.` / `...disabled (restricted).`, no marker |
| minted v3, off / restricted | fails (`minted executable is unavailable or disabled`) / **builds** |
| Unicode and spaces in Project Folder and Main Document names | pass |
| Main Document in a subdirectory | needs `-cd` (finding 3) |
| Reads outside the snapshot | **succeed** (finding 1) |
| Writes outside the snapshot (`\openout` abs and `../`) | refused: `Not writing to … (openout_any = p)` |
| Cancel after 2 s (`\def\x{\x}\x`) | `canceled` in 2 003 ms; no latexmk/pdftex left |
| Timeout 3 s | `failed` in 3 004 ms |
| Snapshot: `.git` and symlinks skipped, limits enforced, aux files survive | pass (unit) |
| Grandchild that ignores SIGTERM is killed on cancel | pass (unit) |

### Incremental Build (ADR-0012)

| Build | Time | latexmk passes |
|---|---|---|
| Cold (pdfLaTeX + BibTeX, multi-file) | 1 386 ms | 5 rules run |
| After editing one chapter (1 file copied, 3 unchanged) | 431 ms | 1 |
| No change | 50 ms | 0 (latexmk: up to date) |

The first LuaLaTeX Build on a machine took **10.6 s** (luaotfload builds its font cache); later ones took 0.7 s. The first-Build timeout and progress UI must allow for that.

### Restricted shell-escape allowlist (TeX Live 2026)

`shell_escape_commands = bibtex, bibtex8, extractbb, gregorio, kpsewhich, l3sys-query, latexminted, makeindex, memoize-extract.pl, memoize-extract.py, repstopdf, r-mpost, texosquery-jre8`

`latexminted` (minted v3) and `repstopdf` (restricted epstopdf) are in it, which matches ADR-0015. Some entries run interpreters on project content (`latexminted` is Python, `memoize-extract.py`, `texosquery-jre8` needs Java). Restricted mode is narrower than full shell-escape, but it still runs code. That supports ADR-0015's requirement of Trust plus a second confirmation.

## Findings

1. **Kpathsea can't confine reads.** With `openin_any=p` set, TeX Live 2026 still reads absolute paths, `../` paths and dotfiles. This holds for both `\input` and `\openin`; the same thing happened when running pdfLaTeX directly, outside latexmk. A Trusted Project can therefore pull any file the user can read into its PDF (for example `\input{/Users/<name>/.ssh/config}`). Writes *are* confined by `openout_any=p`: the output directory lives inside the snapshot for that reason, so the issue's "absolute `-outdir`" became a relative one. The runner no longer sets `openin_any`, so it doesn't look like a protection it isn't. This fits ADR-0011, where a Build only runs with Trust, and TRD §5, "the snapshot is not a sandbox". **Accepted for v1.0 and recorded in ADR-0011 and TRD §5.**
2. **The universal `biber` binary in TeX Live 2026 doesn't start on macOS 27.** It unpacks its native slice with `/usr/bin/lipo -extract_family <arch> -output …`, and the macOS 27 Command Line Tools `lipo` no longer accepts those options. It fails with `extracting arm64 binary with lipo failed`. Extracting the slice once with `lipo <biber> -thin arm64 -o <dir>/biber` and putting `<dir>` first on PATH works (biber 2.21). The tests do exactly this (`Toolchain.extra_path`). Toolchain detection (M1) has to run `biber --version`, not just check that the file exists. It should then offer this fallback or a clear "Biber is broken in this distribution" diagnosis. Report upstream (biber/MacTeX).
3. **A Main Document in a subdirectory needs `-cd`.** With cwd at the snapshot root, `thesis/main.tex` can't find `\input{chapters/intro}`, because TeX resolves paths from cwd, not from the main file. With `-cd` (cwd is the Main Document's directory) it builds, and so does `\input{../shared/macros}`. TRD §5 said "do not change cwd implicitly". **Decided: cwd is always the Main Document's directory (`-cd`); TRD §5 updated.** That's what people get from other LaTeX tools, and it changes nothing for a root-level Main Document. Side effects: the out dir moves to `<main dir>/_latex-editor-out`, and `openout_any=p` blocks writes into sibling directories (`../`). M0-04 must map SyncTeX paths relative to that directory.
4. **latexmk 4.88 has no `-no-shell-escape` or `-shell-restricted` options.** It passes them to every engine through `-latexoption=…`. This is simpler than TRD's fixed `-pdflatex=<template>` and keeps the engine command at latexmk's defaults. The env var `shell_escape=f|p` is a second layer.
5. **latexmk doesn't accept `--` as an end-of-options marker** ("Bad options specified"). The runner prefixes `./` to a Main Document whose name starts with `-`. Main Document paths are already validated project-relative paths.
6. **latexmk needs `USER`** in the environment; without it every run prints a Perl "uninitialized value" warning on stderr. It's passed through with `HOME`.
7. **The same error can show up twice in the log.** A missing `\input` file produces `! LaTeX Error: File … not found.` (with `l.15` but no file) plus `./thesis/main.tex:15: Emergency stop.` The parser keeps both and invents no file for the first one. The product can merge errors that share a line number.

## Not covered

- Windows (Job Objects, Perl wrappers, `.exe` search in cwd) and Linux runs.
- Wiring `% !TEX root/program` into `build()` (unit-tested in `magic.rs`; the product's Build service does this).
- "Clean and rebuild", concurrent Builds of the same Main Document, snapshot of 1 000+ files (M9 performance).
