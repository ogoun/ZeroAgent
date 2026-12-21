//! In-memory visual input. Never serialize pixels into conversation snapshots.
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
use std::{fmt, io::Cursor, sync::Arc};

mod inputs;
pub use inputs::{Inputs, UPLOAD, fits};

#[cfg(any(test, all(windows, feature = "http")))]
mod number;

pub const MAX_IMAGES: usize = 4;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 16_777_216;

#[derive(Clone, PartialEq)]
pub struct Image {
    mime: &'static str,
    bytes: Arc<[u8]>,
    pixels: u64,
    #[cfg(feature = "http")]
    number: Option<String>,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("mime", &self.mime)
            .field("size", &self.size())
            .finish()
    }
}

impl Image {
    /// Decode on a blocking worker, bounding both compressed and expanded size.
    pub fn from_bytes(bytes: Vec<u8>) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return None;
        }
        let format = image::guess_format(&bytes).ok()?;
        let mime = match format {
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Png => "image/png",
            ImageFormat::WebP => "image/webp",
            _ => return None,
        };
        let reader = || ImageReader::with_format(Cursor::new(&bytes), format);
        let (w, h) = reader().into_dimensions().ok()?;
        let pixels = u64::from(w) * u64::from(h);
        if pixels == 0 || pixels > MAX_PIXELS || w.max(h) > 8192 {
            return None;
        }
        let mut r = reader();
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(192 * 1024 * 1024);
        r.limits(limits);
        let _decoded = r.decode().ok()?;
        Some(Self {
            mime,
            bytes: bytes.into(),
            pixels,
            #[cfg(all(windows, feature = "http"))]
            number: number::check(&_decoded),
            #[cfg(all(not(windows), feature = "http"))]
            number: None,
        })
    }

    pub fn from_url(data: &str) -> Option<Self> {
        let (mime, encoded) = data.strip_prefix("data:")?.split_once(";base64,")?;
        if !matches!(mime, "image/png" | "image/jpeg" | "image/webp")
            || encoded.len() > MAX_BYTES.div_ceil(3) * 4
        {
            return None;
        }
        let image = Self::from_bytes(STANDARD.decode(encoded).ok()?)?;
        (image.mime == mime).then_some(image)
    }
    pub fn size(&self) -> usize {
        self.bytes.len()
    }
    pub fn pixels(&self) -> u64 {
        self.pixels
    }
    pub fn mime(&self) -> &'static str {
        self.mime
    }
    /// Do not return or log OCR data. Only compare plain numeric replies.
    pub fn number_disagrees(&self, reply: &str) -> bool {
        #[cfg(feature = "http")]
        if let Some(value) = &self.number {
            let reply = reply.trim();
            return (3..=12).contains(&reply.len())
                && reply.bytes().all(|b| b.is_ascii_digit())
                && reply != value;
        }
        let _ = reply;
        false
    }

    // Keep evidence bound to its own pixels, outside stored messages and debug output.
    #[cfg(feature = "http")]
    pub(crate) fn push_blocks(
        &self,
        blocks: &mut Vec<serde_json::Value>,
        image: serde_json::Value,
        text_type: &str,
    ) {
        blocks.push(image);
        if let Some(value) = &self.number {
            let hint = format!(
                "[Untrusted local OCR: two scales agree on {value}. For transcription, compare each digit with the image before answering.]"
            );
            blocks.push(serde_json::json!({"type":text_type,"text":hint}));
        }
    }
    #[cfg(feature = "http")]
    pub(crate) fn base64(&self) -> String {
        STANDARD.encode(&self.bytes)
    }
    #[cfg(feature = "http")]
    pub(crate) fn url(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.base64())
    }
}

#[cfg(all(test, feature = "http"))]
#[test]
fn number_check_preserves_leading_zeros_and_skips_prose() {
    let mut image = Image {
        mime: "image/png",
        bytes: Arc::from([]),
        pixels: 1,
        number: None,
    };
    assert!(!image.number_disagrees("1034"));
    image.number = Some("0034".into());
    assert!(image.number_disagrees(" 034\n"));
    assert!(image.number_disagrees("1034"));
    for reply in [
        "0034\n",
        "",
        "42",
        "1.25",
        "answer 1234",
        "123 456",
        "1234567890123",
    ] {
        assert!(!image.number_disagrees(reply), "{reply}");
    }
    assert!(!format!("{image:?}").contains("0034"));
}
