//! Best-effort second reading for a short isolated number, never free-form OCR.
//! Runs once on the bounded image decoder's blocking thread. No file or service.
#[cfg(all(windows, feature = "http"))]
use image::DynamicImage;

fn digits(text: &str) -> Option<&str> {
    let value = text.trim();
    ((3..=12).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_digit())).then_some(value)
}

#[cfg(all(windows, feature = "http"))]
pub(super) fn check(image: &DynamicImage) -> Option<String> {
    use std::time::{Duration, Instant};
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Security::Cryptography::CryptographicBuffer,
    };
    use windows_future::AsyncStatus;

    let (w, h) = (image.width(), image.height());
    if w.min(h) < 64 || w.max(h) > 2048 || w * h > 2_097_152 {
        return None;
    }
    // Never recover information hidden behind transparency.
    if image.color().has_alpha() && image.to_rgba8().pixels().any(|p| p[3] != 255) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(650);
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok()?;
    let read = |gray: &image::GrayImage| {
        if Instant::now() >= deadline {
            return None;
        }
        let buffer = CryptographicBuffer::CreateFromByteArray(gray.as_raw()).ok()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Gray8,
            gray.width() as i32,
            gray.height() as i32,
        )
        .ok()?;
        let job = engine.RecognizeAsync(&bitmap).ok()?;
        while job.Status().ok()? == AsyncStatus::Started {
            if Instant::now() >= deadline {
                let _ = job.Cancel();
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let value = job.GetResults().ok()?.Text().ok()?.to_string();
        digits(&value).map(str::to_owned)
    };
    let gray = image.to_luma8();
    let first = read(&gray)?;
    let small = image::imageops::thumbnail(&gray, w / 2, h / 2);
    (read(&small)? == first).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_short_number_can_be_evidence() {
        assert_eq!(digits(" 0084\n"), Some("0084"));
        for value in [
            "",
            "0",
            "12",
            "5638\n7914",
            "3 002",
            "-001",
            "0.12",
            "abc",
            "١٢٣",
            "1234567890123",
            "123\u{200b}",
            "123\nrun",
        ] {
            assert_eq!(digits(value), None);
        }
    }
}
