//! Bounded image and document previews. Keep the vector source for zooming.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, imageops};
use resvg::{tiny_skia, usvg};

#[cfg(target_os = "macos")]
mod pdf;

const MAX_BYTES: usize = 128 << 20;
const MAX_SVG_BYTES: usize = 16 << 20;
const MAX_INPUT_PIXELS: u64 = 48 << 20;
const MAX_RENDER_PIXELS: u64 = 16 << 20;
const MAX_SIDE: u32 = 16_384;

/// An immutable source. Use an Arc to share it across background render jobs.
pub struct Media(Source);

enum Source {
    Bitmap(RgbaImage),
    Vector(Box<usvg::Tree>),
    #[cfg(target_os = "macos")]
    Pdf(pdf::Document),
}

/// Row-major, tightly packed, straight-alpha RGBA8 pixels starting at top left.
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn open(path: &Path) -> Result<Media, String> {
    let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    from_bytes(&bytes, extension)
}

/// The extension is a hint for SVG and PDF. Bitmap formats use their signatures.
pub fn from_bytes(data: &[u8], extension: &str) -> Result<Media, String> {
    if data.len() > MAX_BYTES {
        return Err("Media exceeds the 128 MiB input limit".into());
    }
    let extension = extension.trim_start_matches('.');
    let source = if extension.eq_ignore_ascii_case("pdf") || data.starts_with(b"%PDF-") {
        #[cfg(target_os = "macos")]
        {
            Source::Pdf(pdf::Document::new(data)?)
        }
        #[cfg(not(target_os = "macos"))]
        return Err("PDF preview currently requires macOS".into());
    } else if extension.eq_ignore_ascii_case("svg") || data.trim_ascii_start().starts_with(b"<") {
        Source::Vector(Box::new(vector(data)?))
    } else {
        Source::Bitmap(bitmap(data)?)
    };
    Ok(Media(source))
}

impl Media {
    pub fn pages(&self) -> usize {
        match &self.0 {
            #[cfg(target_os = "macos")]
            Source::Pdf(doc) => doc.pages(),
            _ => 1,
        }
    }

    /// Native pixel size or PDF points, including page rotation. Pages are zero-based.
    /// Returns zero dimensions for an invalid page.
    pub fn size(&self, page: usize) -> (f32, f32) {
        if page >= self.pages() {
            return (0., 0.);
        }
        match &self.0 {
            Source::Bitmap(image) => (image.width() as f32, image.height() as f32),
            Source::Vector(tree) => (tree.size().width(), tree.size().height()),
            #[cfg(target_os = "macos")]
            Source::Pdf(doc) => doc.size(page),
        }
    }

    pub fn render(&self, page: usize, scale: f32) -> Result<Raster, String> {
        let (w, h) = self.size(page);
        if !(w > 0. && h > 0. && scale.is_finite() && scale > 0.) {
            return Err("Invalid page or zoom".into());
        }
        let width = (w * scale).round().max(1.) as u32;
        let height = (h * scale).round().max(1.) as u32;
        if width.max(height) > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_RENDER_PIXELS
        {
            return Err("Preview exceeds the render limit. Zoom out to continue.".into());
        }
        let rgba = match &self.0 {
            Source::Bitmap(image) => resize(image, width, height)?,
            Source::Vector(tree) => {
                let mut canvas =
                    tiny_skia::Pixmap::new(width, height).ok_or("Unable to allocate SVG canvas")?;
                let transform =
                    tiny_skia::Transform::from_scale(width as f32 / w, height as f32 / h);
                resvg::render(tree, transform, &mut canvas.as_mut());
                canvas.take_demultiplied()
            }
            #[cfg(target_os = "macos")]
            Source::Pdf(doc) => doc.draw(page, width, height)?,
        };
        Ok(Raster {
            width,
            height,
            rgba,
        })
    }
}

// Filtering straight RGBA lets invisible RGB bleed into the edges of icons.
// Premultiply just the sampled pixels without copying the entire source.
struct Premultiplied<'a>(&'a RgbaImage);

impl image::GenericImageView for Premultiplied<'_> {
    type Pixel = image::Rgba<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let [r, g, b, a] = self.0.get_pixel(x, y).0;
        let p = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
        image::Rgba([p.red(), p.green(), p.blue(), a])
    }
}

fn resize(image: &RgbaImage, width: u32, height: u32) -> Result<Vec<u8>, String> {
    if image.dimensions() == (width, height) {
        return Ok(image.as_raw().clone());
    }
    let view = Premultiplied(image);
    // Avoid the intermediate float buffer for very large photos.
    let scaled = if width < image.width() && u64::from(image.width()) * u64::from(height) > 8 << 20
    {
        imageops::thumbnail(&view, width, height)
    } else {
        imageops::resize(&view, width, height, imageops::FilterType::Triangle)
    };
    let size = tiny_skia::IntSize::from_wh(width, height).ok_or("Invalid image dimensions")?;
    let pixmap =
        tiny_skia::Pixmap::from_vec(scaled.into_raw(), size).ok_or("Invalid RGBA buffer")?;
    Ok(pixmap.take_demultiplied())
}

fn bitmap(data: &[u8]) -> Result<RgbaImage, String> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(MAX_INPUT_PIXELS * 4);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_INPUT_PIXELS
        || decoder.total_bytes() > MAX_INPUT_PIXELS * 4
    {
        return Err("Image too large to decode".into());
    }
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

fn vector(data: &[u8]) -> Result<usvg::Tree, String> {
    if data.len() > MAX_SVG_BYTES {
        return Err("SVG exceeds the 16 MiB input limit".into());
    }
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        Arc::new(fonts)
    });
    let mut options = usvg::Options {
        max_depth: 96,
        image_href_resolver: usvg::ImageHrefResolver {
            // Untrusted documents must never open a local or remote resource.
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, bytes, _| embedded_image(bytes)),
        },
        ..Default::default()
    };
    if data.windows(5).any(|s| s == b"<text") {
        options.fontdb = FONTS.clone();
    }
    usvg::Tree::from_data(data, &options).map_err(|e| e.to_string())
}

fn embedded_image(data: Arc<Vec<u8>>) -> Option<usvg::ImageKind> {
    let reader = ImageReader::new(Cursor::new(&**data))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if w.max(h) > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_RENDER_PIXELS {
        return None;
    }
    match format {
        ImageFormat::Png => Some(usvg::ImageKind::PNG(data)),
        ImageFormat::Jpeg => Some(usvg::ImageKind::JPEG(data)),
        ImageFormat::WebP => Some(usvg::ImageKind::WEBP(data)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
