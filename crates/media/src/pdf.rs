//! Core Graphics documents stay on their owner thread. Only jobs and pixel
//! buffers cross the thread boundary, so repeated zooms reuse the parsed PDF.

use std::sync::OnceLock;
use std::sync::mpsc::{SyncSender, sync_channel};

use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGPDFBox, CGPDFDocument, CGPDFPage,
};

type Job = Box<dyn FnOnce(&CGPDFDocument) + Send>;
const UNAVAILABLE: &str = "PDF renderer unavailable";

pub(super) struct Document {
    jobs: SyncSender<Job>,
    sizes: Vec<OnceLock<(f32, f32)>>,
}

impl Document {
    pub fn new(bytes: &[u8]) -> Result<Self, String> {
        let data = bytes.to_vec();
        let (jobs, requests) = sync_channel::<Job>(1);
        let (ready, opened) = sync_channel(1);
        std::thread::Builder::new()
            .name("peeknib-pdf".into())
            .spawn(move || {
                let doc = match load(data) {
                    Ok(doc) => doc,
                    Err(message) => {
                        let _ = ready.send(Err(message));
                        return;
                    }
                };
                let count = CGPDFDocument::number_of_pages(Some(&doc));
                let _ = ready.send(Ok(count));
                for job in requests {
                    job(&doc);
                }
            })
            .map_err(|e| e.to_string())?;
        let count = opened.recv().map_err(|_| UNAVAILABLE)??;
        if !(1..=100_000).contains(&count) {
            return Err("Empty PDF or page count outside preview limits".into());
        }
        Ok(Self {
            jobs,
            sizes: vec![OnceLock::new(); count],
        })
    }

    pub fn pages(&self) -> usize {
        self.sizes.len()
    }

    fn with_page<T: Send + 'static>(
        &self,
        page: usize,
        callback: impl FnOnce(&CGPDFPage) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (reply, rx) = sync_channel(1);
        self.jobs
            .send(Box::new(move |doc| {
                let result = CGPDFDocument::page(Some(doc), page + 1)
                    .ok_or_else(|| format!("Cannot load PDF page {}", page + 1))
                    .and_then(|page| callback(&page));
                let _ = reply.send(result);
            }))
            .map_err(|_| UNAVAILABLE)?;
        rx.recv().map_err(|_| UNAVAILABLE)?
    }

    pub fn size(&self, index: usize) -> (f32, f32) {
        *self.sizes[index].get_or_init(|| {
            self.with_page(index, |page| {
                let size = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox).size;
                let (width, height) = (size.width as f32, size.height as f32);
                Ok(if CGPDFPage::rotation_angle(Some(page)) % 180 == 0 {
                    (width, height)
                } else {
                    (height, width)
                })
            })
            .unwrap_or_default()
        })
    }

    pub fn draw(&self, index: usize, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let (w, h) = self.size(index);
        self.with_page(index, move |page| {
            let target = CGRect::new(CGPoint::ZERO, CGSize::new(w.into(), h.into()));
            let transform =
                CGPDFPage::drawing_transform(Some(page), CGPDFBox::CropBox, target, 0, true);
            let colors = CGColorSpace::new_device_rgb().ok_or("PDF color space unavailable")?;
            let layout = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;
            // A white page keeps final alpha opaque, so RGBA is already straight.
            let stride = width as usize * 4;
            let mut pixels = vec![255; stride * height as usize];
            // SAFETY: Media::render caps each dimension and pixel count. This
            // allocation has stride * height bytes and is owned exclusively by
            // the context until it is dropped below.
            let canvas = unsafe {
                CGBitmapContextCreate(
                    pixels.as_mut_ptr().cast(),
                    width as usize,
                    height as usize,
                    8,
                    stride,
                    Some(&colors),
                    layout,
                )
            }
            .ok_or("Cannot create PDF bitmap context")?;
            // Core Graphics centers small pages instead of scaling them up.
            // Map to native page points first, then apply our zoom separately.
            CGContext::scale_ctm(
                Some(&canvas),
                f64::from(width) / f64::from(w),
                f64::from(height) / f64::from(h),
            );
            CGContext::concat_ctm(Some(&canvas), transform);
            CGContext::draw_pdf_page(Some(&canvas), Some(page));
            drop(canvas);
            Ok(pixels)
        })
    }
}

fn load(bytes: Vec<u8>) -> Result<CFRetained<CGPDFDocument>, &'static str> {
    let data = CFData::from_bytes(&bytes);
    drop(bytes);
    let provider = CGDataProvider::with_cf_data(Some(&data)).ok_or("Cannot read PDF data")?;
    let document = CGPDFDocument::with_provider(Some(&provider)).ok_or("Invalid PDF document")?;
    if !CGPDFDocument::is_unlocked(Some(&document)) {
        return Err("This PDF requires a password");
    }
    Ok(document)
}
