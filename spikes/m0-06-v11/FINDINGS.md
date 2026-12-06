# M0-06 findings — MathLive, tabular serializer, BibTeX parser and Git (v1.1)

Issue: #13 · Status: **macOS done.** Finding 1 needs an owner decision (CSP change, recorded below as the recommendation). Throwaway spike; nothing here is production code.

## What was built

```text
spikes/m0-06-v11/
├── Cargo.toml                 # own workspace (the root excludes spikes/)
├── bib/                       # Rust crate `bibspan`: conservative, lossless BibTeX parser + span edits
│   ├── src/lib.rs
│   └── tests/bib.rs           # round trip, edits, CRLF/Unicode, real BibTeX ground truth, biblatex comparison
├── git/                       # Rust crate `gitpolicy`: Git CLI runner with a validated policy
│   ├── src/lib.rs             # env, -c overrides, flags, config inspection, allowlist, scoped ops
│   ├── src/porcelain.rs       # `status --porcelain=v2 -z --branch` parser
│   └── tests/                 # policy.rs (real git, traps with controls), env_injection.rs, common/
├── web/                       # Vite + MathLive page, tabular serializer (TS), vitest + Playwright WebKit
│   ├── src/main.ts            # MathLive config (local fonts, no sounds) + two rejected CSP shims
│   ├── src/table.ts           # deterministic tabular serializer
│   ├── src/equation.ts        # wrappers, package warnings, placeholder guard
│   ├── scripts/serve.mjs      # serves dist/ with the Tauri CSP (or a variant) per document
│   ├── tests/                 # vitest: serializer goldens + real pdflatex (+ Ghostscript text check)
│   └── e2e/mathlive.spec.ts   # Playwright WebKit: CSP, fonts, getValue → pdflatex
├── scripts/run-all.sh         # runs everything, writes reports/
└── reports/                   # logs, mathlive-webkit.json, screenshots, environment.txt
```

Run: `spikes/m0-06-v11/scripts/run-all.sh` (needs `pnpm install` in `web/` and the Playwright WebKit browser). Every Git repository, including the `git-unborn` fixture, is created at test time in a temp dir with `git init`; no fixture was added under `tests/fixtures/`.

## Versions

macOS 27.2.1 arm64, Rust 1.100.1, Node 24.21.0, pnpm 12.6.0, Git 2.55.0 (Homebrew), TeX Live 2026 (pdfTeX 1.40.29, BibTeX 0.99e), Ghostscript 10.08.0, Playwright 1.65.1 (WebKit). See [`reports/environment.txt`](reports/environment.txt).

New dependencies, all at least 14 days old on 2026-12-05 (checked against the registries; `web/pnpm-workspace.yaml` sets `minimumReleaseAge: 20160` so pnpm enforces it for transitive packages too):

| Package | Version | Published | Use |
|---|---|---|---|
| mathlive | 0.111.4 | 2026-10-31 | equation editor (MIT) |
| vite | 8.3.8 | 2026-11-11 | spike build; the app pins 8.4.1, which was 3 days old |
| vitest | 5.1.1 | 2026-11-18 | as the app |
| @playwright/test | 1.65.1 | 2026-11-13 | as the app |
| typescript / @types/node | 7.0.2 / 24.19.2 | 2026-07-08 / 2026-10-09 | as the app |
| biblatex (Rust, dev only) | 0.12.0 | 2026-06-05 | comparison with the maintained alternative |
| tempfile (Rust, dev only) | 3.27.0 | 2026-03-11 | already in the root lockfile |

The first resolution pulled five transitive npm packages younger than 14 days (postcss 8.5.34, source-map-js 1.3.0, tinybench 6.2.5, tinyexec 1.4.0, @types/estree 1.0.11); the `minimumReleaseAge` setting resolved them to older versions. The product should set the same in the root `pnpm-workspace.yaml`. All Rust crates in `Cargo.lock` were published before 2026-11-21.

## Results

**Total: 68/68 pass** (13 bibspan + 17 gitpolicy + 31 vitest + 7 Playwright).

**MathLive in WebKit with the Tauri CSP: 7/7** ([`reports/web-playwright-webkit-macos-arm64.log`](reports/web-playwright-webkit-macos-arm64.log), [`reports/mathlive-webkit.json`](reports/mathlive-webkit.json))

