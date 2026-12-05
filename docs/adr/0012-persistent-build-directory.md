# Persistent build directory with incremental snapshot

Replaces the fresh snapshot and fresh `out` directory on every Build (TRD §5). Each Project has a persistent build directory in the cache: the source snapshot is synchronized by hash (only changed files are copied) and the output directory keeps auxiliary files (`.aux`, `.bbl`, `.toc`…) between Builds. On success, the PDF and the `.synctex.gz` are copied into an immutable Artifact per `buildId`.

**Considered Options**: a fresh snapshot per Build (isolated, but every compilation is cold: 2–4 passes and BibTeX/Biber every time); compiling in the Project Folder with `-outdir` (fast, but a save during the Build gets mixed into the source).

**Consequences**: the Artifact manifest still records the hashes of what was compiled, so Stale and SyncTeX validation do not change. A corrupted auxiliary file can break successive Builds, so an explicit "Clean and rebuild" action is needed.
