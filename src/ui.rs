//! Desktop chrome. All content, including the editor, stays inside the oxiview scene.
pub(crate) mod controls;
mod hints;
mod menu;
mod toolbar;
use crate::{
    app::App,
    appearance::{Skin, ViewMode, optics},
    canvas::*,
    preview::{Action, BOTTOM, TOP},
    source::Body,
};
use oxiview::{
    Color, CornerRadii, Rect,
    luminous::with_alpha,
    text::TextAlign,
    window::{BackdropGroup, BlurQuality, PaintedScene, Primitive},
};

impl App {
    pub fn scene(&mut self, scale: f64) -> Result<PaintedScene> {
        if let Some(picker) = &mut self.finder {
            return picker.paint(self.size, scale);
        }
        self.layout_regions()?;
        self.view.caret_visible = self.reader_visible() && self.keys.blink;
        let overlay = self
            .field
            .as_mut()
            .map(|f| f.paint(self.size, scale))
            .transpose()?;
        let mut fonts = self.text.take().unwrap_or_default();
        let mut c = Canvas::new(
            &mut fonts,
            scale,
            self.palettes[self.dark as usize],
            overlay,
        )?;
        let (w, h) = (self.size.width(), self.size.height());
        self.view.hits.0.clear();
        self.materials.controls.prepare(self.dark);
        self.materials
            .backdrop(&mut c, rect(0., 0., w, h), self.skin, self.dark)?;
        if w >= 100. && h > TOP + BOTTOM {
            if self.view.doc.is_none() {
                self.welcome(&mut c, w, h)?;
            } else {
                self.paper(&mut c)?;
                if self.mode == ViewMode::Split {
                    self.split_chrome(&mut c)?;
                    if let Some(f) = &mut self.field {
                        f.gutter(&mut c, self.size)?
                    }
                }
                let area = self.regions.preview;
                if area.size().width() > 1. && area.size().height() > 1. {
                    self.motion.render(&mut self.view, &mut c, area)?;
                }
                if self.regions.sidebar.size().width() > 0. {
                    self.sidebar(&mut c)?
                }
            }
            if self.writing() {
                self.companion(&mut c, w, h)?;
                if let Some(f) = &mut self.field
                    && let Some((first, last)) = f.paragraph(self.size)?
                {
                    c.foreground()?;
                    let area = self.regions.editor;
                    let [left, top, _, bottom] = area.edges();
                    let mask = with_alpha(c.p.bg, 0.64);
                    c.clip(area, |c| {
                        c.fill(rect(left, top, area.size().width(), first - top), 0., mask)?;
                        c.fill(
                            rect(left, last, area.size().width(), bottom - last),
                            0.,
                            mask,
                        )
                    })?;
                }
                self.inline_hint(&mut c)?;
            }
            self.toolbar(&mut c, w)?;
            self.status(&mut c, w, h)?;
            if self.mode == ViewMode::Split || self.view.focus_nav || self.keys.notes_focus {
                let r = if self.view.focus_nav {
                    self.regions.sidebar
                } else if self.keys.notes_focus {
                    let width = self.desk.width(w);
                    rect(w - width, TOP, width, h - TOP - BOTTOM)
                } else if self.keys.preview_focus {
                    self.regions.preview
                } else {
                    self.regions.editor
                };
                let [x, y, right, _] = r.edges();
                c.fill(
                    rect(x + 2., y, (right - x - 4.).max(1.), 2.),
                    1.,
                    with_alpha(c.p.accent, 0.55),
                )?;
            }
            if let Some(text) = self
                .prefix_help()
                .map(str::to_owned)
                .or_else(|| self.keys.ex.as_ref().map(|s| format!(":{s}▏")))
            {
                c.foreground()?;
                let width = (w - 40.).clamp(20., 516.);
                let area = rect((w - width) / 2., h - 66., width, 44.);
                c.lift(area, 12.)?;
                c.fill(area, 12., c.p.ink)?;
                c.label(
                    &text,
                    rect(area.origin().x() + 17., h - 66., width - 30., 44.),
                    font(14., c.p.bg, 560),
                )?;
            }
            if self.help || self.menu {
                c.foreground()?;
                self.view.hits.0.clear();
                self.overlay(&mut c, w, h)?;
            }
        }
        if self.modifier_held() && !self.help {
            c.foreground()?;
            self.hints(&mut c)?;
        }
        let scene = c.paint;
        self.text = Some(fonts);
        Ok(scene)
    }

