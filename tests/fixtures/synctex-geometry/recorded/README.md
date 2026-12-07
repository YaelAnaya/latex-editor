Real output of the pinned `synctex` CLI ("SyncTeX command line utility,
version 1.5", TeX Live 2026, pdfTeX 3.141592653-2.6-1.40.29) for the
`synctex-geometry` fixture, with the PDFs and `.synctex.gz` files it describes,
so the parser tests (`crates/domain/src/synctex/tests.rs`) and the frontend's
mock bridge (`app/src/shared/ipc/mock-sync.ts`, Playwright in M5-04) run in CI
without TeX (M5-03). Output files are `.txt` because `*.log` is git-ignored.

They were made by
`LATEX_EDITOR_RECORD_SYNCTEX=1 cargo test -p infrastructure --test synctex_real -- --ignored record`
(then `pnpm exec biome format --write tests/fixtures/synctex-geometry/recorded/index.json`;
the parser tests read the snapshot roots from it):
each Main Document was built with pdfLaTeX through the real pipeline
(snapshot, latexmk runner with its argv and environment, Artifact
publication) in a temporary Project, and the CLI was run with the backend's
argv (`view -i <line>:0:<input> -o <pdf>`, `edit -o <page>:<x>:<y>:<pdf>`, an
empty environment, `cwd` = the Artifact directory). The absolute paths in them
are that temporary cache; `index.json` gives its snapshot root
(`snapshotRoot`, as TeX recorded it) for mapping `Input:` names.

- `<doc>.pdf`, `<doc>.synctex.gz`: the Artifact of `main.tex` (2 pages,
  `\input` of `capítulos/sección.tex`), `cropped.tex` (CropBox
  `[40 60 530 800]`), `rotated.tex` (`/Rotate 90` + CropBox) and
  `alternatives.tex` (one source line typeset on pages 1 and 2).
- `<doc>-view-<MARKER>.txt`: `synctex view` on the marker's line.
- `<doc>-edit-<MARKER>.txt`: `synctex edit` at the centre of the first box of
  that view result (`editAt` in `index.json`).
- `alternatives-view-MARKZETA.txt`: a multi-record result (4 boxes, 2 pages).
- `<doc>-view-line<N>.txt`: `synctex view` on lines that are not typeset: `main.tex` line 2
  (preamble), 7 (blank), 21 (the empty line after the final line feed), 22 and 200 (past the
  end of the file), `cropped.tex` line 3 (a comment). The CLI answers every one with its
  nearest record and nothing says it is not exact; the backend keeps it inside the file and
  answers nothing past the end (`probes` in `index.json`).
- `empty-edit.txt`: `synctex edit` on page 99: the banner and no result block.
- `malformed-view.txt`: **hand-edited** from `alternatives-view-MARKZETA.txt`
  (a record without `H`, one with `W:wide`, one with `Page:0`, an unknown key,
  and the block cut mid-record without `SyncTeX result end`), for the parser's
  error paths. Not CLI output.
- `index.json`: per Main Document, the page boxes the backend reads with
  lopdf, the snapshot root, and per marker its Project path, line, the two
  output files and the inverse query point.
