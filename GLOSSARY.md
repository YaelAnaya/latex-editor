# LaTeX Desktop Editor

Local-first desktop LaTeX editor: the user writes in a folder of ordinary LaTeX files and the app builds, previews, and navigates it. This glossary is in English: canonical terms match the code, followed by their definition; the UI label appears in quotes when it differs from the term.

## Language

### Project and session

**Project**:
A user folder known to the app, with its own identity, settings, and Trust state. It is app metadata about the folder, not the folder itself; its identity survives moving the folder if the user locates it.
_Avoid_: Workspace (as a synonym), repo

**Project Folder**:
The directory on disk that contains the Project's files; the source of truth for the document and the boundary of all file access.
_Avoid_: root, canonical root

**Main Document**:
The `.tex` file that is built to produce the Project's PDF.
_Avoid_: root, TeX root, rootTex (outside the code)

**Workspace**:
The open session of a Project in the app: tabs, buffers, language assistance, and live Builds. It exists only while the Project is open.
_Avoid_: Project (as a synonym), open project

### Security

**Trust**:
Explicit user authorization for the app to run external tools (TeX compilation, Git) on a Project. Without Trust the user can edit and receive language assistance, but nothing is executed.
_Avoid_: permissions, safe mode

### Build

**Build**:
An attempt to compile the Main Document from a frozen copy of the Project Folder.
_Avoid_: compile job, run

**Snapshot**:
The frozen copy of the Project Folder that a Build compiles, one per Main Document, kept in the app cache and synchronized incrementally by content hash. Its output directory (`_latex-editor-out`, next to the Main Document) keeps auxiliary files between Builds; "Clean and rebuild" empties it.
_Avoid_: sandbox, build folder, temp copy

**Manifest**:
The backend's record of what one Build compiled: every snapshot path with its SHA-256, the Main Document, engine, shell-escape mode and tool versions. Stale and path mapping are decided from it.
_Avoid_: file list, index

**Artifact**:
The PDF + SyncTeX pair produced by a successful Build; immutable.
_Avoid_: output, result, PDF (when referring to the pair)

**Candidate**:
The Artifact of a successful Build before the viewer has opened it. It becomes the Last Good Artifact only when the viewer confirms it opened; a newer candidate of the same Main Document, a cancel or closing the Workspace discards it.
_Avoid_: new PDF, pending PDF

**Last Good Artifact**:
The most recent Artifact of a Main Document that the viewer managed to open successfully; it is what is shown when a later Build fails. There is one per Main Document. UI: "Last successful build".
_Avoid_: last PDF, valid PDF

**Stale**:
The state of an Artifact when any file on disk in the Project Folder no longer matches what was compiled. Unsaved changes do not make an Artifact Stale. UI: "Out of date".
_Avoid_: outdated, old, obsolete

### Bibliography

**Bibliography Set**:
The `.bib` files that a Main Document explicitly references; the scope within which a citation key must be unique.
_Avoid_: project bibliography, indexed set, all .bib files
