use super::*;
use crate::field::Mode;

impl App {
    pub(super) fn toolbar(&mut self, c: &mut Canvas, w: f64) -> Result {
        let p = c.p;
        if let Some(f) = &self.field
            && !f.writing()
        {
            let what = if f.mode == Mode::Jump {
                if self.view.image() {
                    "页码"
                } else {
                    "行号"
                }
            } else if matches!(self.view.body(), Some(Body::Grid(_))) {
                "过滤"
            } else {
                "查找"
            };
            c.fill(rect(0., 0., w, TOP), 0., p.bg)?;
            c.label(what, rect(20., 0., 60., TOP), font(14., p.accent, 650))?;
            c.fill(rect(84., 8., w - 176., 34.), 6., p.panel)?;
            return self.button(
                c,
                rect(w - 83., 10., 70., 30.),
                "取消",
                Action::Cancel,
                false,
            );
        }
        let islet = self.skin == Skin::Islet;
        let split = self.mode == ViewMode::Split;
        let h = if w < 620. {
            TOP
        } else if split {
            60.
        } else {
            76.
        };
        let cy = h * 0.5;
        let mut right = w - 14.;
        if split {
            c.fill(rect(0., h - 1., w, 1.), 0., p.line)?;
        }
        right -= 36.;
        self.button(
            c,
            rect(right, cy - 16., 36., 32.),
            "•••",
            Action::Menu,
            false,
        )?;
        if w > 335. {
            right -= 65.;
            let skin = if islet { "浮屿" } else { "白瓷" };
            let skin_rect = rect(right, cy - 15., 60., 30.);
            c.outline(skin_rect, 9., with_alpha(p.dim, 0.24))?;
            self.button(c, skin_rect, skin, Action::Skin, false)?;
            if self.materials.pulse.skin {
                self.materials.pulse.paint(c, skin_rect, self.dark)?;
            }
            if self.hover(skin_rect) && !self.menu && !self.modifier_held() {
                let tip = rect(right - 63., cy + 20., 132., 26.);
                c.fill(tip, 7., p.ink)?;
                centered(
                    c,
                    if islet {
                        "切换白瓷   ⇧⌘S"
                    } else {
                        "切换浮屿   ⇧⌘S"
                    },
                    tip,
                    12.,
                    p.bg,
                    490,
                )?;
            }
        }
        if self.can_split() && w >= 280. {
            right -= 164.;
            let group = rect(right, cy - 19., 154., 38.);
            let modes = self.materials.controls.modes(self.mode)?;
            c.draw(Primitive::Image(group, modes))?;
            for (idx, action) in [Action::Read, Action::Write, Action::Split]
                .into_iter()
                .enumerate()
            {
                let r = rect(right + 3. + 49.5 * idx as f64, cy - 15., 49., 30.);
                if action == Action::Write && !self.can_write() {
                    c.fill(r, 7., with_alpha(p.panel, 0.60))?;
                } else {
                    if !self.materials.pulse.skin && idx == self.mode.index() {
                        self.materials.pulse.paint(c, r, self.dark)?;
                    } else if self.hover(r) {
                        c.comet(r, 7., self.dark)?
                    }
                    self.view.hits.add(r, action);
                }
            }
        }
        if w > 655. && !self.view.nav.is_empty() && (islet || split || self.writing()) {
            right -= 56.;
            self.button(
                c,
                rect(right, cy - 16., 52., 32.),
                "目录",
                Action::Sidebar,
                self.regions.sidebar.size().width() > 0. && !self.view.nav.is_empty(),
            )?;
        }
        let dock = !islet
            && !split
            && w >= 810.
            && self.view.doc.is_some()
            && !self.view.image()
            && self.mode == ViewMode::Read;
        if dock {
            let x = (w * 0.5 - 112.).min(right - 240.);
            self.read_dock(c, x, cy)?;
            right = x - 12.;
        } else if self.mode == ViewMode::Read && !islet && w >= 520. {
            right -= 54.;
            self.button(
                c,
                rect(right, cy - 16., 50., 32.),
                "打开",
                Action::Open,
                false,
            )?;
            if !self.view.nav.is_empty() && w >= 660. {
                right -= 54.;
                self.button(
                    c,
                    rect(right, cy - 16., 50., 32.),
                    "目录",
                    Action::Sidebar,
                    self.view.sidebar,
                )?;
            }
        }
        if (split || self.size.height() < 460.) && self.can_write() && self.writing() && w >= 492. {
            right -= 56.;
            self.button(
                c,
                rect(right, cy - 16., 50., 32.),
                "保存",
                Action::Save,
                self.dirty(),
            )?;
        }
        if right > 44. {
            c.logo(18., cy - 10., 20.)?;
        }
        let mut left = 47.;
        if right > 204. {
            c.label("PeekNib", rect(left, 0., 77., h), font(16., p.ink, 700))?;
            left += 86.;
        }
        if let Some(target) = self.view.target() {
            if right - left > 257.
                && let Some(parent) = target.path.parent().and_then(|p| p.file_name())
                && target.local()
            {
                let parent = parent.to_string_lossy();
                let width = (c
                    .text
                    .layout(&parent, &font(13., p.dim, 440), None)
                    .map_err(error)?
                    .size()
                    .width()
                    + 8.)
                    .min(105.);
                c.label(&parent, rect(left, 0., width, h), font(13., p.dim, 440))?;
                left += width;
                c.label("›", rect(left, 0., 20., h), font(16., p.dim, 440))?;
                left += 20.;
            }
            if right - left > 35. {
                let count = self.buffer_count();
                let name = if count > 1 {
                    format!("[{count}]  {}  ▾", target.name())
                } else {
                    target.name()
                };
                let r = rect(left, cy - 15., right - left - 6., 30.);
                c.label(&name, r, font(13., p.ink, 550))?;
                self.view.hits.add(r, Action::Buffers);
            }
        }
        Ok(())
    }

