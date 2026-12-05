# M0-04 findings: PDF.js viewer and bidirectional SyncTeX geometry

Issue: #5 · Status: **macOS done.** Throwaway spike; nothing here is production code.

## What was built

```text
spikes/m0-04-pdfjs-synctex/
├── sync/                      # Rust crate `synctex-sync`
│   ├── src/lib.rs             # synctex view/edit (fixed argv, parsed records), manifest, freshness, path mapping
│   ├── src/boxes.rs           # MediaBox / CropBox / Rotate per page (lopdf), with /Parent inheritance
│   └── tests/geometry.rs      # builds the fixture with the M0-03 runner; CLI round trip for 3 engines
└── app/                       # Tauri 2 + React + pdfjs-dist 6.5.438
    ├── src/geometry.ts        # the one SyncTeX ↔ PDF ↔ page-CSS transform
    ├── src/pdf.ts             # local worker, 3 byte transports, canvas + text layer rendering
    └── src/selftest.ts        # geometry matrix, freshness blocking, lazy window, benchmark
tests/fixtures/synctex-geometry/   # main.tex (2 pages, \input of capítulos/sección.tex), cropped.tex, rotated.tex
```

```text
forward:  cursor (file, line) ─ freshness(disk, buffer vs manifest) ─ synctex view ─ (page, h, v, W, H) in SyncTeX space
          ─ geometry.synctexToPdf (MediaBox from backend) ─ viewport.convertToViewportPoint ─ highlight rect in page CSS
inverse:  Alt+Click page CSS point ─ viewport.convertToPdfPoint ─ geometry.pdfToSynctex ─ synctex edit
          ─ snapshot path → Project Folder path via manifest ─ freshness ─ jump (or block)
```

## Versions

pdfjs-dist 6.5.438, SyncTeX CLI 1.5 (TeX Live 2026), lopdf 0.48, Tauri 2.13.0, macOS 27.2.1 arm64, WebKit 605.1.15 (Tauri WebView), Rust 1.100.1.

## Results

**Backend: 6/6 (3 unit + 3 against real TeX Live)** ([`reports/sync-tests-macos-arm64.log`](reports/sync-tests-macos-arm64.log))

| Check | Result |
|---|---|
| `synctex view` / `edit` output parsing (multiple records, empty result) | pass |
| SyncTeX snapshot path → Project Folder path; TeX distribution, `..` and non-manifest files refused | pass |
| Freshness: fresh / buffer modified / disk changed / not in Build | pass |
| Page boxes: CropBox `[40 60 530 800]`, `/Rotate 90` + CropBox read correctly | pass |
| Forward → inverse round trip returns the marker's file and line: pdfLaTeX (3 Main Documents), XeLaTeX, LuaLaTeX, incl. `\input` of `capítulos/sección.tex` | pass, ~6 ms per CLI call |

**App, in the WebView, release build with strict CSP: 25/25** ([`reports/macos-arm64-app-release.json`](reports/macos-arm64-app-release.json))

| Check | Result |
|---|---|
| Worker bundled locally (`/assets/pdf.worker.min-*.mjs`), no eval/XFA/scripting | pass |
| PDF.js `page.view` equals the backend's CropBox, `page.rotate` its `/Rotate` (3 Main Documents) | pass |
| Forward, 216 cases: 9 markers × zoom 50/100/200 % × rotation 0/90/180/270° × DPR 1/2; pages 1 and 2, `\input`, Unicode, CropBox, `/Rotate 90` + CropBox | **216/216 ≤ 10 pt, max error 0.73 pt**; ink under every highlight on the DPR-scaled canvas |
| Inverse, same 216 cases (click on the marker word) | **216/216 jump to the exact line** |
| Forward and inverse blocked when the buffer differs from the manifest | pass (`bufferModified`, no hits / no file) |
| Both blocked when the file on disk differs (buffer equal to disk) | pass (`diskChanged`) |
| Allowed again after reverting | pass |
| Lazy window on an 86 MB, 30-page PDF: ±2 pages around p1 read 15.3 MB; after jumping to p20, 28.3 MB total | pass |
| `RenderTask.cancel()` rejects with `RenderingCancelledException` | pass |

The error is measured across the line: the distance between the centre of the text-layer span holding the marker word and the centre of the SyncTeX box, in PDF points. Along the line, the word must sit inside the box. SyncTeX boxes are whole lines (W = 453.5 pt = text width), so along-the-line precision is the line, not the word (finding 4).

## Decision: byte transport

**Use PDF.js `PDFDataRangeTransport` fed by binary IPC** (`pdf_range(artifactId, begin, end)` → `tauri::ipc::Response`, an `ArrayBuffer` with no base64 or JSON).