| Check | Result |
|---|---|
| No remote loads: every request same-origin; 20 KaTeX `.woff2` fonts served from `/mathlive/fonts/` (296 KB) | pass |
| No `eval`/`new Function` needed (`script-src 'self'` only); MathLive's own CSS uses constructable stylesheets, which CSP does not block | pass |
| **Tauri CSP as-is** (`style-src 'self'`): typing, virtual keyboard, rendering | **600+ `style-src-attr` violations per session (612 in the recorded run); layout collapses** (probe formula 341×43 px instead of 436×94; [screenshot](reports/mathlive-tauri-csp.png)) — finding 1 |
| Tauri CSP + `style-src-attr 'unsafe-inline'`: zero violations ([screenshot](reports/mathlive-attr-csp.png)) | pass |
| Rejected: createHTML shim → constructable stylesheet: zero violations, identical geometry for 131 boxes, but the formula stays hidden ([screenshot](reports/mathlive-stylesheet-shim-rejected.png)) | pass (asserts the failure) |
| Rejected: createHTML shim → CSSOM in a microtask: also hidden ([screenshot](reports/mathlive-microtask-shim-rejected.png)) | pass (asserts the failure) |
| `Object.prototype` frozen (Tauri `freezePrototype: true`): no page errors | pass |
| Control: a relative `fontsDirectory` triggers `fetch(<bundle>, {method: "HEAD"})`, blocked by the Tauri `connect-src` | pass — finding 2 |
| `getValue` output compiled with real pdflatex: 9 cases × 4 formats | all complete formulas compile with `latex-expanded` — finding 3 |

**Tabular serializer: 28/28 + equation helpers 3/3** ([`reports/web-vitest-macos-arm64.log`](reports/web-vitest-macos-arm64.log))

