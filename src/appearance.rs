//! Two material treatments, independent from the document view and light/dark mode.
use crate::{
    app::App,
    canvas::*,
    preview::{BOTTOM, SIDE, TOP},
};
use clap::ValueEnum;
use oxiview::{
    PixelSize, Rect, RgbaImage,
    luminous::{self, AuroraLightFieldSpec, LuminousAppearance, LuminousPalette},
    window::Primitive,
};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, ValueEnum)]
pub enum Skin {
    #[default]
    #[value(alias = "a")]
    Porcelain,
    #[value(alias = "c")]
    Islet,
}
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, ValueEnum)]
pub enum ViewMode {
    #[default]
    Read,
    Write,
    Split,
}
impl ViewMode {
    pub fn index(self) -> usize {
        match self {
            Self::Read => 0,
            Self::Write => 1,
            Self::Split => 2,
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
pub struct Regions {
    pub editor: Rect,
    pub preview: Rect,
    pub sidebar: Rect,
    pub sheet: Rect,
}

fn preference_path(name: &str) -> io::Result<PathBuf> {
    #[cfg(test)]
    let dir = crate::source::scratch()?;
    #[cfg(not(test))]
    let dir = std::env::home_dir()
        .ok_or_else(|| io::Error::other("No home directory"))?
        .join(".peeknib");
    Ok(dir.join(name))
}
pub fn preferred_skin() -> Skin {
    preference_path("skin")
        .and_then(fs::read_to_string)
        .ok()
        .and_then(|s| Skin::from_str(s.trim(), true).ok())
        .unwrap_or_default()
}
pub fn save_skin(skin: Skin) -> io::Result<()> {
    save_pref(
        "skin",
        if skin == Skin::Porcelain {
            "porcelain"
        } else {
            "islet"
        },
    )
}
pub fn preferred_vim() -> bool {
    !preference_path("vim")
        .and_then(fs::read_to_string)
        .is_ok_and(|v| v.trim() == "off")
}
pub fn save_vim(on: bool) -> io::Result<()> {
    save_pref("vim", if on { "on" } else { "off" })
}
fn save_pref(name: &str, value: &str) -> io::Result<()> {
    let path = preference_path(name)?;
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("Invalid preference path"))?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(f, "{value}")?;
    f.persist(path)?;
    Ok(())
}

pub fn optics(dark: bool) -> LuminousPalette {
    LuminousPalette::for_appearance(
        if dark {
            LuminousAppearance::ObsidianDark
        } else {
            LuminousAppearance::PorcelainLight
        },
        218.,
    )
}

#[derive(Default)]
pub struct Materials {
    pub pulse: crate::ui::controls::Pulse,
    sea: Option<RgbaImage>,
    aurora: [Option<RgbaImage>; 2],
    pub controls: crate::ui::controls::Controls,
}
impl Materials {
    pub fn backdrop(&mut self, c: &mut Canvas, bounds: Rect, skin: Skin, dark: bool) -> Result {
        let l = optics(dark);
        c.fill(bounds, 0., c.p.bg)?;
        if skin == Skin::Porcelain {
            // The light field is intentionally low-frequency. Stretch one cached
            // sample per appearance instead of continuously rendering during idle.
            let image = self.aurora[dark as usize].get_or_insert_with(|| {
                luminous::render_aurora_cpu(
                    AuroraLightFieldSpec {
                        appearance: l.appearance,
                        accent_hue_deg: l.accent_hue_deg,
                        pointer: (0.84, 0.1),
                        time_secs: 7.4,
                    },
                    PixelSize {
                        width: 180,
                        height: 112,
                    },
                )
            });
            c.draw(Primitive::Image(bounds, image.clone()))?;
            return c.fill(
                bounds,
                0.,
                luminous::with_alpha(c.p.bg, if dark { 0.81 } else { 0.38 }),
            );
        }
        if self.sea.is_none() {
            let raster = peeknib_media::from_bytes(include_bytes!("../assets/islet.jpg"), "jpg")
                .map_err(error)?
                .render(0, 1.)
                .map_err(error)?;
            self.sea = Some(
                RgbaImage::new(
                    PixelSize {
                        width: raster.width,
                        height: raster.height,
                    },
                    raster.rgba,
                )
                .map_err(error)?,
            );
        }
        if let Some(img) = &self.sea {
            let (w, h) = (bounds.size().width(), bounds.size().height());
            let scale = (w / img.width() as f64).max(h / img.height() as f64);
            let (iw, ih) = (img.width() as f64 * scale, img.height() as f64 * scale);
            c.draw(Primitive::Image(
                rect((w - iw) * 0.62, (h - ih) * 0.5, iw, ih),
                img.clone(),
            ))?;
            c.fill(
                bounds,
                0.,
                luminous::with_alpha(c.p.bg, if dark { 0.64 } else { 0.07 }),
            )?;
        }
        Ok(())
    }
}

impl App {
    pub fn layout_regions(&mut self) -> Result {
        if self.view.skin != self.skin || self.view.mode != self.mode {
            self.view.skin = self.skin;
            self.view.mode = self.mode;
            self.view.invalidate();
        }
        let (w, h) = (self.size.width(), self.size.height());
        let right = if self.writing() {
            self.desk.width(w)
        } else {
            0.
        };
        let available = (w - right).max(1.);
        let islet = self.skin == Skin::Islet;
        let split = self.mode == ViewMode::Split;
        let show_nav = self.view.sidebar
            && !self.view.nav.is_empty()
            && available >= if split { 1020. } else { 650. };
        let bar = if w < 620. {
            TOP
        } else if split {
            60.
        } else {
            76.
        };
        let footer = if islet && !split && h >= 460. {
            90.
        } else if split {
            36.
        } else if w < 620. {
            BOTTOM
        } else {
            54.
        };
        let mut regions = Regions::default();
        let side = if show_nav {
            SIDE.min(available * 0.222)
        } else {
            0.
        };
        let pad = if islet {
            (available * 0.024).clamp(8., 32.)
        } else {
            0.
        };
        let offset = if show_nav { side + pad } else { 0. };
        let top = bar + if islet { 10. } else { 0. };
        let height = (h - top - footer).max(1.);
        let space = (available - offset - 2. * pad).max(1.);
        let (width, x) =
            if islet && !split && matches!(self.view.body(), Some(crate::source::Body::Rich(..))) {
                let width = space.min(760.).min((available * 0.66).max(630.));
                (width, ((available - width) * 0.5).max(offset + pad))
            } else {
                (space, offset + pad)
            };
        regions.sheet = rect(x, top, width, height);
        if show_nav {
            let headroom = if islet && height > 490. { 44. } else { 0. };
            let extent =
                (48. + self.view.nav.len() as f64 * 30. + 14.).min((height - headroom).max(1.));
            regions.sidebar = rect(
                pad,
                top + headroom,
                side,
                if islet { extent } else { height },
            );
        }
        let inset = if islet { (height * 0.045).min(29.) } else { 0. };
        match self.mode {
            ViewMode::Read => regions.preview = rect(x, top + inset, width, height - 2. * inset),
            ViewMode::Write => {
                let margin = if islet {
                    (width * 0.088).clamp(12., 76.)
                } else {
                    ((width - 780.) * 0.5).max(18.)
                };
                let top_pad = (height * 0.08).min(if islet { 66. } else { 44. });
                regions.editor = rect(
                    x + margin,
                    top + top_pad,
                    (width - margin * 2.).max(1.),
                    (height - 2. * top_pad).max(1.),
                );
            }
            ViewMode::Split => {
                let min_side = (width * 0.5).min(230.);
                let seam = (width * self.split_ratio)
                    .clamp(min_side, width - min_side)
                    .round();
                let head = if height > 200. { 50. } else { 0. };
                let gutter = inset.min(12.);
                regions.editor = rect(
                    x + gutter,
                    top + head + 10.,
                    (seam - gutter - 1.).max(1.),
                    (height - head - 20. - gutter).max(1.),
                );
                regions.preview = rect(
                    x + seam + 1.,
                    top + head,
                    (width - seam - 1.).max(1.),
                    (height - head - gutter).max(1.),
                );
            }
        }
        self.regions = regions;
        let readonly = !self.can_write();
        if let Some(f) = &mut self.field {
            f.panel_width = right;
            f.configure(
                self.size,
                regions.editor,
                self.mode,
                self.skin,
                self.palettes[self.dark as usize],
                readonly,
            )?;
        }
        Ok(())
    }
}
