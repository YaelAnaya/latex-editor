A fake TeX bin directory for toolchain detection tests:

- `latexmk`, `pdflatex`: answer their version flag (ready).
- `biber`: present but exits 1 like the broken universal binary on macOS 27 (invalid).
- `bibtex`: present but not executable (invalid).
- `slowtex`: never answers (not a real tool; used for the timeout test).
- `xelatex`, `lualatex`, `synctex`, `kpsewhich`: absent (missing).
