# Vnyl 0.9.1

A fast, minimal Windows PDF & Word (`.docx`) desktop studio built on a **Rust native core** (`pdfium-render` + OOXML + Windows Media OCR + CMS/PKCS#7) and **Kotlin / Compose Multiplatform Desktop (Skiko)** single-canvas Liquid Glass UI.

## Highlights in 0.9.1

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
