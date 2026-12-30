//! Keyboard-first pickers share the platform's normal Unicode input and IME bridge.
mod search;
use crate::{
    appearance::{Materials, Skin},
    canvas::*,
    field::{Field, Mode},
};
use oxiview::{
    Point, Rect, Size,
    desktop::{
        KeyCode as Key, PlatformCommand, PointerButton, TextEditingCommand, TextInputEdit,
        WindowEvent as Event, WindowWaker,
    },
    luminous::with_alpha,
    text::{TextAlign, TextOverflow, TextSystem},
    window::PaintedScene,
};
use search::{Index, Results, Search};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Files,
    Grep,
    Buffers,
}

pub struct Buffer {
    pub id: u64,
    pub name: String,
    pub text: Arc<str>,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    File(PathBuf),
    Position { id: u64, line: usize, column: usize },
    Cancel,
}

const ROW: f64 = 48.;
struct Geometry {
    panel: Rect,
    field: Rect,
    list: Rect,
    capacity: usize,
}

impl Geometry {
    fn new(size: Size) -> Self {
        let w = (size.width() - 32.).clamp(88., 790.);
        let capacity = (((size.height() - 210.) / ROW).floor() as usize).clamp(1, 12);
        let h = capacity as f64 * ROW + 154.;
        let x = ((size.width() - w) / 2.).round();
        let y = ((size.height() - h) * 0.42).round().max(4.);
        Self {
            panel: rect(x, y, w, h),
            field: rect(x + 30., y + 58., w - 60., 27.),
            list: rect(x + 12., y + 104., w - 24., capacity as f64 * ROW),
            capacity,
        }
    }
    fn row(&self, pos: Point) -> Option<usize> {
        contains(self.list, pos).then(|| ((pos.y() - self.list.origin().y()) / ROW) as usize)
    }
}
fn contains(r: Rect, p: Point) -> bool {
    let [l, t, r, b] = r.edges();
    p.x() >= l && p.x() < r && p.y() >= t && p.y() < b
}

pub struct Finder {
    pub kind: Kind,
    field: Field,
    scope: String,
    search: Search,
    query: String,
    results: Results,
    busy: bool,
    accept_when_ready: bool,
    selected: usize,
    top: usize,
    palette: Palette,
    text: TextSystem,
    material: Materials,
}