    fn read_dock(&mut self, c: &mut Canvas, x: f64, cy: f64) -> Result {
        let dock = self.materials.controls.dock()?;
        let area = rect(x, cy - 26., 224., 53.);
        c.lift(rect(x + 3., cy - 23., 218., 47.), 15.)?;
        c.draw(Primitive::Image(area, dock))?;
        let items = [
            (Action::Open, "打开文件"),
            (Action::Find, "查找 / 过滤"),
            (Action::Sidebar, "显示目录"),
            (Action::External, "外部编辑器"),
            (Action::Menu, "更多命令"),
        ];
        for (i, (act, title)) in items.into_iter().enumerate() {
            let r = rect(x + 11. + 41. * i as f64, cy - 18., 38., 37.);
            let disabled = match act {
                Action::External => !self.view.target().is_some_and(|t| t.local()),
                Action::Sidebar => self.view.nav.is_empty(),
                _ => false,
            };
            if disabled {
                c.fill(r, 9., with_alpha(c.p.bg, 0.67))?;
                continue;
            }
            if self.hover(r) || act == Action::Sidebar && self.view.sidebar {
                c.comet(r, 9., self.dark)?;
            }
            if self.hover(r) && !self.menu && !self.modifier_held() {
                let tip = rect(
                    r.origin().x() - 34.,
                    if cy > 100. { cy - 53. } else { cy + 28. },
                    106.,
                    24.,
                );
                c.fill(tip, 7., c.p.ink)?;
                centered(c, title, tip, 12., c.p.bg, 520)?;
            }
            self.view.hits.add(r, act);
        }
        Ok(())
    }

    fn writing_dock(&mut self, c: &mut Canvas, w: f64, cy: f64) -> Result {
        let mut controls = vec![("专注", Action::Focus)];
        if self.view.target().is_some_and(|t| t.project.is_some()) {
            controls.push(("参考", Action::Reference))
        }
        if self.desk.command.is_some() {
            controls.extend([("续写", Action::Continue), ("分析", Action::Analyze)]);
        }
        controls.push(("保存", Action::Save));
        let width = controls.len() as f64 * 62. + 18.;
        let x = (w - width) * 0.5;
        let r = rect(x, cy - 23., width, 46.);
        c.lift(r, 17.)?;
        c.fill(r, 17., optics(self.dark).glass_fill)?;
        c.outline(r, 17., optics(self.dark).border_strong)?;
        for (index, (name, action)) in controls.into_iter().enumerate() {
            let selected = match action {
                Action::Focus => self.field.as_ref().is_some_and(|f| f.focus),
                Action::Save => self.dirty(),
                Action::Reference => matches!(
                    self.desk.panel,
                    Some(crate::writing::Panel::Reference { .. })
                ),
                _ => false,
            };
            self.button(
                c,
                rect(x + 9. + index as f64 * 62., cy - 16., 60., 32.),
                name,
                action,
                selected,
            )?;
        }
        Ok(())
    }

