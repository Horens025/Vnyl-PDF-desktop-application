# Vnyl 0.9.3

A fast, minimal Windows PDF & Word (`.docx`) desktop studio built on a **Rust native core** (`pdfium-render` + OOXML + Windows Media OCR + CMS/PKCS#7) and **Kotlin / Compose Multiplatform Desktop (Skiko)** single-canvas Liquid Glass UI.

## Highlights in 0.9.3

- **Automatic Background Updates**: Built-in GitHub Releases auto-updater (`updater.rs` + `UpdateModal`) checks for new releases, downloads & verifies signed `.msi` installers in the background (`%LOCALAPPDATA%\Vnyl\updates`), supports one-click **Install & Restart**, and installs cleanly on app exit via a fixed per-user MSI `upgradeUuid`.
- **Faster Launch, Smooth PDF Rendering & Lookahead Prefetch (`0.9.2`+)**:

- **Faster Launch, Smooth PDF Rendering & Lookahead Prefetch**:
  - **2-Tier Priority PDFium Queue**: Visible page renders jump ahead of sidebar thumbnails, links, forms, and text-span queries, while rapid scroll bursts coalesce stale offscreen renders.
  - **Quantized Zoom Buckets & Neighbor Prefetch**: Debounced `96px`-bucketed rasterization keeps `Ctrl+Wheel` zooming smooth on GPU (`70ms` settle) while pre-rendering adjacent pages (`page ± 1..2`), backed by reusable off-heap `ThreadLocal<ByteBuffer>` render buffers.
  - **Faster Cold Start**: Native library loading and Office/OCR capability checks are deferred off initial window creation.
- **Original PDF View (`Normal`) + Finished Window Frame**:
  - Replaced `Paper` filter label with **Normal** (`Normal | Night | Sepia`) in Appearance & **View** menu / Command Palette so original PDF colors are immediately clear.
  - Added native Windows 11 DWM rounded corners & subtle border framing (`DwmSetWindowAttribute`) paired with a crisp `1dp` chrome frame border.

- **Idle-Zero GPU & Bounded Memory**: Event-driven Skiko glass ticker stops redrawing completely when idle (0% idle GPU), cached SkSL studio backdrop texture, chrome-band pointer tracking, 10-page LRU cap with explicit Skia `Image.close()` cleanup, and `-Xmx384m` G1GC heap tuning.
- **Built-in Offline Windows OCR**: Zero-download `Windows.Media.Ocr` WinRT OCR engine in Rust (`vnyl-core`):
  - **OCR This Page**: Instant scanned text recognition with live drag-selection, copy, and `Ctrl+F` search.
  - **Make Searchable PDF**: Embeds an invisible searchable/selectable text layer onto scanned PDF pages (with Undo/Redo support).
  - **OCR -> Word (`.docx`)**: Converts scanned/image-only PDFs straight into editable `.docx` documents.
- **Single-Instance Multi-Tab Opening**: Double-clicking additional `.pdf`, `.docx`, or `.doc` files from Windows Explorer forwards them over loopback IPC into new tabs inside the existing Vnyl window instead of spawning duplicate app windows.
- **PDF Viewing, Editing, Word & Signing**:
  - High-speed BGRA `DirectByteBuffer` rendering, GPU Night & Sepia reading filters, search, outline & thumbnail drawer, interactive vertical page scrubber, 2D zoom/pan, and Two-Page Book Spread view.
  - Highlights, freehand ink, text notes, drawn/typed signatures, checkmark/cross stamps, image insertion, inline annotation deletion, and AcroForm fields.
  - Page Organizer (reorder, rotate CW/CCW, delete, extract), split by chunks, merge/combine multi-PDFs, 12-step PDF Undo/Redo, and encrypted PDF password prompt.
  - Native `.docx` editor + bidirectional PDF <-> `.docx` conversion + PKCS#7 `.p12` cryptographic PDF signing.

## Running & Building (Windows x64)
### Quick Launch
```powershell
.\vnyl.bat
# or
.\run.ps1
```

### Build & Test from Source
Requires JDK 21 and the Rust toolchain (`cargo`):

```powershell
cargo test -p vnyl-core --offline
.\gradlew.bat test createDistributable packageExe packageMsi --no-daemon --console=plain
```

Packaged installers and standalone executables are written to `build/compose/binaries/main/`.