impl Finder {
    pub fn new(
        kind: Kind,
        root: PathBuf,
        buffers: Vec<Buffer>,
        waker: Option<WindowWaker>,
        size: Size,
        p: Palette,
    ) -> Result<Self> {
        let mut field = Field::new(Mode::Find, "", p, 0)?;
        field.set_input_area(Geometry::new(size).field);
        field.layout(size)?;
        let scope = if kind == Kind::Files {
            root.display().to_string()
        } else {
            format!("{} 个缓冲区", buffers.len())
        };
        let search = Search::new(Index::new(kind, root, buffers), waker);
        let mut picker = Self {
            kind,
            field,
            scope,
            search,
            query: String::new(),
            results: Results::default(),
            busy: false,
            accept_when_ready: false,
            selected: 0,
            top: 0,
            palette: p,
            text: TextSystem::default(),
            material: Materials::default(),
        };
        picker.update();
        Ok(picker)
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    fn update(&mut self) {
        self.query = self.field.value();
        self.selected = 0;
        self.top = 0;
        self.accept_when_ready = false;
        let results = self.search.request(&self.query);
        self.busy = results.is_none();
        self.results = results.unwrap_or_default();
    }

    fn select(&mut self, index: usize, capacity: usize) {
        if self.busy {
            self.selected = index.min(search::MAX_HITS - 1);
            return;
        }
        self.selected = index.min(self.results.hits.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(capacity));
    }

    fn accept(&mut self) -> Option<Choice> {
        self.accept_when_ready = self.busy;
        self.results
            .hits
            .get(self.selected)
            .map(|h| h.choice.clone())
    }

    pub fn event(&mut self, e: &Event, size: Size) -> Result<Option<Choice>> {
        let area = Geometry::new(size);
        if let Some(results) = self.search.poll() {
            self.results = results;
            self.busy = false;
            self.select(self.selected, area.capacity);
            if self.accept_when_ready
                && !matches!(
                    e,
                    Event::Key {
                        code: Key::Escape,
                        ..
                    }
                )
            {
                return Ok(self.accept());
            }
        }
        if matches!(e, Event::Resized { .. }) {
            self.field.set_input_area(area.field);
            self.field.layout(size)?;
            self.select(self.selected, area.capacity);
        }
        let marked = self.field.marked();
        let mut delta = 0;
        match e {
            Event::Key {
                code,
                modifiers: m,
                pressed: true,
                ..
            } if !marked => {
                match code {
                    Key::Escape => return Ok(Some(Choice::Cancel)),
                    Key::Enter => return Ok(self.accept()),
                    Key::ArrowDown => delta = 1,
                    Key::ArrowUp => delta = -1,
                    Key::Tab => delta = if m.shift { -1 } else { 1 },
                    Key::KeyN | Key::KeyJ if m.control => delta = 1,
                    Key::KeyP | Key::KeyK if m.control => delta = -1,
                    Key::PageDown => delta = area.capacity as isize,
                    Key::PageUp => delta = -(area.capacity as isize),
                    _ => {}
                }
                if delta != 0 {
                    self.select(self.selected.saturating_add_signed(delta), area.capacity);
                    return Ok(None);
                }
            }
            Event::TextInput(input) if !marked => {
                // AppKit may translate arrows into editing commands. Still pass
                // through the editor so it can acknowledge the input sequence.
                if let TextInputEdit::Command(command) = input.edit {
                    delta = match command {
                        TextEditingCommand::MoveDown { .. } => 1,
                        TextEditingCommand::MoveUp { .. } => -1,
                        _ => 0,
                    };
                }
            }
            Event::PointerButton {
                position,
                pressed: true,
                button: PointerButton::Primary,
                ..
            } => {
                if !contains(area.panel, *position) {
                    return Ok(Some(Choice::Cancel));
                }
                if let Some(i) = area.row(*position)
                    && self.top + i < self.results.hits.len()
                    && !marked
                {
                    self.select(self.top + i, area.capacity);
                    return Ok(self.accept());
                }
                if !contains(area.field, *position) {
                    return Ok(None);
                }
            }
            Event::Wheel { delta_y, .. } | Event::Scroll { delta_y, .. } => {
                if *delta_y != 0. {
                    self.select(
                        self.selected.saturating_add_signed(
                            (delta_y / ROW).abs().ceil().copysign(*delta_y) as isize,
                        ),
                        area.capacity,
                    );
                }
                return Ok(None);
            }
            Event::Frame { .. } | Event::Wake => return Ok(None),
            _ => {}
        }
        let revision = self.field.revision();
        let enter = self.field.event(e, size)?;
        if revision != self.field.revision() {
            self.update()
        }
        if delta != 0 {
            self.select(self.selected.saturating_add_signed(delta), area.capacity)
        }
        Ok(if enter && !marked {
            self.accept()
        } else {
            None
        })
    }

    pub fn flush(&mut self, commands: &mut Vec<PlatformCommand>, size: Size) -> Result {
        self.field.flush(commands, size)
    }

    pub fn paint(&mut self, size: Size, scale: f64) -> Result<PaintedScene> {
        let g = Geometry::new(size);
        self.select(self.selected, g.capacity);
        self.field.set_input_area(g.field);
        let overlay = self.field.paint(size, scale)?;
        let p = self.palette;
        let dark = p.bg.to_srgb()[0] < 0.5;
        let mut c = Canvas::new(&mut self.text, scale, p, Some(overlay))?;
        let bounds = rect(0., 0., size.width(), size.height());
        self.material
            .backdrop(&mut c, bounds, Skin::Porcelain, dark)?;
        c.fill(
            bounds,
            0.,
            with_alpha(p.ink, if dark { 0.025 } else { 0.045 }),
        )?;
        let [x, y, r, b] = g.panel.edges();
        let w = r - x;
        c.lift(g.panel, 18.)?;
        c.fill(g.panel, 18., p.bg)?;
        c.outline(g.panel, 18., p.line)?;
        let (title, hint) = match self.kind {
            Kind::Files => ("查找文件", "输入文件名或相对路径，以 . 开头可查找隐藏文件"),
            Kind::Grep => ("搜索缓冲区", "输入要查找的文字，包含未保存的草稿"),
            Kind::Buffers => ("切换缓冲区", "按文件名筛选"),
        };
        c.label(
            title,
            rect(x + 22., y + 5., 140., 39.),
            font(16., p.ink, 660),
        )?;
        let mut meta = font(12., p.dim, 450);
        meta.align = TextAlign::End;
        c.label(
            &self.scope,
            rect(x + 165., y + 5., w - 188., 39.),
            meta.clone(),
        )?;
        let input = rect(x + 15., y + 49., w - 30., 44.);
        c.fill(input, 10., p.panel)?;
        c.comet(input, 10., dark)?;
        if self.query.is_empty() && !self.field.marked() {
            c.label(
                hint,
                rect(x + 38., y + 49., w - 76., 44.),
                font(14., p.dim, 400),
            )?;
        }
        let hits = &self.results.hits;
        if hits.is_empty() {
            let label = if self.busy {
                "正在查找…"
            } else if self.kind == Kind::Grep && self.query.is_empty() {
                "搜索已打开的文本，不读取其他文件"
            } else if self.results.unreadable {
                "无法读取当前目录"
            } else {
                "没有匹配结果"
            };
            let mut style = font(14., p.dim, 470);
            style.align = TextAlign::Center;
            c.label(label, g.list, style)?;
        }
        for (i, hit) in hits.iter().enumerate().skip(self.top).take(g.capacity) {
            let top = g.list.origin().y() + (i - self.top) as f64 * ROW;
            let active = i == self.selected;
            if active {
                c.fill(rect(x + 12., top, w - 24., ROW - 2.), 9., p.tint)?;
                c.fill(rect(x + 12., top + 11., 3., 24.), 1.5, p.accent)?;
                let badge = rect(r - 75., top + 11., 49., 24.);
                if w > 245. {
                    c.outline(badge, 6., with_alpha(p.accent, 0.30))?;
                    let mut key = font(12., p.accent, 580);
                    key.align = TextAlign::Center;
                    c.label("Enter", badge, key)?;
                }
            }
            let left = x + 28.;
            if hit.dirty {
                c.fill(rect(x + 19., top + 20., 5., 5.), 2.5, p.warm)?;
            }
            let mut style = font(
                14.,
                if active { p.accent } else { p.ink },
                if active { 620 } else { 490 },
            );
            style.overflow = TextOverflow::Ellipsis;
            style.max_lines = Some(1);
            let text = c
                .text
                .layout(&hit.title, &style, Some((w - 115.).max(1.)))
                .map_err(error)?;
            c.put_marked(&text, left, top + 5., &self.query)?;
            c.label(
                &hit.detail,
                rect(left, top + 23., w - 115., 20.),
                font(12., p.dim, 420),
            )?;
        }
        c.fill(rect(x + 18., b - 48., w - 36., 1.), 0., p.line)?;
        let status = if self.busy {
            "正在查找…".into()
        } else {
            format!(
                "{} / {}{}{}",
                (self.selected + 1).min(hits.len()),
                hits.len(),
                if self.results.limited {
                    " · 已达上限"
                } else {
                    ""
                },
                if self.results.unreadable {
                    " · 跳过不可读文件"
                } else {
                    ""
                }
            )
        };
        c.label(
            &status,
            rect(x + 22., b - 47., (w * 0.4).max(10.), 45.),
            font(12., p.dim, 500),
        )?;
        c.label(
            "↑ ↓  选择     Ctrl N / P     Enter  打开     Esc  返回",
            rect(x + w * 0.43, b - 47., w * 0.57 - 22., 45.),
            meta,
        )?;
        Ok(c.paint)
    }
}

#[cfg(test)]
mod tests;