| Check | Result |
|---|---|
| Each of `& % $ # _ { } ~ ^ \` escaped (plus `< > \|`), character by character, no double escaping | pass |
| Goldens: booktabs + header + caption + label; grid; plain with/without header | pass |
| Deterministic (same and cloned model → identical bytes) | pass |
| Limits: 50×20 accepted, 51 rows / 21 columns rejected; ragged rows, newlines (text and raw cells), invalid labels rejected | pass |
| Warnings: booktabs package, raw cells, non-Latin characters | pass |
| **Real pdflatex**: tricky table in all three styles compiles, and Ghostscript text extraction finds every cell's original text in the PDF (T1) | pass |
| Compiles with the default OT1 encoding too | pass |
| Control: without the `{}` guard a first-column `*star` cell silently loses its `*` | pass — finding 5 |
| Emoji cell: warning, and pdflatex fails as expected | pass — finding 6 |

**BibTeX parser: 13/13** ([`reports/bib-tests-macos-arm64.log`](reports/bib-tests-macos-arm64.log))

| Check | Result |
|---|---|
| Lossless tiling: item spans concatenate to the input byte for byte (LF, CRLF, BOM, broken file, empty, junk-only, `@`, `@article{`) | pass |
| Tricky file: `@string` (brace and paren), `@preamble` with `#`, `@comment` with nested braces and without braces, nested braces, quotes with `{"}`, `#` concatenation, numbers, month macros, unknown types (`@software`, `@dataset(…)`), unknown fields, junk with stray braces, `doi:` keys, Unicode keys and values, no-field entry, trailing comma, `%`-prefixed entry | 8/8 entries, 0 errors |
| `@string`/month resolution (`acm # { Press}` → `ACM Press`, `"19" # "84"` → `1984`, `may` → `May`) | pass |
| Broken entry kept verbatim as an Error item; parsing recovers at the next line-initial `@` | pass |
| Duplicate keys reported case-insensitively | pass |
| Edits (set, add, remove first/middle/last/only, rename, append): bytes outside the edit range identical; CRLF files gain no bare LF; new text copies the indentation and line ending; append keeps the original file as a prefix; collision and invalid key/braces rejected | pass |
| **Ground truth**: real BibTeX (`\nocite{*}`, plain.bst) produces exactly the parser's keys, before and after a batch of edits on the CRLF variant, with no BibTeX errors | pass |
| biblatex 0.12 comparison (see decision) | recorded |

**Git policy: 17/17** ([`reports/git-tests-macos-arm64.log`](reports/git-tests-macos-arm64.log)). Every trap has a control: plain Git with the same HOME must trigger it first.

| Check | Control (plain git) | Policy |
|---|---|---|
| `.git/hooks`: pre-commit, prepare-commit-msg, commit-msg, post-commit, post-index-change | all run; `--no-verify` still runs post-commit and post-index-change | none run |
| `core.hooksPath = evil-hooks` in repo config | hooks run | none run (classified Neutralized) |
| `core.fsmonitor = <script>` | runs on `status` | does not run on status/diff/add/commit |
| `filter.evil.clean/smudge` + `.gitattributes` | clean runs on `add` | repo **blocked** for status/diff/stage/commit; bypassing the guard, the filter does run (finding 10) |
| `diff.evil.textconv` + `diff.external` | both run on `diff` | neither runs (Neutralized) |
| `include.path` → file with `core.fsmonitor` | runs | repo blocked; even bypassing the guard, the `-c` override wins over the include |
| `commit.gpgSign = true` + `gpg.program = <script>` | runs on commit | does not run; commit unsigned |
| Inherited `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT/KEY/VALUE`, `GIT_EXTERNAL_DIFF`, `GIT_DIR` | hijack an inheriting git | cleared (`env_clear`) |
| Classification: `core.worktree`, `merge.*.driver`, unknown keys → Block; `core.sshCommand`, `core.pager`, `remote.*.uploadpack`, `alias.*` → Neutralized; remote/branch URLs → Safe | — | pass |
| Allowlist: `fetch`, `push`, `clone ext::…`, `ls-remote`, `submodule`, config writes, `-c`/`--exec-path` injection → NotAllowed; relative Git path rejected | — | pass |
| Unborn (policy `init` and plain `git init` fixture `git-unborn`): status `(initial)`, staged diff, unstage keeps the file, empty history, first commit | — | pass |
| Parent repo: discovery (`prefix = papers/thesis/`), status only inside the Project Folder with project-relative paths, scoped history, commit blocked when something is staged outside | — | pass |
| Porcelain v2 `-z` on real output: rename with newline + CJK in the name, tab/quotes, modified, unmerged `UU`, detached HEAD; commit refused during a merge | — | pass |
| Commit without identity → `NoIdentity` | — | pass |

## Decisions

### MathLive (M7-02)

**Use MathLive 0.111.4 as a local web component**, configured as:

- Fonts copied into the build (`/mathlive/fonts/*.woff2`, a 20-line Vite plugin) and `MathfieldElement.fontsDirectory` set to an **absolute** URL (`new URL("/mathlive/fonts/", location.href)`). Sounds off (`soundsDirectory = null`), so nothing else is fetched. `default-src 'self'` covers the fonts; no `font-src` change.
- Read the value with `getValue("latex-expanded")` and block Accept while it contains `\placeholder` (finding 3).
- **Recommended CSP change (owner decision, update ADR/TRD §9 in M7):** add `style-src-attr 'unsafe-inline'`. It only allows `style="…"` attributes; `<style>` elements still need the nonce, and scripts are unaffected. The residual risk is CSS injection through attributes, which needs attacker-controlled HTML in the DOM (LSP hover HTML is already sanitized with DOMPurify per M0-02).

Rejected:

- *Keeping the CSP and shimming `MathfieldElement.createHTML`* (the documented Trusted Types hook). Two variants were built and tested: moving each `style` attribute into a constructable-stylesheet rule reproduces the geometry of all 131 boxes with zero violations, but MathLive later calls `style.removeProperty("visibility")` on its container and sets `style.display = ""` on its toggles; with a stylesheet rule underneath, removal falls back to the rule and the formula stays hidden. Re-applying through CSSOM in a microtask loses the same race. A shim would have to special-case MathLive internals and re-check them on every upgrade.
- *Fonts from a CDN* (CSP and offline-first). *A math editor of our own* (ADR-09). *`--ML__static-fonts` + `mathlive-fonts.css`*: viable alternative to `fontsDirectory`, not needed.

### Tabular serializer (M7-03)

**Pure TS function `serializeTable(model) → { latex, warnings }`**, no parser and no round trip. Text cells are escaped one code point at a time with the ten TRD characters plus `<`, `>` and `|` (pdflatex's default OT1 encoding prints them as ¡ ¿ —; finding 6). Control characters become spaces; line breaks are an error (text and raw cells). A first-column cell starting with `[` or `*` gets a `{}` prefix (finding 5). Raw cells are verbatim with a warning. booktabs adds a package warning; the serializer never touches the preamble. Labels: `^[A-Za-z][A-Za-z0-9:._-]{0,63}$`.

Rejected: escaping with `\verb`/`\detokenize` (fragile inside tabular and moving arguments); a full LaTeX-aware cell parser (TRD: no arbitrary parser).

### BibTeX parser (M6-01)

**Own conservative parser in Rust (`bibspan`, ~640 lines)** following BibTeX's own rules. Every byte belongs to exactly one item (junk, comment, preamble, string, entry, error), so nothing is ever reserialized: edits are byte ranges (set/add/remove field, rename key, append entry) and everything outside them stays identical. Malformed commands become Error items that keep their bytes (TRD: partial results with a parse warning). Compared with real BibTeX on the fixture, before and after edits.

Rejected: **biblatex 0.12** (the maintained crate behind Typst). Tested in `comparison_biblatex_crate`:

- It fails the **whole file** on the tricky fixture at byte 176, on `@STRING( pub = … )`: a paren-delimited command, which is valid BibTeX. No partial results.
- One malformed entry also fails the whole parse; duplicate keys are a hard error.
- No representation of `@comment` or junk; `to_bibtex_string` reserializes the whole file (normalized fields, lost formatting).
- It treats `%` as a comment outside entries; BibTeX does not (finding 7).

`nom-bibtex` 0.6 and `serde_bibtex` 0.7 were not evaluated in code: both map to structs or serde values with no lossless span model. TexLab keeps parsing `.bib` files for completion; the panel and edits need ranges in the backend.

### Git (M8-01…03)

**`gitpolicy`: the Git CLI by absolute path behind five layers on every call**: (1) cleared environment with a fixed allowlist (`HOME`, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_ATTR_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0`, `GIT_NO_REPLACE_OBJECTS=1`, `GIT_PROTOCOL_FROM_USER=0`, `GIT_ALLOW_PROTOCOL=`, `GIT_LITERAL_PATHSPECS=1`), stdin closed, `--no-pager`; (2) command-scope `-c` overrides, which beat every config file and reach child Git processes: `core.hooksPath=/dev/null`, `core.fsmonitor=false`, `core.pager=cat`, `core.editor=false`, `sequence.editor=false`, `core.askPass=`, `credential.helper=`, `diff.external=`, `commit.gpgSign=false`, `tag.gpgSign=false`, `protocol.allow=never`, `submodule.recurse=false`, `gc.auto=0`, `maintenance.auto=false`; (3) per-operation flags: `diff --no-ext-diff --no-textconv`, `commit --no-verify --no-gpg-sign -F -`, `status --ignore-submodules=all`, `init --template=`, `--` before paths; (4) inspection of local and worktree config (`config --list --show-scope --no-includes -z`) into Safe / Neutralized / Block, where Block means the key could run code in an operation we run and cannot be overridden: `filter.*`, `include.*`, `includeIf.*`, `merge.*.driver`, `core.worktree`, `core.bare=true`, `core.gitProxy`, and any key not on the allowlist; (5) a subcommand allowlist (`status diff add reset rm commit log init rev-parse config`, with config read-only), so no remote operation exists in the API.

- Global config (`~/.gitconfig`) is the user's own file: trusted for identity, still overridden by layer 2. System config is ignored.
- Unstage uses `git reset -q -- <paths>`, which works on an unborn branch; `restore --staged` fails there (`could not resolve 'HEAD'`).
- Commit preconditions: identity present, no merge/rebase/cherry-pick/revert state, no unmerged entries, something staged, and nothing staged outside the Project Folder (checked on the whole repository's index). The commit takes no pathspec, so it records exactly the reviewed index.
- History: `log -n50 -- .` from the Project Folder; an unborn branch returns an empty list.

Rejected: libgit2/gitoxide (ADR-08: reuse the installed Git, no own credentials); relying on `--no-verify` (it does not skip post-* hooks); neutralizing filters with `-c filter.<name>.clean=` (the driver names come from attributes we would have to discover, and an empty command is still a command); blocking any repo whose config has `core.hooksPath` (common with Husky; overriding it is enough).

## Findings

1. **MathLive needs inline style attributes. With the Tauri CSP as-is the equation editor is unusable.** Its renderer writes the vertical metrics as `style="height:…;vertical-align:…"` in markup inserted with `innerHTML`. Under `style-src 'self'` WebKit blocks all of them (600+ violations in one short session) and fractions, roots and matrices collapse. Everything else MathLive needs already fits the CSP: no eval, no remote loads, constructable stylesheets for its CSS, fonts from `'self'`. Fix: `style-src-attr 'unsafe-inline'` (decision above). Not verified natively: Tauri rewrites the CSP to add nonces/hashes, and its handling of a `style-src-attr` directive must be checked in the WKWebView in M7-02.
2. **A relative `fontsDirectory` makes MathLive fetch its own bundle with `HEAD`** to resolve the URL. The Tauri CSP has no `'self'` in `connect-src`, so the request is blocked (the fonts still load through a fallback, but a violation is reported). The app's Playwright preview CSP adds `connect-src 'self'`, so its e2e tests would not catch this. Use an absolute URL.
3. **No `getValue` format is both compilable and placeholder-free.** `latex`, `latex-unstyled` and `latex-without-placeholders` keep MathLive macros (`\exponentialE`, `\imaginaryI`, `\differentialD` → `Undefined control sequence`); only `latex-expanded` expands them (to `\mathrm{e}` etc.), but it keeps `\placeholder{}` for empty slots, which does not compile either. Product: `latex-expanded` and Accept disabled while `\placeholder` is present. Other output quirks, all compile: `1/2` typed → `\frac12`; `\operatorname{\mathrm{sgn}}` in the expanded form; `\textcolor`/`\colorbox` need `xcolor`; `latex-unstyled` drops colours.
4. MathLive works with `Object.prototype` frozen (Tauri `freezePrototype`), and its virtual keyboard opens under the relaxed CSP without violations.
5. **After `\\`, LaTeX looks ahead for `*` or `[`**, skipping spaces and the line break. A first-column cell starting with `*` silently loses it (`\\*`), and one starting with `[` is read as `\\[<length>]` (an error). The serializer prefixes `{}`; the control test shows the silent loss without it.
6. **pdflatex limits the serializer cannot fix.** OT1 prints `< > |` as other glyphs, so they are escaped as `\textless{}` etc. (they compile in OT1 and T1). Characters outside Latin scripts (emoji, CJK) fail with `not set up for use with LaTeX`: the serializer warns but cannot make them compile; that is an engine choice (XeLaTeX/LuaLaTeX). Ligatures (`--`, ` `` `, `''`) are left alone as typography.
7. **BibTeX has no `%` comments outside entries**: `% @misc{commented, …}` is a real entry for BibTeX (verified with `\nocite{*}`). The parser follows BibTeX; biblatex 0.12 skips it. Biber's behaviour was not verified (biber is broken on macOS 27, M0-05). The panel should show such entries normally; a lint hint may help users who think they commented them out.
8. **An `@` in free text starts a BibTeX command.** `Mail me@example.org (see below)` makes BibTeX create an entry `see` and report errors. The parser keeps those bytes as an Error item (parse warning) and continues; an `@` not followed by a name and a delimiter is plain junk.
9. **`--no-verify` is not a hook policy**: post-commit and post-index-change still run with it. `core.hooksPath=/dev/null` is what stops them (verified for five hooks, from `.git/hooks` and from a repo-configured hooks path).
10. **Filters cannot be neutralized by `-c` alone.** Bypassing the inspection, a repo-configured clean filter runs on `git add` even with every override. The config inspection (layer 4) is required, and it blocks such repos rather than silently ignoring the driver. Git LFS installed in the user's global config would still run on LFS-tracked files: the user's own tool, by design.
11. Command-scope `-c` overrides beat values pulled in by `include.path`, but includes stay Block because their other keys (filters) are invisible to `--no-includes` inspection.
12. Porcelain v2 paths are relative to the repository root even when Git runs in a subdirectory: the runner re-bases them on the Project Folder prefix. `config --list --show-scope -z` separates scope and key with NUL (`scope\0key\nvalue\0`), not a tab as without `-z`.
13. Risk for M8: a parent repo can be a dotfiles repo at `$HOME`. Scoping keeps operations inside the Project Folder, but the UI should name the repository root and ask before enabling Git when the root is `$HOME` or far above the Project Folder.
14. Windows: `/dev/null` as `core.hooksPath` is POSIX. Use an empty directory owned by the app (or `NUL`, untested) on Windows.

## Not covered

- Native Tauri WKWebView: only Playwright WebKit against a static server with the Tauri CSP. Tauri's CSP rewriting with `style-src-attr` is unverified (finding 1).
- MathLive: menus, speech/SRE, Compute Engine, keyboard-only use and screen readers; matrix editing beyond insertion; the virtual keyboard was only opened and closed.
- Table builder UI and the CodeMirror insertion transaction (M7-01/M7-04).
- BibTeX: Biber/biblatex backend, `@set`/`@xdata`/`crossref`, non-UTF-8 `.bib` files (the parser takes `&str`; such files open read-only per TRD §3), performance on very large files.
- Git: Windows and Linux; submodules (status passes `--ignore-submodules=all`, untested), linked worktrees and a `.git` gitfile pointing outside the Project Folder, sparse checkout, SHA-256 repos, Git LFS, large-repo performance, `safe.directory` ownership errors, rename detection across the Project Folder boundary.
- `nom-bibtex` and `serde_bibtex` were not tried in code.
