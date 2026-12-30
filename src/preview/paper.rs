//! Typography and title-page geometry for the three reading surfaces.
use super::{Format, Kind, Row, Skin, Target, ViewMode};
use crate::canvas::*;
use oxiview::{
    PixelSize, Point, Rect, RgbaImage,
    text::{TextAlign, TextLayout, TextOverflow},
    window::Primitive,
};
use std::sync::LazyLock;

// The original Porcelain design's voyage.svg, rasterized once at 2× with
// peeknib-media. Avoid parsing thousands of contour segments on cold start.
// This ornament is separate from the document and its search index.
static CHART: LazyLock<Option<RgbaImage>> = LazyLock::new(|| {
    let media = peeknib_media::from_bytes(include_bytes!("../../assets/voyage.png"), "png").ok()?;
    let raster = media.render(0, 1.).ok()?;
    RgbaImage::new(
        PixelSize {
            width: raster.width,
            height: raster.height,
        },
        raster.rgba,
    )
    .ok()
});

const SERIF: &str =
    r#""Songti SC", "STSong", "Noto Serif CJK SC", "Source Han Serif SC", Georgia, serif"#;
#[derive(Clone, Copy)]
pub(super) struct Column {
    pub prose: bool,
    pub md: bool,
    pub margin: f64,
    pub width: f64,
    skin: Skin,
    split: bool,
}

impl Column {
    pub fn new(format: Format, width: f64, skin: Skin, mode: ViewMode) -> Self {
        let md = format == Format::Markdown;
        let prose = md || format == Format::Text;
        let split = mode == ViewMode::Split;
        let margin = if !prose {
            78.
        } else if width < 490. {
            32.
        } else if split {
            ((width - 622.) * 0.5).max((width * 0.07).min(60.))
        } else if skin == Skin::Porcelain {
            ((width - 872.) * 0.5).max((width * 0.08).min(72.))
        } else {
            ((width - 612.) * 0.5).max((width * 0.09).min(68.))
        };
        let width = width - margin - if prose { margin } else { 16. };
        Self {
            md,
            prose,
            margin: margin.round(),
            width: width.round().max(36.),
            skin,
            split,
        }
    }

    fn atlas(self) -> bool {
        !self.split && self.skin == Skin::Porcelain
    }
    fn sheet(self) -> bool {
        !self.split && self.skin == Skin::Islet
    }

    pub fn indent(self, row: &Row) -> f64 {
        (row.depth as f64 * 16.).min(self.width * 0.65)
    }

    pub fn padding(self, row: &Row) -> f64 {
        if row.kind == Kind::Quote {
            if self.atlas() { 31. } else { 21. }
        } else if self.md && row.kind == Kind::Code {
            14.
        } else {
            0.
        }
    }

    pub fn available(self, row: &Row) -> f64 {
        (self.width
            - self.indent(row)
            - self.padding(row) * if row.kind == Kind::Quote { 1. } else { 2. })
        .max(36.)
    }

    pub fn spacing(self, rows: &[Row], index: usize, zoom: f64) -> (f64, f64) {
        if !self.prose {
            return (1., 1.);
        }
        let compact = self.width < 500.;
        let (before, after) = match rows[index].kind {
            Kind::Heading(1) if index == 0 => {
                if self.sheet() {
                    (
                        if compact { 34. } else { 60. },
                        if compact { 18. } else { 41. },
                    )
                } else if self.atlas() {
                    let rise = (self.width * 0.071).clamp(34., 64.);
                    (rise, rise * 0.67 + 10.)
                } else {
                    (39., 18.)
                }
            }
            Kind::Heading(1 | 2) => (18., 12.),
            Kind::Heading(_) => (12., 9.),
            Kind::Code => (
                if index > 0 && rows[index - 1].kind == Kind::Code {
                    1.
                } else {
                    11.
                },
                if rows.get(index + 1).is_some_and(|r| r.kind == Kind::Code) {
                    1.
                } else {
                    23.
                },
            ),
            Kind::Rule => (2., 5.),
            Kind::Quote => (9., 14.),
            Kind::Body if self.md => (0., if compact { 10. } else { 16. }),
            _ => (0., 3.),
        };
        let spacing = zoom.clamp(0.75, 1.4);
        ((before * spacing).round(), (after * spacing).round())
    }