    pub(super) fn status(&mut self, c: &mut Canvas, w: f64, h: f64) -> Result {
        let p = c.p;
        let islet = self.skin == Skin::Islet;
        let split = self.mode == ViewMode::Split;
        let floating = islet && !split && h >= 460.;
        let cy = h - if floating {
            44.
        } else if split || w < 620. {
            17.
        } else {
            26.
        };
        if split {
            c.fill(rect(0., h - 36., w, 36.), 0., p.panel)?;
            c.fill(rect(0., h - 36., w, 1.), 0., p.line)?;
        }
        let note = if self.busy {
            "正在载入…"
        } else {
            &self.notice
        };
        let label = if let Some(f) = self
            .field
            .as_ref()
            .filter(|f| f.writing() && self.can_write())
        {
            let (current, delta) = f.counts();
            self.desk.stats.summary(current, delta)
        } else if let Some(d) = &self.view.doc {
            match &d.body {
                Body::Grid(data) => format!(
                    "{}    ·    {} 行   {}",
                    d.label,
                    data.len(),
                    self.req.filter
                ),
                Body::Rich(_, _, _) if !self.view.query.is_empty() => {
                    format!("{} 行匹配   ·   n / ⇧n", self.view.matches.len())
                }
                Body::Rich(_, _, _) => format!(
                    "{}    ·    第 {} 行    ·    {:.0}%",
                    d.label,
                    self.view.line(),
                    self.view.zoom * 100.
                ),
                Body::Image(page) => format!(
                    "{}    ·    {} / {}    ·    {:.0}%",
                    d.label,
                    page.index + 1,
                    page.pages,
                    self.view.zoom * 100.
                ),
            }
        } else {
            String::new()
        };
        let label = if self.keys.vim && self.view.doc.is_some() && !self.view.image() {
            let (line, col) = if self.source_focused() {
                self.field.as_ref().map_or((1, 1), |f| f.position())
            } else {
                self.view.read_position()
            };
            let detail = if self.writing()
                || !self.view.query.is_empty()
                || matches!(self.view.body(), Some(Body::Grid(_)))
            {
                label
            } else {
                format!("{:.0}%", self.view.zoom * 100.)
            };
            format!("{}   {line}:{col}    ·    {detail}", self.vim_label())
        } else {
            label
        };
        let available = w - if self.writing() {
            self.desk.width(w)
        } else {
            0.
        };
        let shade = if floating { rgb(0xffffff) } else { p.dim };
        let has_dock = floating && self.mode == ViewMode::Read
            || self.mode == ViewMode::Write
            || self.view.image();
        let left_width = if has_dock {
            (available * 0.5
                - if self.mode == ViewMode::Write || self.view.image() {
                    182.
                } else {
                    135.
                })
            .clamp(0., 340.)
        } else {
            (available - 165.).clamp(0., 430.)
        };
        if !note.is_empty() {
            let width = (available - 36.).clamp(1., 620.);
            let r = if has_dock && left_width < 255. {
                rect((available - width) / 2., cy - 65., width, 31.)
            } else {
                rect(14., cy - 15., left_width.max(80.), 30.)
            };
            if islet || r.origin().y() < cy - 20. {
                c.fill(r, 10., with_alpha(p.bg, 0.96))?;
            }
            c.label(note, r, font(12., p.ink, 530))?;
        } else if !label.is_empty() && left_width > 82. {
            let style = font(12., shade, 500);
            if floating {
                let measured = c
                    .text
                    .layout(&label, &style, None)
                    .map_err(error)?
                    .size()
                    .width();
                c.fill(
                    rect(9., cy - 14., left_width.min(measured) + 19., 28.),
                    12.,
                    with_alpha(rgb(0x101e30), 0.51),
                )?;
            }
            c.label(&label, rect(18., cy - 15., left_width, 30.), style)?;
        }
        if self.buffer_count() > 1 && !has_dock && available > 770. {
            let mid = available * 0.5;
            self.button(
                c,
                rect(mid - 85., cy - 14., 32., 28.),
                "‹",
                Action::BufferPrev,
                false,
            )?;
            self.button(
                c,
                rect(mid - 50., cy - 14., 100., 28.),
                &format!("缓冲区  {}", self.buffer_count()),
                Action::Buffers,
                false,
            )?;
            self.button(
                c,
                rect(mid + 53., cy - 14., 32., 28.),
                "›",
                Action::BufferNext,
                false,
            )?;
        }
        if self.view.image() && available > 590. {
            for (i, (name, a)) in [
                ("−", Action::Zoom(-1)),
                ("适应", Action::Zoom(0)),
                ("+", Action::Zoom(1)),
                ("网格", Action::Grid),
                ("‹", Action::Page(-1)),
                ("页码", Action::Jump),
                ("›", Action::Page(1)),
            ]
            .into_iter()
            .enumerate()
            {
                let area = rect(available / 2. - 140. + i as f64 * 40., cy - 14., 40., 28.);
                if floating {
                    c.fill(area, 6., p.bg)?
                }
                self.button(c, area, name, a, a == Action::Grid && self.view.grid)?;
            }
        } else if floating
            && self.mode == ViewMode::Read
            && self.view.doc.is_some()
            && available >= 400.
        {
            self.read_dock(c, (available - 224.) * 0.5, cy)?;
        } else if self.mode == ViewMode::Write && available >= 480. && h > 460. {
            self.writing_dock(c, available, cy)?
        }
        if available > (if has_dock { 580. } else { 475. }) && self.view.doc.is_some() {
            let area = rect(available - 113., cy - 15., 96., 30.);
            if self.dirty() {
                c.fill(area, 14., p.tint)?;
                centered(c, "未保存  ⌘S", area, 12., p.accent, 610)?;
                self.view.hits.add(area, Action::Save)
            } else if self.can_write() {
                let saved = self.materials.controls.saved()?;
                c.draw(Primitive::Image(
                    rect(available - 90., cy - 15., 71., 30.),
                    saved,
                ))?;
            } else {
                let tag = if split {
                    "只读 · 对照"
                } else {
                    "命令  ⌘K"
                };
                if floating {
                    c.fill(area, 12., with_alpha(p.bg, 0.84))?;
                }
                self.button(c, area, tag, Action::Menu, false)?
            }
        }
        Ok(())
    }
}
