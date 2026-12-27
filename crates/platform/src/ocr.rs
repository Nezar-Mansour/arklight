//! Offline Optical Character Recognition (OCR) powered by Windows' native WinRT
//! `Windows.Media.Ocr.OcrEngine` — zero external models, zero network calls, instant results.

use crate::image::Pixels;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

/// Extract readable multi-line text from a premultiplied BGRA image using Windows' offline OCR engine.
/// Blocking: call off the UI thread.
pub fn recognize(pixels: &Pixels) -> std::result::Result<String, String> {
    if pixels.w < 4 || pixels.h < 4 || pixels.bgra.len() < (pixels.w * pixels.h * 4) as usize {
        return Err("Selection is too small for OCR".into());
    }
    let ro = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let res = recognize_inner(pixels);
    if ro.is_ok() {
        unsafe { RoUninitialize() };
    }
    res
}

fn recognize_inner(pixels: &Pixels) -> std::result::Result<String, String> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|e| format!("Windows OCR unavailable: {e}"))?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(512);
    let owned;
    let src = if pixels.w > max_dim || pixels.h > max_dim {
        let scale = max_dim as f32 / pixels.w.max(pixels.h) as f32;
        let nw = ((pixels.w as f32 * scale) as u32).max(1);
        let nh = ((pixels.h as f32 * scale) as u32).max(1);
        owned = pixels.shrink(nw, nh);
        &owned
    } else {
        pixels
    };

    let writer = DataWriter::new().map_err(|e| format!("OCR buffer failed: {e}"))?;
    writer.WriteBytes(&src.bgra).map_err(|e| format!("OCR write failed: {e}"))?;
    let buf = writer.DetachBuffer().map_err(|e| format!("OCR detach failed: {e}"))?;
    let sb = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, src.w as i32, src.h as i32)
        .map_err(|e| format!("OCR bitmap failed: {e}"))?;
    let ocr = engine
        .RecognizeAsync(&sb)
        .map_err(|e| format!("OCR start failed: {e}"))?
        .join()
        .map_err(|e| format!("OCR failed: {e}"))?;

    let mut lines = Vec::new();
    if let Ok(list) = ocr.Lines() {
        let count = list.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(line) = list.GetAt(i) {
                if let Ok(text) = line.Text() {
                    let s = text.to_string_lossy();
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        lines.push(trimmed.to_string());
                    }
                }
            }
        }
    }
    if lines.is_empty() {
        let fallback = ocr.Text().map(|t| t.to_string_lossy().trim().to_string()).unwrap_or_default();
        if fallback.is_empty() {
            return Err("No text recognized in selection".into());
        }
        return Ok(fallback);
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_tiny_empty_crops() {
        let p = Pixels { w: 2, h: 2, bgra: vec![0; 16] };
        assert!(recognize(&p).is_err());
    }
}
