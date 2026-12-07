Engine `.log` files recorded with TeX Live 2026 (latexmk 4.88) for the Build
diagnostics parser tests (`crates/domain/src/logparse/tests.rs`, M4-04). They
were made in temporary copies with the runner's argv and environment
(`-file-line-error -halt-on-error -interaction=nonstopmode`, `-cd`,
`-outdir=_latex-editor-out`) unless noted.

- `file-line-error.log`: the `build-error` fixture (`chapters/broken.tex:3: Undefined control sequence.`).
- `missing-input.log`: Main Document `thesis/main.tex` whose line 4 is `\input{chapters/missing}` (the file doesn't exist): `! LaTeX Error: File … not found.` followed by `./main.tex:4: Emergency stop.` (M0-03 finding 7).
- `warnings-multi-file.log`: Main Document `thesis/main.tex` reading `../shared/macros.tex` and `chapters/intro.tex`; undefined reference and citation, a two-line package warning, badboxes. Builds (exit 0).
- `classic.log`: the `build-error` fixture run with plain `pdflatex` (no `-file-line-error`): a classic `!` block with `l.3`.
- `wrapped-pdflatex-79.log`: `max_print_line=79` (TeX's default), pdfLaTeX, UTF-8 file names that wrap mid-path (pdfTeX wraps by bytes).
- `wrapped-xelatex-79.log`: `max_print_line=79`, XeLaTeX, a folder with spaces and accents (XeTeX wraps by characters and doesn't quote the name in the file stack).
