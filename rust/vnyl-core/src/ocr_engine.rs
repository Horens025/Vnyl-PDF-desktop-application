//! Offline Windows WinRT OCR (`Windows.Media.Ocr`) engine for scanned PDFs.
//!
//! Renders scanned PDF pages via PDFium into BGRA bitmaps and runs OS-native
//! `Windows.Media.Ocr.OcrEngine` on a dedicated MTA WinRT worker thread.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct OcrWordSpan {
    pub text: String,
    /// Normalized [0.0..1.0] coordinates in top-left page space.
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct OcrPageResult {
    pub page_index: usize,
    pub language: String,
    pub text: String,
    pub words: Vec<OcrWordSpan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OcrCapabilities {
    pub available: bool,
    pub active_language: String,
    pub languages: Vec<String>,
}

#[cfg(windows)]
mod win_ocr {
    use super::*;
    use std::sync::mpsc;
    use once_cell::sync::OnceCell;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    enum OcrCmd {
        Capabilities {
            reply: mpsc::SyncSender<OcrCapabilities>,
        },
        Recognize {
            bgra: Vec<u8>,
            width: u32,
            height: u32,
            page_index: usize,
            lang_tag: Option<String>,
            reply: mpsc::SyncSender<Result<OcrPageResult, String>>,
        },
    }

    static OCR_TX: OnceCell<mpsc::Sender<OcrCmd>> = OnceCell::new();

    fn ocr_worker() -> Result<&'static mpsc::Sender<OcrCmd>, String> {
        OCR_TX.get_or_try_init(|| {
            let (tx, rx) = mpsc::channel::<OcrCmd>();
            std::thread::Builder::new()
                .name("vnyl-winrt-ocr".to_string())
                .spawn(move || {
                    // SAFETY: Dedicated worker thread initialized once into WinRT MTA.
                    unsafe {
                        let _ = RoInitialize(RO_INIT_MULTITHREADED);
                    }
                    while let Ok(cmd) = rx.recv() {
                        match cmd {
                            OcrCmd::Capabilities { reply } => {
                                let caps = query_capabilities();
                                let _ = reply.send(caps);
                            }
                            OcrCmd::Recognize {
                                bgra,
                                width,
                                height,
                                page_index,
                                lang_tag,
                                reply,
                            } => {
                                let res = recognize_bgra(
                                    &bgra,
                                    width,
                                    height,
                                    page_index,
                                    lang_tag.as_deref(),
                                );
                                let _ = reply.send(res);
                            }
                        }
                    }
                })
                .map_err(|e| format!("Failed spawning WinRT OCR thread: {e}"))?;
            Ok(tx)
        })
    }

    fn query_capabilities() -> OcrCapabilities {
        let mut languages = Vec::new();
        if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
            if let Ok(len) = list.Size() {
                for i in 0..len {
                    if let Ok(lang) = list.GetAt(i) {
                        if let Ok(tag) = lang.LanguageTag() {
                            languages.push(tag.to_string_lossy());
                        }
                    }
                }
            }
        }
        let active_language = OcrEngine::TryCreateFromUserProfileLanguages()
            .ok()
            .and_then(|e| e.RecognizerLanguage().ok())
            .and_then(|l| l.LanguageTag().ok())
            .map(|t| t.to_string_lossy())
            .or_else(|| languages.first().cloned())
            .unwrap_or_else(|| "Unavailable".to_string());

        OcrCapabilities {
            available: !languages.is_empty(),
            active_language,
            languages,
        }
    }

    fn create_engine(lang_tag: Option<&str>) -> Result<(OcrEngine, String), String> {
        let engine = match lang_tag.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tag) => {
                let lang = Language::CreateLanguage(&HSTRING::from(tag))
                    .map_err(|e| format!("Invalid OCR language tag '{tag}': {e}"))?;
                OcrEngine::TryCreateFromLanguage(&lang)
                    .map_err(|e| format!("OCR language pack '{tag}' not installed: {e}"))?
            }
            None => OcrEngine::TryCreateFromUserProfileLanguages().or_else(|_| {
                let list = OcrEngine::AvailableRecognizerLanguages()
                    .map_err(|e| format!("No Windows OCR languages available: {e}"))?;
                let first = list
                    .GetAt(0)
                    .map_err(|_| "No Windows OCR language packs installed".to_string())?;
                OcrEngine::TryCreateFromLanguage(&first)
                    .map_err(|e| format!("Failed creating Windows OCR engine: {e}"))
            })?,
        };
        let resolved_tag = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|t| t.to_string_lossy())
            .unwrap_or_else(|_| "en-US".to_string());
        Ok((engine, resolved_tag))
    }

    fn recognize_bgra(
        bgra: &[u8],
        width: u32,
        height: u32,
        page_index: usize,
        lang_tag: Option<&str>,
    ) -> Result<OcrPageResult, String> {
        let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4096);
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(format!(
                "Image dimensions ({width}x{height}) outside Windows OCR bounds (max {max_dim})"
            ));
        }

        let buf = CryptographicBuffer::CreateFromByteArray(bgra)
            .map_err(|e| format!("Failed buffering image for OCR: {e}"))?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buf,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .map_err(|e| format!("Failed creating OCR SoftwareBitmap: {e}"))?;

        let (engine, language) = create_engine(lang_tag)?;
        let async_op = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| format!("OCR RecognizeAsync launch failed: {e}"))?;
        let res = async_op
            .get()
            .map_err(|e| format!("OCR recognition failed: {e}"))?;

        let mut words = Vec::new();
        let mut lines_text = Vec::new();
        let w_f = width as f32;
        let h_f = height as f32;

        if let Ok(lines) = res.Lines() {
            let line_count = lines.Size().unwrap_or(0);
            for li in 0..line_count {
                if let Ok(line) = lines.GetAt(li) {
                    if let Ok(lt) = line.Text() {
                        lines_text.push(lt.to_string_lossy());
                    }
                    if let Ok(line_words) = line.Words() {
                        let wc = line_words.Size().unwrap_or(0);
                        for wi in 0..wc {
                            if let Ok(word) = line_words.GetAt(wi) {
                                let wtext = word
                                    .Text()
                                    .map(|s| s.to_string_lossy())
                                    .unwrap_or_default();
                                if wtext.is_empty() {
                                    continue;
                                }
                                if let Ok(r) = word.BoundingRect() {
                                    let left = (r.X / w_f).clamp(0.0, 1.0);
                                    let top = (r.Y / h_f).clamp(0.0, 1.0);
                                    let right = ((r.X + r.Width) / w_f).clamp(left, 1.0);
                                    let bottom = ((r.Y + r.Height) / h_f).clamp(top, 1.0);
                                    words.push(OcrWordSpan {
                                        text: wtext,
                                        left,
                                        top,
                                        right,
                                        bottom,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        let text = if lines_text.is_empty() {
            res.Text()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default()
        } else {
            lines_text.join("\n")
        };

        Ok(OcrPageResult {
            page_index,
            language,
            text,
            words,
        })
    }

    pub fn capabilities() -> OcrCapabilities {
        let Ok(tx) = ocr_worker() else {
            return OcrCapabilities {
                available: false,
                active_language: "Unavailable".to_string(),
                languages: Vec::new(),
            };
        };
        let (reply, rx) = mpsc::sync_channel(1);
        if tx.send(OcrCmd::Capabilities { reply }).is_err() {
            return OcrCapabilities {
                available: false,
                active_language: "Unavailable".to_string(),
                languages: Vec::new(),
            };
        }
        rx.recv().unwrap_or(OcrCapabilities {
            available: false,
            active_language: "Unavailable".to_string(),
            languages: Vec::new(),
        })
    }

    pub fn run_ocr_on_bgra(
        bgra: Vec<u8>,
        width: u32,
        height: u32,
        page_index: usize,
        lang_tag: Option<&str>,
    ) -> Result<OcrPageResult, String> {
        let tx = ocr_worker()?;
        let (reply, rx) = mpsc::sync_channel(1);
        tx.send(OcrCmd::Recognize {
            bgra,
            width,
            height,
            page_index,
            lang_tag: lang_tag.map(|s| s.to_string()),
            reply,
        })
        .map_err(|_| "WinRT OCR worker stopped".to_string())?;
        rx.recv()
            .map_err(|_| "WinRT OCR worker dropped reply".to_string())?
    }
}

#[cfg(not(windows))]
mod win_ocr {
    use super::*;
    pub fn capabilities() -> OcrCapabilities {
        OcrCapabilities {
            available: false,
            active_language: "Windows Only".to_string(),
            languages: Vec::new(),
        }
    }
    pub fn run_ocr_on_bgra(
        _bgra: Vec<u8>,
        _width: u32,
        _height: u32,
        _page_index: usize,
        _lang_tag: Option<&str>,
    ) -> Result<OcrPageResult, String> {
        Err("Offline WinRT OCR is currently supported on Windows 10/11".to_string())
    }
}

pub fn get_ocr_capabilities() -> OcrCapabilities {
    win_ocr::capabilities()
}

pub fn recognize_raw_bgra(
    bgra: Vec<u8>,
    width: u32,
    height: u32,
    page_index: usize,
    lang_tag: Option<&str>,
) -> Result<OcrPageResult, String> {
    win_ocr::run_ocr_on_bgra(bgra, width, height, page_index, lang_tag)
}

pub fn ocr_pdf_page(
    doc_id: u64,
    page_index: usize,
    dpi: u32,
    lang_tag: Option<&str>,
) -> Result<OcrPageResult, String> {
    let (w, h, bgra) = crate::pdf_engine::render_page_dpi_bgra(doc_id, page_index, dpi)?;
    win_ocr::run_ocr_on_bgra(bgra, w, h, page_index, lang_tag)
}