    pub fn layout(self, c: &mut Canvas, row: &Row, zoom: f64) -> Result<TextLayout> {
        let wrap = self.prose.then_some(self.available(row));
        if self.md && row.kind == Kind::Code {
            let mut style = font(14. * zoom, c.p.ink, 400);
            style.line_height = 1.58;
            style.family = Some("Menlo, Consolas, monospace".into());
            style.overflow = TextOverflow::Ellipsis;
            style.max_lines = Some(2 + row.spans.iter().map(|s| s.text.len()).sum::<usize>());
            return c.inline(&row.spans, &style, wrap);
        }
        if !self.prose || !matches!(row.kind, Kind::Body | Kind::Heading(_) | Kind::Quote) {
            return c.paragraph(row, wrap, zoom);
        }
        let wide = ((self.width - 360.) / 380.).clamp(0., 1.);
        let body = if self.split {
            16. + 2. * wide
        } else {
            17.5 + 3.5 * wide
        };
        let heading = if self.split {
            29. + 6. * wide
        } else {
            31. + 11. * wide
        };
        let (size, weight) = match row.kind {
            Kind::Heading(1) => (heading, 700),
            Kind::Heading(2) => (body + 5., 650),
            Kind::Heading(3) => (body + 2., 630),
            Kind::Heading(_) => (body, 630),
            Kind::Quote => (body * 0.96, 500),
            _ => (body, 400),
        };
        let color = if row.kind == Kind::Quote {
            if self.atlas() { c.p.accent } else { c.p.dim }
        } else {
            c.p.ink
        };
        let mut style = font(size * zoom, color, weight);
        style.line_height = if matches!(row.kind, Kind::Heading(_)) {
            1.4
        } else if self.width < 480. {
            1.72
        } else {
            1.88
        };
        if !self.split && !matches!(row.kind,Kind::Heading(n) if n>1) {
            style.family = Some(SERIF.into());
            style.tracking = if row.kind == Kind::Heading(1) {
                1.8 * zoom
            } else {
                0.45 * zoom
            };
        }
        if self.sheet() && row.kind == Kind::Heading(1) {
            style.align = TextAlign::Center;
        }
        // Enable emergency breaks in unspaced links and long headings.
        style.overflow = TextOverflow::Ellipsis;
        style.max_lines = Some(2 + row.spans.iter().map(|s| s.text.len()).sum::<usize>());
        let text = c.inline(&row.spans, &style, wrap)?;
        // Move a few characters to sparse final lines without adding another
        // line or changing byte offsets used by selection and search.
        if row.kind == Kind::Body
            && (2..=4).contains(&text.line_count())
            && let Some(width) = wrap
        {
            let source = text.source_text();
            if let Some((last, _)) = source.char_indices().next_back()
                && text
                    .selection_rects(last..source.len())
                    .last()
                    .is_some_and(|r| r.edges()[2] < width * 0.2)
            {
                let balanced = text.rewrap(Some(width * 0.86)).map_err(error)?;
                if balanced.line_count() == text.line_count() {
                    return Ok(balanced);
                }
            }
        }
        Ok(text)
    }

    pub fn quote(self, c: &mut Canvas, origin: Point, h: f64, zoom: f64) -> Result {
        if self.atlas() {
            let mut style = font(46. * zoom.min(1.35), c.p.accent, 600);
            style.family = Some("Georgia, serif".into());
            c.label(
                "“",
                rect(origin.x(), origin.y() + 6. * zoom, 30., 28. * zoom),
                style,
            )
        } else {
            c.fill(
                rect(origin.x(), origin.y() + 2., 2., h - 4.),
                1.,
                c.p.accent,
            )
        }
    }

    fn caption(self, target: &Target, title: &str) -> String {
        if let Some(project) = &target.project
            && let Ok(index) = project.chapters.binary_search(&target.path)
        {
            let n = index + 1;
            return if self.sheet() {
                format!("第 {n:02} 章")
            } else {
                format!("{n:02}   /   {:02}", project.chapters.len())
            };
        }
        if target.local()
            && let Some(stem) = target.path.file_stem().and_then(|s| s.to_str())
            && let Some((prefix, rest)) = stem.split_once([' ', '-', '_', '·', '、', '.'])
            && (1..=3).contains(&prefix.len())
            && prefix.bytes().all(|b| b.is_ascii_digit())
            && rest.trim() == title.trim()
        {
            return format!("第 {prefix} 章");
        }
        target.name()
    }
    pub fn cover(
        self,
        c: &mut Canvas,
        r: Rect,
        title: &TextLayout,
        target: &Target,
        zoom: f64,
        before: f64,
    ) -> Result {
        let [left, top, right, bottom] = r.edges();
        let label = self.caption(target, title.source_text());
        let label_y = top + before - 30.;
        let mut meta = font(12., if self.sheet() { c.p.dim } else { c.p.accent }, 500);
        meta.tabular_nums = true;
        meta.tracking = if self.sheet() { 1.8 } else { 1. };
        let mut meta_width = self.width;
        if self.sheet() {
            meta.align = TextAlign::Center;
            let center = left + self.width * 0.5;
            let offset = c
                .text
                .layout(&label, &meta, None)
                .map_err(error)?
                .size()
                .width()
                * 0.5
                + 15.;
            if offset + 28. < self.width / 2. {
                for x in [center - offset - 28., center + offset] {
                    c.fill(rect(x, label_y + 10., 28., 1.), 0., c.p.line)?;
                }
            }
        }
        if self.atlas() {
            let baseline = bottom - 22. * zoom.clamp(0.75, 1.4);
            c.fill(rect(left, baseline, self.width, 1.), 0., c.p.line)?;
            let w = (self.width - title.size().width() - 36.)
                .min(self.width * 0.55)
                .min((baseline - top) * 520. / 168.);
            if self.width >= 500.
                && title.line_count() == 1
                && w >= 210.
                && let Some(image) = CHART.as_ref()
            {
                let h = w * 168. / 520.;
                c.draw(Primitive::Image(
                    rect(right - w, top + (baseline - top - h) / 2., w, h),
                    image.clone(),
                ))?;
                meta_width = self.width - w - 20.;
            }
        }
        c.label(&label, rect(left, label_y, meta_width, 20.), meta)
    }
}
