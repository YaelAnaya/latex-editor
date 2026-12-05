# Trust only blocks code execution

Replaces the TRD §4/§9 rule of disabling the LSP in Projects without Trust. Trust blocks only what executes code: compilation (latexmk/TeX) and Git. TexLab always starts, with build-on-save, forward search, and external linters disabled and with URIs restricted to the Project Folder. Removing autocompletion and navigation when opening a coauthor's repository contradicted the value proposition, and TexLab configured this way only reads files.

**Consequences** (verified in M0-02, #3):

- The confinement holds at the protocol level only. The bridge rejects client messages with URIs outside the Project Folder and drops external locations and diagnostics from server responses. TexLab itself still reads files that a document includes from outside (`\input{/absolute/path}`, `\input{../x}`), and their labels, macros and bibliography entries can appear in completion and hover. **Accepted for v1.0:** nothing leaves the machine and nothing runs, and only LaTeX-structured content from files the user can already read is shown locally. It is documented as a known limitation. An OS-level sandbox for TexLab is deferred until after v1.0.
- TexLab probes for a TeX distribution at startup (`tectonic --version`, `kpsewhich`) through PATH, with fixed arguments. Without Trust it gets an empty PATH, so nothing runs. On every platform it must run with a working directory outside the Project Folder and absolute tool paths, because Windows searches the working directory for executables.
