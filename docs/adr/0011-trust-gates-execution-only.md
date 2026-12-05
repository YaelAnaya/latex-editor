# Trust only blocks code execution

Replaces the TRD §4/§9 rule of disabling the LSP in Projects without Trust. Trust blocks only what executes code: compilation (latexmk/TeX) and Git. TexLab always starts, with build-on-save, forward search, and external linters disabled and with URIs restricted to the Project Folder. Removing autocompletion and navigation when opening a coauthor's repository contradicted the value proposition, and TexLab configured this way only reads files.

**Consequences**: the remaining risk is TexLab reading files outside the Project Folder (for example, `\input{/absolute/path}`). The LSP bridge must reject external URIs, and the exact configuration of the pinned TexLab must be verified in M0-02.
