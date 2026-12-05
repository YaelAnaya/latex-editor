# Optional restricted shell-escape; `.latexmkrc` always ignored

By default, Builds use `-no-shell-escape` and `-norc`. A Project with Trust can enable, after a second confirmation, TeX Live's **restricted shell-escape** (`-shell-restricted`, only the distribution's allowlist). That covers `minted` v3 via `latexminted`, `epstopdf`, and similar, and is permanently indicated in the status bar. Full shell-escape does not exist in v1.0. The project's `.latexmkrc` files are never executed: they are arbitrary Perl. If one is detected, the app warns that it is ignored.

**Consequences**: packages that need full shell-escape (`svg` with Inkscape, `gnuplottex`, minted < v3) do not compile in v1.0, and this must be documented as a known limitation. The restricted list depends on the installed TeX Live version, so it must be verified in the M0-03 spike.