    fn paper(&self, c: &mut Canvas) -> Result {
        let r = self.regions;
        let p = c.p;
        let islet = self.skin == Skin::Islet;
        if islet {
            let mut panes = vec![(r.sheet, CornerRadii::uniform(18.))];
            if r.sidebar.size().width() > 0. {
                panes.push((r.sidebar, CornerRadii::uniform(17.)))
            }
            c.draw(Primitive::BackdropGroup(BackdropGroup {
                panes: panes.into(),
                sigma: 18.,
                quality: BlurQuality::Adaptive,
            }))?;
            c.lift(r.sheet, 18.)?;
            let paper = if self.dark { p.bg } else { rgb(0xfffefa) };
            c.fill(r.sheet, 18., with_alpha(paper, 0.955))?;
            c.outline(
                r.sheet,
                18.,
                with_alpha(rgb(0xffffff), if self.dark { 0.17 } else { 0.75 }),
            )?;
        }
        if self.mode == ViewMode::Split {
            let [x, y, _, bottom] = r.sheet.edges();
            let mid = r.preview.origin().x() - 1.;
            c.fill(
                rect(x, y, mid - x, bottom - y),
                if islet { 17. } else { 0. },
                with_alpha(p.panel, 0.80),
            )?;
            c.fill(rect(mid, y, 1., bottom - y), 0., p.line)?;
            c.fill(
                rect(mid - 1., (bottom + y) * 0.5 - 21., 3., 42.),
                1.5,
                with_alpha(p.dim, 0.46),
            )?;
        }
        Ok(())
    }
    fn split_chrome(&mut self, c: &mut Canvas) -> Result {
        let [left, top, right, _] = self.regions.sheet.edges();
        let mid = self.regions.preview.origin().x();
        if self.regions.preview.origin().y() - top < 40. {
            return Ok(());
        }
        let p = c.p;
        let fmt = self
            .view
            .doc
            .as_ref()
            .map(|d| d.label.as_str())
            .unwrap_or_default();
        c.fill(rect(left, top + 49., right - left, 1.), 0., p.line)?;
        c.label(
            if self.can_write() {
                "源码"
            } else {
                "源码 · 只读"
            },
            rect(left + 20., top, mid - left - 36., 49.),
            font(13., p.ink, 560),
        )?;
        if mid - left > 188. {
            let mut label = font(11., p.dim, 530);
            label.align = TextAlign::End;
            c.label(fmt, rect(mid - 100., top, 78., 49.), label)?;
        }
        c.label(
            "实时预览",
            rect(mid + 20., top, right - mid - 40., 49.),
            font(13., p.ink, 560),
        )?;
        if right - mid > 245. {
            let x = right - 126.;
            self.button(
                c,
                rect(x, top + 11., 28., 28.),
                "−",
                Action::Zoom(-1),
                false,
            )?;
            self.button(
                c,
                rect(x + 30., top + 11., 51., 28.),
                &format!("{:.0}%", self.view.zoom * 100.),
                Action::Zoom(0),
                false,
            )?;
            self.button(
                c,
                rect(x + 83., top + 11., 28., 28.),
                "+",
                Action::Zoom(1),
                false,
            )?;
        }
        Ok(())
    }
    pub(crate) fn modifier_held(&self) -> bool {
        let m = self.keys.modifiers;
        m.meta || m.control || m.alt
    }
    pub(crate) fn hover(&self, area: Rect) -> bool {
        let [l, t, r, b] = area.edges();
        self.pointer
            .is_some_and(|p| p.x() >= l && p.x() < r && p.y() >= t && p.y() < b)
    }
    pub(crate) fn button(
        &mut self,
        c: &mut Canvas,
        r: Rect,
        s: &str,
        a: Action,
        selected: bool,
    ) -> Result {
        if selected || self.hover(r) {
            c.fill(
                r,
                8.,
                if selected {
                    c.p.tint
                } else {
                    with_alpha(c.p.dim, 0.12)
                },
            )?;
        }
        centered(
            c,
            s,
            r,
            13.,
            if selected { c.p.accent } else { c.p.ink },
            560,
        )?;
        self.view.hits.add(r, a);
        Ok(())
    }
    fn sidebar(&mut self, c: &mut Canvas) -> Result {
        let r = self.regions.sidebar;
        let [left, top, _, _] = r.edges();
        let w = r.size().width();
        let p = c.p;
        let v = &mut self.view;
        let project = v.target().and_then(|t| t.project.as_ref());
        let db = matches!(v.body(), Some(Body::Grid(_)));
        let title = project
            .and_then(|project| project.root.file_name()?.to_str())
            .unwrap_or(if db { "数据表" } else { "文档大纲" })
            .to_owned();
        let chapters = project.is_some();
        let islet = self.skin == Skin::Islet;
        let chrome = optics(self.dark);
        if islet {
            c.lift(r, 17.)?;
            c.fill(
                r,
                17.,
                with_alpha(chrome.plate, if self.dark { 0.73 } else { 0.63 }),
            )?;
            c.outline(
                r,
                17.,
                with_alpha(rgb(0xffffff), if self.dark { 0.18 } else { 0.62 }),
            )?;
        } else {
            c.fill(r, 0., with_alpha(p.panel, 0.76))?;
            c.fill(rect(left + w - 1., top, 1., r.size().height()), 0., p.line)?;
        }
        c.clip(r, |c| {
            c.label(
                &title,
                rect(left + 18., top + 3., w - 70., 40.),
                font(14., p.ink, 640),
            )?;
            let mut counter = font(11., p.dim, 520);
            counter.align = TextAlign::End;
            c.label(
                &format!("{:02}", v.nav.len()),
                rect(left + w - 52., top + 3., 34., 40.),
                counter,
            )?;
            c.fill(
                rect(left + 13., top + 42., w - 26., 1.),
                0.,
                with_alpha(p.dim, 0.18),
            )?;
            let cap = ((r.size().height() - 48.) / 30.).max(1.) as usize;
            v.nav_top = v.nav_top.min(v.nav.len().saturating_sub(cap));
            let current = if chapters || db || v.focus_nav {
                v.nav_cursor
            } else {
                v.nav
                    .partition_point(|e| e.index <= v.active)
                    .saturating_sub(1)
            };
            for (idx, entry) in v.nav.iter().enumerate().skip(v.nav_top).take(cap) {
                let y = top + 49. + (idx - v.nav_top) as f64 * 30.;
                let area = rect(left + 9., y, w - 18., 28.);
                let active = current == idx;
                if active {
                    c.fill(area, 8., chrome.obsidian_core)?;
                    if v.focus_nav {
                        c.comet(area, 8., self.dark)?
                    } else {
                        c.outline(area, 8., chrome.border_hairline)?;
                    }
                }
                let mut x = left + 18. + entry.depth.min(5) as f64 * 12.;
                if (islet || chapters) && !db {
                    c.label(
                        &format!("{:02}", idx + 1),
                        rect(left + 18., y, 28., 28.),
                        font(11., if active { p.accent } else { p.dim }, 480),
                    )?;
                    x += 28.;
                }
                let text = if chapters {
                    let name = entry
                        .label
                        .rsplit_once('.')
                        .map_or(entry.label.as_str(), |(stem, _)| stem);
                    if islet
                        && let Some((num, title)) = name.split_once([' ', '.', '-', '_'])
                        && num.parse::<usize>().ok() == Some(idx + 1)
                    {
                        title.trim_start()
                    } else {
                        name
                    }
                } else {
                    &entry.label
                };
                c.label(
                    text,
                    rect(x, y, left + w - 16. - x, 28.),
                    font(
                        13.,
                        if active { p.accent } else { p.ink },
                        if active { 650 } else { 450 },
                    ),
                )?;
                v.hits.add(area, Action::Nav(idx));
            }
            Ok(())
        })
    }
    fn welcome(&mut self, c: &mut Canvas, w: f64, h: f64) -> Result {
        let y = (h / 2. - 112.).max(TOP + 8.);
        let p = c.p;
        if self.skin == Skin::Islet {
            let panel = rect((w - 490.) / 2., y - 40., 490., 292.);
            c.lift(panel, 18.)?;
            c.fill(panel, 18., with_alpha(p.bg, 0.94))?;
        }
        c.logo(w / 2. - 24., y, 48.)?;
        centered(
            c,
            if self.busy {
                "正在载入…"
            } else if !self.notice.is_empty() {
                "无法预览"
            } else {
                "PeekNib"
            },
            rect(0., y + 58., w, 52.),
            30.,
            p.ink,
            680,
        )?;
        let msg = if self.busy {
            "正在整理文档"
        } else if self.notice.is_empty() {
            "将文件或书稿目录拖到这里"
        } else {
            &self.notice
        };
        centered(c, msg, rect(16., y + 108., w - 32., 36.), 15., p.dim, 430)?;
        self.button(
            c,
            rect(w / 2. - 68., y + 166., 136., 36.),
            "打开文件    ⌘O",
            Action::Open,
            true,
        )
    }
}
fn centered(c: &mut Canvas, text: &str, r: Rect, size: f64, ink: Color, weight: u16) -> Result {
    let mut style = font(size, ink, weight);
    style.align = TextAlign::Center;
    c.label(text, r, style)
}