| Transport (pdf in WebView, p50 of 3) | 0.03 MB fixture | 20 MB | 86 MB | Bytes moved before page 1 (86 MB) |
|---|---|---|---|---|
| A. Whole file over binary IPC (`getDocument({data})`) | 45 ms | 48 ms | 58 ms | 85.8 MB |
| B. Private `artifact:` scheme with HTTP Range | 45 ms | 46 ms | 57 ms | **85.8 MB** (finding 1) |
| C. `PDFDataRangeTransport` over binary IPC ranges | 43 ms | 46 ms | 45 ms | **10.1 MB** in 32 requests |

Locally all three are fast. What differs is how much gets copied and held in memory, and how big the attack surface is:
- C reads only what the page window needs (finding 1).
- C needs no URL scheme, no CORS headers and no `connect-src` entry, and requests are keyed by artifactId through a normal Tauri command.
- A copies the whole Artifact into the WebView, then into the worker, on every Build. That's up to 100 MiB (the TRD's limit) each time.
- B looks like it supports ranges but moves the whole file anyway.

## Findings

1. **Through Tauri's custom-scheme protocol, PDF.js can't benefit from ranges.** PDF.js always opens with a full GET and cancels it once it sees `Accept-Ranges`. Tauri's `register_asynchronous_uri_scheme_protocol` responds with a complete body, so the full 86 MB had already crossed by then. Streaming responses would be needed, and WebKit custom schemes don't give us that through Tauri. The private protocol is rejected for v1.0.
2. **PDF.js doesn't expose the MediaBox.** `page.view` is the CropBox clipped to the MediaBox. SyncTeX's origin is the top-left of the **MediaBox**, so with a CropBox the transform needs the MediaBox from somewhere else. The backend reads it with lopdf (MIT) and sends `{media, crop, rotate}` per page with the Artifact. With only `page.view`, every point on the cropped page would be off by the crop offset; in this fixture that's 40 pt horizontally and 42 pt vertically.
3. **PDF.js lays out the text layer unrotated and rotates it with CSS.** It sets `data-main-rotation` plus the CSS variables `--total-scale-factor` and `--scale-round-x/y`, and expects `pdf_viewer.css`. Without the `[data-main-rotation]` rules, text selection and the inverse click target end up hundreds of points away at 90/180/270°. The spike copies only the `.textLayer` block and those three rules, so it avoids the viewer CSS with its annotation-editor styles.
4. **SyncTeX's precision is the line.** pdfTeX, XeTeX and LuaTeX all report `Column:-1`. `synctex view` returns the whole line's box, and its anchor `x` is not the word's position (for a right-aligned word, pdfTeX gives x = 85.8 pt while the word is at 314.8 pt). The forward highlight should be the line box; "jump to column" is unavailable.
5. **SyncTeX can point at text outside the visible CropBox.** With the first fixture crop (`[40 80 520 760]`), the first line sat above the crop and PDF.js simply doesn't paint it. The product has to detect a highlight outside `page.view` and say so ("the location is outside the visible page area") instead of scrolling to nothing.
6. **SyncTeX records absolute snapshot paths** (`<build>/src/./capítulos/sección.tex`). `synctex view` accepts the absolute snapshot path, so the backend never relies on the cwd. `edit` results are normalized (`.`/`..`) and kept only if they are in the Artifact manifest. Text from TeX-distribution files, the aux file or anything else never becomes a navigation target.
7. **Device pixel ratio stays out of the transform.** It only sizes the canvas (`width × dpr`, `transform: [dpr,0,0,dpr,0,0]`). Highlights and clicks work in page CSS pixels. The ink check confirms that the canvas pixels under each highlight are dark at both DPR 1 and 2. This machine's window ran at DPR 1 (external display); DPR 2 was exercised through the canvas output scale.
8. **pdfjs-dist 6 removed `PDFDocumentProxy.destroy()`.** Release a document with `doc.loadingTask.destroy()`. TRD §6 already talks about releasing the loadingTask.
9. **WebKit reports a `style-src-attr` CSP violation when React creates a `<select>`.** The app has three selects and logs three violations, all at React's `createElement('select')`. That points to the UA shadow DOM of the native select rather than PDF.js. PDF.js itself produced no violations, and it runs under a strict CSP with no inline styles. Re-check this in the design-system work (M2).
10. CLI latency is about 6 ms per `synctex view`/`edit` call, so there's no need for a resident SyncTeX parser library.

## Not covered

- Windows/Linux runs (WebView2/WebKitGTK text layer and DPR 1.25/1.5).
- Hosting the viewer in the real Workspace: zoom 25–400 % and fit modes, search, links with confirmation, keeping page and offset on replace. These are M4 viewer features. The spike covers the parts with geometric or security risk.
- PDF.js wasm decoders (JBIG2/JPX) under a CSP without `wasm-unsafe-eval`: the fixtures don't use them. M4 must test an image-heavy PDF.
