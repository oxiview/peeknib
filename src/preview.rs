mod cursor;
pub use cursor::ReadMode;
use cursor::Reader;
mod markdown_table;
mod motion;
mod paper;
use crate::{
    appearance::{Skin, ViewMode},
    canvas::*,
    source::{Body, Loaded, Page, Target},
};
use markdown_table::{Cells, Columns};
pub(crate) use motion::ScrollMotion;
use oxiview::{
    Point, Rect,
    text::{TextAlign, TextLayout},
    window::Primitive,
};
use paper::Column;
use peeknib_format::{Format, Kind, Row, Span};
use std::collections::{HashMap, HashSet, hash_map::Entry as MapEntry};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    VimToggle,
    FilePicker,
    Grep,
    Buffers,
    Undo,
    Redo,
    Back,
    Forward,
    BufferNext,
    BufferPrev,
    Sidebar,
    Open,
    Find,
    Theme,
    Read,
    Write,
    Split,
    Skin,
    Focus,
    Reference,
    Continue,
    Analyze,
    Accept,
    Retry,
    Reject,
    RefStep(i32),
    Save,
    Cancel,
    Nav(usize),
    Row(usize),
    Fold(usize),
    Zoom(i32),
    Page(i32),
    Grid,
    Jump,
    External,
    Help,
    Menu,
}
#[derive(Default)]
pub struct Hits(pub Vec<(Rect, Action)>);
impl Hits {
    pub fn add(&mut self, r: Rect, a: Action) {
        self.0.push((r, a))
    }
    fn clipped(&mut self, area: Rect, viewport: Rect, action: Action) {
        let [l, t, r, b] = area.edges();
        let [vl, vt, vr, vb] = viewport.edges();
        if l < vr && r > vl && t < vb && b > vt {
            self.add(
                Rect::new(l.max(vl), t.max(vt), r.min(vr), b.min(vb)),
                action,
            )
        }
    }
    pub fn hit(&self, x: f64, y: f64) -> Option<Action> {
        self.0
            .iter()
            .rev()
            .find(|(r, _)| {
                let [l, t, r, b] = r.edges();
                x >= l && x < r && y >= t && y < b
            })
            .map(|(_, a)| *a)
    }
}
pub struct Entry {
    pub label: String,
    pub depth: usize,
    pub index: usize,
}
enum RowLayout {
    Paragraph(TextLayout),
    Table(Cells),
}
impl RowLayout {
    fn glyph_count(&self) -> usize {
        match self {
            Self::Paragraph(p) => p.glyph_count(),
            Self::Table(cells) => cells.glyph_count(),
        }
    }
}

#[derive(Default)]
pub struct Preview {
    pub skin: Skin,
    pub mode: ViewMode,
    pub doc: Option<Loaded>,
    pub nav: Vec<Entry>,
    pub sidebar: bool,
    pub focus_nav: bool,
    pub nav_cursor: usize,
    pub nav_top: usize,
    pub active: usize,
    reader: Reader,
    pub caret_visible: bool,
    pub folded: HashSet<usize>,
    pub query: String,
    pub matches: Vec<usize>,
    pub zoom: f64,
    pub grid: bool,
    pub x: f64,
    pub y: f64,
    pub max_y: f64,
    pub max_x: f64,
    pub first: usize,
    pub view_height: f64,
    offsets: Vec<f64>,
    heights: Vec<f64>,
    layouts: HashMap<usize, RowLayout>,
    tables: HashMap<usize, Columns>,
    width: f64,
    widths: Vec<f64>,
    pub hits: Hits,
    pending_end: bool,
    anchor: Option<(usize, f64)>,
    follow_first: bool,
}

const ROW: f64 = 28.;
pub const TOP: f64 = 50.;
pub const BOTTOM: f64 = 32.;
pub const SIDE: f64 = 222.;
const FOOT: f64 = 30.;

impl Preview {
    pub fn new() -> Self {
        Self {
            zoom: 1.,
            ..Self::default()
        }
    }
    pub fn end(&mut self) {
        self.anchor = None;
        self.scroll(0., self.max_y);
        self.pending_end = matches!(self.body(), Some(Body::Rich(..)));
        if let Some(Body::Grid(data)) = self.body() {
            self.active = data.len().saturating_sub(1);
            self.reader.activate(self.active);
        }
    }
    pub fn body(&self) -> Option<&Body> {
        self.doc.as_ref().map(|d| &d.body)
    }
    pub fn target(&self) -> Option<&Target> {
        self.doc.as_ref().map(|d| &d.target)
    }
    pub fn can_write(&self) -> bool {
        self.target().is_some_and(Target::local)
            && matches!(self.body(),Some(Body::Rich(_,s,Format::Markdown|Format::Text)) if s.len()<=512*1024)
    }
    pub fn image(&self) -> bool {
        matches!(self.body(), Some(Body::Image(_)))
    }
    pub fn line(&self) -> usize {
        if let Some(Body::Rich(d, ..)) = self.body() {
            d.rows.get(self.active).map_or(1, |r| r.line)
        } else {
            self.active.saturating_add(1)
        }
    }
    pub fn install(&mut self, mut doc: Loaded, reset: bool, table: usize) {
        let anchor = if !reset && let Some(Body::Rich(d, ..)) = self.body() {
            d.rows
                .get(self.first)
                .map(|r| (r.line, r.text(), self.relative_y(self.first)))
        } else {
            None
        };
        if reset {
            *self = Self {
                skin: self.skin,
                mode: self.mode,
                ..Self::new()
            };
        }
        self.reader = Reader::default();
        self.pending_end = false;
        self.follow_first = false;
        self.anchor = None;
        self.max_x = 0.;
        self.nav.clear();
        self.widths.clear();
        self.layouts.clear();
        self.tables.clear();
        self.heights.clear();
        self.offsets.clear();
        if let Some(project) = &doc.target.project {
            for (index, path) in project.chapters.iter().enumerate() {
                let label = path
                    .strip_prefix(&project.root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned();
                self.nav.push(Entry {
                    label,
                    depth: 0,
                    index,
                });
                if path == &doc.target.path {
                    self.nav_cursor = index
                }
            }
        }
        match &mut doc.body {
            Body::Rich(d, _, format) => {
                if doc.target.project.is_none() {
                    for (index, row) in d.rows.iter().enumerate() {
                        let depth = match row.kind {
                            Kind::Heading(n) => n.saturating_sub(1) as usize,
                            Kind::Hunk => 0,
                            Kind::Tree if row.fold_end.is_some() && row.depth < 4 => row.depth,
                            Kind::Code if row.fold_end.is_some() && *format == Format::Code => 0,
                            _ => continue,
                        };
                        self.nav.push(Entry {
                            label: row.text().trim().chars().take(128).collect(),
                            depth,
                            index,
                        });
                    }
                }
                self.folded
                    .retain(|&i| d.rows.get(i).is_some_and(|r| r.fold_end.is_some()));
                self.active = self.active.min(d.rows.len().saturating_sub(1));
            }
            Body::Grid(data) => {
                self.nav = data
                    .tables()
                    .iter()
                    .enumerate()
                    .map(|(index, s)| Entry {
                        label: s.clone(),
                        depth: 0,
                        index,
                    })
                    .collect();
                self.nav_cursor = table;
                self.widths = data.headers().iter().map(|s| cell_width(s)).collect();
                if !self.widths.is_empty()
                    && let Ok(rows) = data.rows(0, 40)
                {
                    for row in rows {
                        for (w, s) in self.widths.iter_mut().zip(row) {
                            *w = w.max(cell_width(&s))
                        }
                    }
                }
            }
            _ => {}
        }
        self.nav_cursor = self.nav_cursor.min(self.nav.len().saturating_sub(1));
        if reset {
            self.sidebar = !self.nav.is_empty()
                && (doc.target.project.is_some()
                    || matches!(doc.body, Body::Grid(_))
                    || self.skin == Skin::Islet
                        && matches!(doc.body, Body::Rich(_, _, Format::Markdown)))
        }
        self.doc = Some(doc);
        self.metrics();
        if let Some((line, text, dy)) = anchor
            && let Some(Body::Rich(d, ..)) = self.body()
        {
            // In a live split, the row is usually unchanged and still sits at
            // its previous index. Do not flatten every span on each keystroke.
            let next = if d
                .rows
                .get(self.first)
                .is_some_and(|r| r.line == line && r.text() == text)
            {
                self.first
            } else {
                d.rows
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, r)| (r.text() != text, r.line.abs_diff(line)))
                    .map_or(0, |(i, _)| i)
            };
            self.anchor = Some((next, dy));
            self.y = self.offset(next);
            self.active = next;
        }
        self.find(self.query.clone(), false);
        self.reveal_active();
    }
    fn metrics(&mut self) {
        self.offsets.clear();
        let Some(Loaded {
            body: Body::Rich(d, _, format),
            ..
        }) = &self.doc
        else {
            return;
        };
        let md = *format == Format::Markdown;
        self.heights.resize(d.rows.len(), 0.);
        let mut at = if md { 24. } else { 10. };
        let mut hidden = 0;
        for (i, r) in d.rows.iter().enumerate() {
            self.offsets.push(at);
            if i < hidden {
                continue;
            }
            if self.folded.contains(&i) {
                hidden = r.fold_end.unwrap_or(i + 1)
            }
            let measured = self.heights[i];
            at += if measured > 0. {
                measured
            } else {
                self.zoom
                    * match r.kind {
                        Kind::Heading(1) => 68.,
                        Kind::Heading(_) => 54.,
                        Kind::Quote => 44.,
                        Kind::Body if md => 36.,
                        Kind::Body => 26.,
                        _ => 23.,
                    }
            };
        }
        self.offsets.push(at);
        self.max_y = (at + FOOT.min(self.view_height / 2.) - self.view_height).max(0.);
    }
    fn relative_y(&self, row: usize) -> f64 {
        let height = (self.offset(row + 1) - self.offset(row)).max(1.);
        (self.y - self.offset(row)) / height
    }
    pub fn invalidate(&mut self) {
        if self.y > 0. && self.anchor.is_none() && !self.offsets.is_empty() && !self.pending_end {
            let row = self.row_at(self.y);
            self.anchor = Some((row, self.relative_y(row)));
        }
        self.layouts.clear();
        self.tables.clear();
        self.heights.clear();
        self.metrics();
        if !self.image() {
            self.x = 0.;
            self.max_x = 0.;
        }
    }
    fn row_at(&self, y: f64) -> usize {
        let Some(&end) = self.offsets.last() else {
            return (y / ROW) as usize;
        };
        // The terminal offset and hidden rows may all coincide at EOF.
        self.offsets
            .partition_point(|&p| p <= y && p < end)
            .saturating_sub(1)
    }
    fn reveal_active(&mut self) {
        if self.nav.is_empty() {
            self.nav_top = 0;
            self.focus_nav = false;
            return;
        }
        if self.focus_nav {
            return;
        }
        if !self.offsets.is_empty() && self.target().is_some_and(|t| t.project.is_none()) {
            self.nav_cursor = self
                .nav
                .partition_point(|e| e.index <= self.active)
                .saturating_sub(1);
        }
        let visible = ((self.view_height - 48.) / 30.).max(1.) as usize;
        self.nav_top = self
            .nav_top
            .min(self.nav_cursor)
            .max((self.nav_cursor + 1).saturating_sub(visible))
            .min(self.nav.len().saturating_sub(visible));
    }
    fn offset(&self, i: usize) -> f64 {
        self.offsets.get(i).copied().unwrap_or(0.)
    }
    /// One-based source position of the topmost visible row, including wrapped text.
    pub fn first_line(&self) -> usize {
        match self.body() {
            Some(Body::Rich(doc, ..)) => doc.rows.get(self.first).map_or(1, |row| row.line),
            _ => self.first + 1,
        }
    }
    fn source_row(&self, line: usize) -> usize {
        let Some(Body::Rich(doc, _, format)) = self.body() else {
            return line.saturating_sub(1);
        };
        // Text formats emit rows in source order. Tree traversal can reorder
        // nodes (for example, an implicit TOML table), so keep its linear lookup.
        let last = doc.rows.len().saturating_sub(1);
        match format {
            Format::Text | Format::Code | Format::Markdown | Format::Diff => {
                doc.rows.partition_point(|row| row.line < line).min(last)
            }
            _ => doc.rows.iter().position(|r| r.line >= line).unwrap_or(last),
        }
    }
    pub fn jump_line(&mut self, line: usize) {
        self.jump(self.source_row(line));
    }
    pub fn reveal_line(&mut self, line: usize) {
        let i = self.source_row(line);
        let start = self.offset(i);
        let end = self.offset(i + 1);
        if start < end && end > self.y && start < self.y + self.view_height {
            self.active = i;
            self.reveal_active();
        } else {
            self.jump(i);
        }
    }
    pub fn jump(&mut self, i: usize) {
        self.pending_end = false;
        self.follow_first = false;
        self.active = i;
        self.reader.activate(i);
        if let Some(Loaded {
            body: Body::Rich(d, ..),
            ..
        }) = &self.doc
        {
            let folds = self.folded.len();
            self.folded.retain(|&n| {
                !(n < i
                    && d.rows
                        .get(n)
                        .and_then(|r| r.fold_end)
                        .is_some_and(|end| end > i))
            });
            self.first = i.min(d.rows.len().saturating_sub(1));
            if self.folded.len() != folds {
                self.metrics();
            }
            self.y = if i == 0 { 0. } else { self.offset(i) };
            self.anchor = (i != 0).then_some((i, 0.));
        } else {
            self.y = i as f64 * ROW
        }
        self.reveal_active();
    }
    pub fn fold(&mut self, i: usize) {
        if !self.folded.remove(&i) {
            self.folded.insert(i);
        }
        self.active = i;
        self.anchor = None;
        self.follow_first = false;
        self.metrics();
        self.reveal_active();
    }
    pub fn find(&mut self, query: String, jump: bool) {
        self.query = query;
        self.matches.clear();
        if !self.query.is_empty()
            && let Some(Loaded {
                body: Body::Rich(d, ..),
                ..
            }) = &self.doc
        {
            let key = self.query.to_ascii_lowercase();
            self.matches.extend(
                d.rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.text().to_ascii_lowercase().contains(&key))
                    .map(|(i, _)| i),
            );
            if jump && let Some(i) = self.matches.first() {
                self.jump(*i)
            }
        }
    }
    pub fn next(&mut self, back: bool) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let idx = if back {
            (self.matches.partition_point(|&i| i < self.active) + n - 1) % n
        } else {
            self.matches.partition_point(|&i| i <= self.active) % n
        };
        self.jump(self.matches[idx])
    }
    pub fn scroll(&mut self, dx: f64, dy: f64) {
        self.x = (self.x + dx).clamp(if self.image() { -self.max_x } else { 0. }, self.max_x);
        self.y = (self.y + dy).clamp(if self.image() { -self.max_y } else { 0. }, self.max_y);
        if !self.image() && dy != 0. {
            self.pending_end = false;
            self.anchor = None;
            self.follow_first = true;
            self.active = self.row_at(self.y);
            self.reader.activate(self.active);
            self.reveal_active();
        }
    }

    // Shape only a viewport of rows. The bottom must be measured backwards:
    // a single unvisited paragraph may wrap to more than a screen by itself.
    fn prepare(&mut self, c: &mut Canvas) -> Result {
        let Some(Loaded {
            body: Body::Rich(d, _, format),
            ..
        }) = &self.doc
        else {
            return Ok(());
        };
        let col = Column::new(*format, self.width, self.skin, self.mode);
        let foot = FOOT.min(self.view_height / 2.);
        self.max_y = (self.offset(d.rows.len()) + foot - self.view_height).max(0.);
        self.y = self.y.clamp(0., self.max_y);
        let anchor = self
            .anchor
            .take()
            .filter(|&(i, _)| self.offset(i) < self.offset(i + 1));
        let first = anchor.map_or_else(|| self.row_at(self.y), |(i, _)| i);
        // Reverse scrolling after a jump may expose a previously unmeasured
        // paragraph. Work up from the last frame's first visible row while it
        // still overlaps this viewport. Its position must not shift when the
        // paragraph turns out to be several screenfuls instead of one line.
        let pin_previous = anchor.is_none()
            && !self.pending_end
            && self.y > 0.
            && first < self.first
            && self.first < d.rows.len()
            && self.heights[self.first] > 0.
            && self.offset(self.first) < self.y + self.view_height
            && self.offset(self.first) < self.offset(self.first + 1);
        let first = if pin_previous { self.first } else { first };
        let origin = self.offset(first);
        let mut y = origin - self.y;
        let glyph_count: usize = self.layouts.values().map(RowLayout::glyph_count).sum();
        if glyph_count > 128_000 {
            self.layouts.retain(|&i, _| i.abs_diff(first) <= 1);
        } else if self.layouts.len() > 220 {
            self.layouts.retain(|&i, _| i.abs_diff(first) < 90);
        }
        let mut changes = Vec::new();
        let mut measure = |i: usize| -> Result<f64> {
            let row = &d.rows[i];
            let available = col.available(row);
            let layout = match self.layouts.entry(i) {
                MapEntry::Occupied(e) => e.into_mut(),
                MapEntry::Vacant(e) => {
                    let layout = if let Some(table) = &row.table {
                        let cols = match self.tables.entry(table.start) {
                            MapEntry::Occupied(e) => e.into_mut(),
                            MapEntry::Vacant(e) => {
                                e.insert(Columns::measure(c, &d.rows, table, available, self.zoom)?)
                            }
                        };
                        self.max_x = self.max_x.max(cols.width - available);
                        RowLayout::Table(cols.layout(c, table, i == table.start)?)
                    } else {
                        let text = col.layout(c, row, self.zoom)?;
                        self.max_x = self.max_x.max(text.size().width() - available);
                        RowLayout::Paragraph(text)
                    };
                    e.insert(layout)
                }
            };
            let h = match layout {
                RowLayout::Table(cells) => cells.advance(),
                RowLayout::Paragraph(layout) => {
                    let (before, after) = col.spacing(&d.rows, i, self.zoom);
                    layout.size().height().max(20. * self.zoom) + before + after
                }
            };
            if self.heights[i] != h {
                self.heights[i] = h;
                let prior = self.offsets[i + 1] - self.offsets[i];
                if prior > 0. && prior != h {
                    changes.push((i + 1, h - prior));
                }
            }
            Ok(h)
        };
        let previous_row = |i: usize| {
            self.offsets
                .partition_point(|&pos| pos < self.offsets[i])
                .saturating_sub(1)
        };
        if !self.pending_end {
            if pin_previous {
                let mut i = first;
                let mut gap = y;
                while i > 0 && gap > 0. {
                    i = previous_row(i);
                    gap -= measure(i)?;
                }
                // Near the beginning a short measured row can leave more
                // room below the pinned row than the initial estimate.
                y -= gap.max(0.);
            }
            if let Some((i, ratio)) = anchor {
                let height = measure(i)?;
                self.y = (origin + height * ratio.min(0.99999)).max(0.);
                y = origin - self.y;
            }
            let mut i = first;
            while i < d.rows.len() && y < self.view_height {
                y += measure(i)?;
                i = if self.folded.contains(&i) {
                    d.rows[i].fold_end.unwrap_or(i + 1)
                } else {
                    i + 1
                };
            }
        }
        let at_end = self.pending_end;
        if at_end || (self.y > 0. && y + foot < self.view_height) {
            let mut tail = foot;
            let mut i = d.rows.len();
            while i > 0 && tail < self.view_height {
                i = previous_row(i);
                tail += measure(i)?;
            }
        }
        if !changes.is_empty() {
            // These rows are already visible, so reapply only their height
            // deltas. Avoid revisiting the document and testing every fold.
            changes.sort_unstable_by_key(|&(i, _)| i);
            changes.push((self.offsets.len(), 0.));
            let mut shift = 0.;
            for pair in changes.windows(2) {
                let (start, delta) = pair[0];
                shift += delta;
                for pos in &mut self.offsets[start..pair[1].0] {
                    *pos += shift;
                }
            }
            self.max_y = (self.offset(d.rows.len()) + foot - self.view_height).max(0.);
            if pin_previous {
                self.y = (self.y + (self.offset(first) - origin)).max(0.);
            }
        }
        self.x = self.x.clamp(0., self.max_x);
        self.y = if at_end {
            self.max_y
        } else {
            self.y.min(self.max_y)
        };
        self.pending_end = false;
        self.first = self.row_at(self.y);
        if std::mem::take(&mut self.follow_first)
            || at_end
            || self.active < self.first
            || self.offset(self.active) >= self.y + self.view_height
        {
            self.active = if at_end {
                self.row_at(self.offset(d.rows.len()))
            } else {
                self.first
            };
            self.reveal_active();
        }
        Ok(())
    }
    pub fn render(&mut self, c: &mut Canvas, r: Rect) -> Result {
        if self.view_height != r.size().height() {
            self.view_height = r.size().height();
            self.reveal_active();
        }
        if self.width != r.size().width() {
            self.width = r.size().width();
            self.invalidate();
        }
        self.render_slice(c, r, 0.)?;
        self.scrollbar(c, r, self.y)
    }

    // Keep layout at full viewport width/height even when a long-distance
    // transition exposes only part of this page.
    fn render_slice(&mut self, c: &mut Canvas, r: Rect, shift: f64) -> Result {
        let [x, top, right, bottom] = r.edges();
        let clip = Rect::new(x, top + shift.max(0.), right, bottom + shift.min(0.));
        let translated = Rect::new(x, top + shift, right, bottom + shift);
        let follow = self.follow_first || self.pending_end;
        self.prepare(c)?;
        if follow && self.mode == ViewMode::Read && self.active == self.first && shift == 0. {
            self.follow_scroll();
        }
        if self.reveal_reader() {
            self.prepare(c)?;
        }
        self.reader
            .begin(self.active, self.caret_visible && !self.focus_nav);
        let Some(mut doc) = self.doc.take() else {
            return Ok(());
        };
        let result = c.clip(clip, |c| match &mut doc.body {
            Body::Rich(d, _, f) => self.rich(c, clip, d, *f, &doc.target, shift.min(0.)),
            Body::Image(page) => self.media(c, translated, page),
            Body::Grid(data) => self.table(c, translated, data),
        });
        self.doc = Some(doc);
        result
    }

    fn scrollbar(&self, c: &mut Canvas, r: Rect, position: f64) -> Result {
        if self.max_y > 0. && !self.image() {
            let [_, t, right, _] = r.edges();
            let h = r.size().height();
            let thumb = (h * h / (self.max_y + h)).max(22.).min(h);
            c.fill(
                rect(
                    right - 7.,
                    t + (h - thumb) * position / self.max_y,
                    4.,
                    thumb,
                ),
                2.,
                c.p.line,
            )?;
        }
        Ok(())
    }
    fn rich(
        &mut self,
        c: &mut Canvas,
        r: Rect,
        d: &peeknib_format::Document,
        format: Format,
        doc_target: &Target,
        shift: f64,
    ) -> Result {
        let p = c.p;
        let [left, top, _, bottom] = r.edges();
        let col = Column::new(format, self.width, self.skin, self.mode);
        let Column {
            prose,
            md,
            margin,
            width: max,
            ..
        } = col;
        let mut i = if shift < 0. {
            self.row_at(self.y - shift)
        } else {
            self.first
        };
        let mut y = top + shift + self.offset(i) - c.snap(self.y);
        if d.rows.is_empty() {
            return c.label(
                "空白文档",
                rect(left + margin, y, max, 40.),
                font(15., p.dim, 420),
            );
        }
        while i < d.rows.len() && y < bottom {
            let row = &d.rows[i];
            let quote = row.kind == Kind::Quote;
            let code = md && row.kind == Kind::Code;
            let Some(layout) = self.layouts.get(&i) else {
                break;
            };
            let total = self.heights[i];
            let query = if self.matches.binary_search(&i).is_ok() {
                &self.query
            } else {
                ""
            };
            let start = left + margin + col.indent(row) + col.padding(row);
            let available = col.available(row);
            if self.mode == ViewMode::Split && self.active == i {
                c.fill(
                    rect(left + margin - 11., y + 2., 2., total - 4.),
                    1.,
                    p.accent,
                )?;
            }
            let layout = match layout {
                RowLayout::Paragraph(layout) => layout,
                RowLayout::Table(cells) => {
                    let cols = row
                        .table
                        .as_ref()
                        .and_then(|table| self.tables.get(&table.start))
                        .ok_or_else(|| error("Missing Markdown table columns"))?;
                    let area = rect(start, y, available, total);
                    self.hits.clipped(area, r, Action::Row(i));
                    cells.draw(c, cols, area, self.x, query, (i, &mut self.reader))?;
                    y += total;
                    i += 1;
                    continue;
                }
            };
            let h = layout.size().height().max(20. * self.zoom);
            let (before, after) = col.spacing(&d.rows, i, self.zoom);
            let shift = if md {
                self.x.min((layout.size().width() - available).max(0.))
            } else {
                self.x
            };
            let x = start - c.snap(shift);
            let bg = match row.kind {
                Kind::Added => Some(p.tint),
                Kind::Removed => Some(p.minus),
                Kind::Hunk => Some(p.panel),
                _ if code => Some(p.panel),
                _ if !prose && self.active == i => Some(p.panel),
                _ => None,
            };
            if let Some(color) = bg {
                let area = if md {
                    let gap = if code && after > 2. { after * 0.5 } else { 0. };
                    rect(left + margin, y, max, total - gap)
                } else {
                    rect(left, y, self.width, total)
                };
                c.fill(area, 0., color)?;
            }
            if i == 0 && row.kind == Kind::Heading(1) {
                col.cover(
                    c,
                    rect(left + margin, y, max, total),
                    layout,
                    doc_target,
                    self.zoom,
                    before,
                )?;
            }
            if quote {
                col.quote(
                    c,
                    Point::new(left + margin + col.indent(row), y + before),
                    h,
                    self.zoom,
                )?;
            }
            if row.kind == Kind::Rule {
                c.fill(rect(left + margin, y + 10., max, 1.), 0., p.line)?
            }
            self.hits
                .clipped(rect(left, y, self.width, total), r, Action::Row(i));
            let (paint, origin) =
                visible_paragraph(c, row, layout, Point::new(x, y + before), r, col, self.zoom)?;
            c.put_marked(&paint, origin.x(), origin.y(), query)?;
            self.reader
                .paint(c, i, 0, Point::new(x, y + before), layout)?;
            if !prose {
                c.fill(rect(left, y, margin - 5., total), 0., bg.unwrap_or(p.bg))?;
                let mut style = font(12., p.dim, 400);
                style.align = TextAlign::End;
                c.label(&row.line.to_string(), rect(left + 2., y, 48., total), style)?;
            }
            if row.fold_end.is_some() {
                let bx = if prose { x - 21. } else { left + 54. };
                let area = rect(bx, y + before, 20., h.min(50.));
                let folded = self.folded.contains(&i);
                c.label(
                    if folded { "▸" } else { "▾" },
                    area,
                    font(13., if folded { p.accent } else { p.dim }, 500),
                )?;
                self.hits.clipped(area, r, Action::Fold(i));
            }
            y += total;
            i = if self.folded.contains(&i) {
                row.fold_end.unwrap_or(i + 1)
            } else {
                i + 1
            };
        }
        Ok(())
    }
    fn table(&mut self, c: &mut Canvas, r: Rect, data: &mut peeknib_data::Dataset) -> Result {
        let p = c.p;
        let [l, t, _, b] = r.edges();
        let plain = data.headers().is_empty();
        let top = t + if plain { 0. } else { ROW + 4. };
        self.max_y = (data.len() as f64 * ROW - (b - top)).max(0.);
        self.y = self.y.clamp(0., self.max_y);
        self.first = (self.y / ROW) as usize;
        let mut y = top - c.snap(self.y % ROW);
        if self.active < self.first
            || self.active >= data.len()
            || y + self.active.saturating_sub(self.first) as f64 * ROW >= b
        {
            self.active = self.first;
        }
        self.reader.activate(self.active);
        let rows = match data.rows(self.first, ((b - top).max(0.) / ROW).ceil() as usize + 1) {
            Ok(rows) => rows,
            Err(e) => {
                return c.label(
                    &e,
                    rect(l + 20., top, self.width - 40., 50.),
                    font(14., p.red, 500),
                );
            }
        };
        let gutter = 74.;
        if plain {
            let w = rows.iter().flatten().map(|s| s.width()).max().unwrap_or(0);
            self.max_x = self.max_x.max(w as f64 * 9. + 100. - self.width);
        } else {
            self.max_x = (self.widths.iter().sum::<f64>() + gutter - self.width).max(0.)
        }
        if self.reader.take_reveal()
            && let Some(row) = rows.get(self.active - self.first)
        {
            let byte = self.reader.position_byte(self.active);
            let mut offset = 0;
            let mut left = 0.;
            for (i, s) in row.iter().enumerate() {
                let width = self
                    .widths
                    .get(i)
                    .copied()
                    .unwrap_or(self.max_x + self.width);
                if byte <= offset + s.len() {
                    if plain {
                        let mut style = font(13.5, p.ink, 400);
                        style.family = Some("monospace".into());
                        let pos = c
                            .text
                            .layout(&s[..s.floor_char_boundary(byte - offset)], &style, None)
                            .map_err(error)?
                            .size()
                            .width();
                        self.x = self.x.max(pos + gutter + 28. - self.width).min(pos);
                    } else {
                        self.x = self.x.max(left + width + gutter - self.width).min(left);
                    }
                    break;
                }
                offset += s.len() + 1;
                left += width;
            }
        }
        self.x = self.x.clamp(0., self.max_x);
        let mut cells = |c: &mut Canvas, items: &[String], y: f64, row: Option<usize>| -> Result {
            let header = row.is_none();
            let mut x = l + gutter - c.snap(self.x);
            let mut start = 0;
            for (i, s) in items.iter().enumerate() {
                if x >= l + self.width {
                    break;
                }
                let w = self
                    .widths
                    .get(i)
                    .copied()
                    .unwrap_or(self.max_x + self.width);
                if x + w > l + gutter {
                    let mut style = font(
                        13.5,
                        if header { p.accent } else { p.ink },
                        if header { 650 } else { 400 },
                    );
                    if plain {
                        style.family = Some("monospace".into())
                    }
                    let text = s.replace(['\r', '\n', '\t'], " ");
                    style.overflow = oxiview::text::TextOverflow::Ellipsis;
                    style.max_lines = Some(1);
                    let layout = c.text.layout(&text, &style, Some(w - 20.)).map_err(error)?;
                    let origin = Point::new(x + 10., y + (ROW - layout.size().height()) * 0.5);
                    if let Some(idx) = row {
                        self.reader.paint(c, idx, start, origin, &layout)?;
                    }
                    c.put(&layout, origin.x(), origin.y())?;
                    if !plain {
                        c.fill(rect(x, y, 1., ROW), 0., p.line)?
                    }
                }
                start += s.len() + 1;
                x += w;
            }
            Ok(())
        };
        for (i, row) in rows.iter().enumerate() {
            let idx = self.first + i;
            let color = if idx % 2 == 1 && !plain {
                p.panel
            } else {
                p.bg
            };
            c.fill(rect(l, y, self.width, ROW), 0., color)?;
            self.hits.clipped(
                rect(l, y, self.width, ROW),
                rect(l, top, self.width, b - top),
                Action::Row(idx),
            );
            cells(c, row, y, Some(idx))?;
            c.fill(rect(l, y, gutter, ROW), 0., color)?;
            let mut style = font(12., p.dim, 400);
            style.align = TextAlign::End;
            c.label(
                &(idx + 1).to_string(),
                rect(l + 1., y, gutter - 12., ROW),
                style,
            )?;
            y += ROW;
        }
        if !plain {
            c.fill(rect(l, t, self.width, ROW + 4.), 0., p.tint)?;
            cells(c, data.headers(), t + 2., None)?;
            c.fill(rect(l, t, gutter, ROW + 4.), 0., p.tint)?;
            c.label(
                "#",
                rect(l + 42., t, 26., ROW + 4.),
                font(13., p.accent, 600),
            )?;
        }
        if data.is_empty() {
            c.label(
                "No rows",
                rect(l + 24., top + 8., 200., 32.),
                font(15., p.dim, 430),
            )?
        }
        Ok(())
    }
    fn media(&mut self, c: &mut Canvas, r: Rect, page: &Page) -> Result {
        let w = r.size().width();
        let h = r.size().height();
        let (nw, nh) = (page.size.0 as f64, page.size.1 as f64);
        let fit = ((w - 40.) / nw).min((h - 40.) / nh).max(0.001) * self.zoom;
        let (iw, ih) = (nw * fit, nh * fit);
        self.max_x = (iw - w).max(0.) / 2. + 24.;
        self.max_y = (ih - h).max(0.) / 2. + 24.;
        self.x = self.x.clamp(-self.max_x, self.max_x);
        self.y = self.y.clamp(-self.max_y, self.max_y);
        let x = r.origin().x() + (w - iw) / 2. - self.x;
        let y = r.origin().y() + (h - ih) / 2. - self.y;
        c.fill(r, 0., c.p.panel)?;
        if self.grid {
            let mut ty = r.origin().y();
            let mut odd = false;
            while ty < r.origin().y() + h {
                let mut tx = r.origin().x() + if odd { 16. } else { 0. };
                while tx < r.origin().x() + w {
                    c.fill(rect(tx, ty, 16., 16.), 0., c.p.line)?;
                    tx += 32.
                }
                odd = !odd;
                ty += 16.;
            }
        }
        c.draw(Primitive::Image(rect(x, y, iw, ih), page.image.clone()))
    }
}
fn cell_width(text: &str) -> f64 {
    (text.width() as f64 * 8.5 + 36.).clamp(100., 340.)
}

// A scene clip alone would still build one scene node for every offscreen
// glyph. For exceptional lines, keep the full layout for hit testing but paint
// only a small range of complete visual lines, with an overscan on both ends.
fn visible_paragraph(
    c: &mut Canvas,
    row: &Row,
    full: &TextLayout,
    origin: Point,
    viewport: Rect,
    column: Column,
    zoom: f64,
) -> Result<(TextLayout, Point)> {
    let whole = || (full.clone(), origin);
    if full.glyph_count() < 2048 {
        return Ok(whole());
    }
    let [left, top, right, bottom] = viewport.edges();
    let overscan = 100. * zoom;
    let (a, b) = if full.line_count() > 1 {
        if full.size().height() <= viewport.size().height() + overscan {
            return Ok(whole());
        }
        (
            Point::new(-1., top - origin.y() - overscan),
            Point::new(full.size().width() + 1., bottom - origin.y() + overscan),
        )
    } else {
        (
            Point::new(left - origin.x() - overscan, 0.),
            Point::new(right - origin.x() + overscan, 0.),
        )
    };
    let start = full.hit_test_point(a);
    let end = full.hit_test_point(b);
    if start >= end || start == 0 && end == full.source_text().len() {
        return Ok(whole());
    }
    let Some(first) = full.selection_rects(start..start + 1).first().copied() else {
        return Ok(whole());
    };
    // Trimming at visual boundaries is safe for left-to-right spans.
    // Keep directionally reordered paragraphs intact.
    if full.source_text().chars().any(|ch| matches!(ch, '\u{0590}'..='\u{08ff}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return Ok(whole());
    }
    let mut visible = Row::new(row.line, row.kind);
    let mut pos = 0;
    for span in &row.spans {
        let size = span.text.len() + span.text.matches('\t').count() * 3;
        if pos < end && start < pos + size {
            let text = &full.source_text()[start.max(pos)..end.min(pos + size)];
            visible.spans.push(Span {
                text: text.to_owned(),
                tone: span.tone,
            });
        }
        pos += size;
        if pos >= end {
            break;
        }
    }
    let cropped = column.layout(c, &visible, zoom)?;
    Ok((
        cropped,
        Point::new(
            origin.x() + first.origin().x(),
            origin.y() + first.origin().y(),
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxiview::text::TextSystem;

    fn document(source: &str, format: Format) -> Loaded {
        Loaded {
            target: Target::default(),
            label: "test".into(),
            body: Body::Rich(
                peeknib_format::parse(format, source, "rs"),
                source.into(),
                format,
            ),
        }
    }

    fn paint(view: &mut Preview, width: f64, height: f64) {
        let mut fonts = TextSystem::default();
        let mut c = Canvas::new(&mut fonts, 1., Palette::new(false), None).unwrap();
        view.hits.0.clear();
        view.render(&mut c, rect(SIDE, TOP, width, height)).unwrap();
    }

    #[test]
    fn end_measures_the_last_wrapped_row_and_clips_its_hit_area() {
        let mut view = Preview::new();
        let lines = format!("{}{}", "one\n".repeat(200), "long 文字 ".repeat(600));
        view.install(document(&lines, Format::Text), true, 0);
        paint(&mut view, 280., 160.);
        assert_eq!(view.heights[200], 0.);
        view.end();
        paint(&mut view, 280., 160.);
        assert!(view.heights[200] > 160.);
        assert_eq!(view.y, view.max_y);
        assert_eq!(view.first, 200);
        assert_eq!(view.active, view.first);
        assert!(matches!(
            view.hits.hit(SIDE + 5., TOP + 20.),
            Some(Action::Row(200))
        ));
        assert!(view.hits.hit(SIDE + 5., TOP - 5.).is_none());
        assert!(view.hits.hit(SIDE - 5., TOP + 5.).is_none());
    }

    #[test]
    fn folded_tail_is_never_selected_for_copy() {
        let mut view = Preview::new();
        let source = format!("{}# Tail\n\nlast\n", "line\n".repeat(120));
        view.install(document(&source, Format::Markdown), true, 0);
        let tail = view.nav.last().unwrap().index;
        view.fold(tail);
        paint(&mut view, 500., 72.);
        view.end();
        paint(&mut view, 500., 72.);
        assert!(view.first <= tail);
        assert_eq!(view.active, view.first);
        view.scroll(0., -20.);
        paint(&mut view, 500., 72.);
        assert_eq!(view.active, view.first);
    }

    #[test]
    fn zoom_and_wider_view_clear_old_horizontal_limits() {
        let mut view = Preview::new();
        view.install(document(&"a".repeat(110), Format::Code), true, 0);
        paint(&mut view, 270., 160.);
        view.scroll(300., 0.);
        assert!(view.x > 0.);
        view.zoom = 0.65;
        view.invalidate();
        paint(&mut view, 1600., 160.);
        assert_eq!(view.x, 0.);
        assert_eq!(view.max_x, 0.);
    }

    #[test]
    fn jump_over_unseen_long_row_reveals_the_right_outline_entry() {
        let mut view = Preview::new();
        let chapters = (0..80)
            .map(|i| format!("# Part {i}\n\n{}\n", "alpha ".repeat(100)))
            .collect::<String>();
        view.install(document(&chapters, Format::Markdown), true, 0);
        paint(&mut view, 300., 260.);
        let target = view.nav[45].index;
        view.jump(target);
        paint(&mut view, 300., 260.);
        assert_eq!(view.active, target);
        assert_eq!(view.nav_cursor, 45);
        assert!(view.nav_top <= 45 && view.nav_top + 7 > 45);
        assert!(view.hits.0.iter().any(|(_, a)| *a == Action::Row(target)));
        view.scroll(0., -view.y);
        assert_eq!(view.nav_top, 0);
    }

    #[test]
    fn painting_a_long_paragraph_preserves_the_last_visual_line() {
        let mut fonts = TextSystem::default();
        let mut canvas = Canvas::new(&mut fonts, 1., Palette::new(false), None).unwrap();
        let source = format!("{}**End**", "the rain 落下 ".repeat(800));
        let doc = peeknib_format::parse(Format::Markdown, &source, "md");
        let row = &doc.rows[0];
        let col = Column::new(Format::Markdown, 350., Skin::Porcelain, ViewMode::Read);
        let full = col.layout(&mut canvas, row, 1.).unwrap();
        let top = 160. - full.size().height();
        let (cropped, origin) = visible_paragraph(
            &mut canvas,
            row,
            &full,
            Point::new(0., top),
            rect(0., 0., 350., 160.),
            col,
            1.,
        )
        .unwrap();
        assert!(cropped.glyph_count() < 1000);
        assert!(cropped.source_text().ends_with("End"));
        assert!((origin.y() + cropped.size().height() - 160.).abs() < 1.);
    }

    #[test]
    fn markdown_table_reflows_on_resize_zoom_and_reload() {
        let mut view = Preview::new();
        let source = "| Name | 说明 |\n| --- | --- |\n| A | 中英文混排的单元格需要独立换行。This is the second column of the first row. |\n| B | short |";
        view.install(document(source, Format::Markdown), true, 0);
        paint(&mut view, 850., 550.);
        let wide = view.heights[1];
        paint(&mut view, 360., 550.);
        let narrow = view.heights[1];
        assert!(narrow > wide);
        view.zoom = 1.5;
        view.invalidate();
        paint(&mut view, 360., 550.);
        assert!(view.heights[1] > narrow);
        assert!(view.heights[1] > view.heights[2]);
        assert!(matches!(
            view.hits.hit(SIDE + 90., TOP + view.offset(2) - 1.),
            Some(Action::Row(1))
        ));
        view.install(
            document("| x | y | z |\n|---|---|---|\n|1|2|3|", Format::Markdown),
            false,
            0,
        );
        paint(&mut view, 280., 300.);
        assert!(view.max_x > 0.);
        view.scroll(1000., 0.);
        assert_eq!(view.x, view.max_x);
        paint(&mut view, 840., 300.);
        assert_eq!(view.x, 0.);
    }
    #[test]
    fn markdown_table_jump_can_start_after_the_header_and_keep_source_lines() {
        let mut view = Preview::new();
        let mut source = String::from("# Heading\n\n| Key | Description |\n|---|---|\n");
        for i in 0..500 {
            source.push_str(&format!("| `{i}` | 第{i}项 |\n"))
        }
        view.install(document(&source, Format::Markdown), true, 0);
        view.fold(0);
        view.find("第300项".into(), true);
        paint(&mut view, 420., 240.);
        assert_eq!(view.line(), 305);
        assert_eq!(view.first, 302);
        assert!(view.layouts.len() < 12);
        assert!(matches!(view.layouts.get(&302), Some(RowLayout::Table(_))));
        assert!(view.tables.contains_key(&1));
        assert!(!view.layouts.contains_key(&1));
    }

    #[test]
    fn page_material_and_view_mode_survive_open_and_reflow() {
        let mut page = Preview::new();
        let content = "# 最后一班渡船\n\n滚动到下一节。\n\n## 航行记录\n\n在白塔灯台停泊。";
        page.install(document(content, Format::Markdown), true, 0);
        assert!(!page.sidebar);
        paint(&mut page, 1160., 760.);
        let wide_title = page.heights[0];

        page.skin = Skin::Islet;
        page.install(document(content, Format::Markdown), true, 0);
        assert!(page.sidebar);
        assert_eq!(page.skin, Skin::Islet);
        assert_eq!(page.mode, ViewMode::Read);
        page.mode = ViewMode::Split;
        page.invalidate();
        paint(&mut page, 620., 660.);
        assert!(page.heights[0] < wide_title);
        assert_eq!(page.nav.len(), 2);
    }

    #[test]
    fn source_navigation_unfolds_rows_and_scrolls_only_when_necessary() {
        let mut page = Preview::new();
        page.mode = ViewMode::Split;
        let long = format!("# 标题\n\n{}", "段落\n".repeat(100));
        page.install(document(&long, Format::Markdown), true, 0);
        paint(&mut page, 540., 360.);
        assert_eq!(page.first_line(), 1);
        page.reveal_line(3);
        assert_eq!(page.y, 0.);
        assert_eq!(page.line(), 3);
        page.fold(0);
        page.jump_line(56);
        assert!(page.folded.is_empty());
        assert_eq!(page.first_line(), 56);
        paint(&mut page, 540., 360.);
        assert_eq!(page.first_line(), 56);
        page.reveal_line(58);
        assert_eq!(page.line(), 58);
        assert_eq!(page.first_line(), 56);
        page.reveal_line(1);
        assert_eq!(page.first_line(), 1);
        assert_eq!(page.y, 0.);
    }

    #[test]
    fn reverse_scroll_after_jump_keeps_moving_by_requested_distance() {
        let mut page = Preview::new();
        let source = format!(
            "{}{}\n{}",
            "short\n".repeat(100),
            "长段落 abc ".repeat(120),
            "next\n".repeat(40)
        );
        page.install(document(&source, Format::Markdown), true, 0);
        page.jump(101);
        paint(&mut page, 440., 360.);
        assert_eq!(page.heights[100], 0.);
        let top = page.offset(101) - page.y;
        page.scroll(0., -7.);
        paint(&mut page, 440., 360.);
        assert!(page.heights[100] > 360.);
        assert_eq!(page.first, 100);
        assert!((page.offset(101) - page.y - top - 7.).abs() < 0.01);
        assert!(matches!(
            page.hits.hit(SIDE + 100., TOP + 8.),
            Some(Action::Row(101))
        ));
        page.scroll(0., 7.);
        paint(&mut page, 440., 360.);
        assert!((page.offset(101) - page.y - top).abs() < 0.01);
    }
    #[test]
    fn reverse_scroll_fills_shorter_than_expected_rows_and_skips_folds() {
        let mut page = Preview::new();
        let source = format!(
            "{}# Block\n{}# Anchor\n{}",
            "short\n".repeat(80),
            "hidden\n".repeat(100),
            "next\n".repeat(40)
        );
        page.install(document(&source, Format::Markdown), true, 0);
        page.fold(80);
        page.jump(181);
        paint(&mut page, 390., 390.);
        page.scroll(0., -211.);
        paint(&mut page, 390., 390.);
        assert!((page.offset(181) - page.y - 211.).abs() < 0.01);
        assert!(page.first < 80);
        assert!(page.heights[81..181].iter().all(|&h| h == 0.));
        assert!(page.hits.hit(SIDE + 100., TOP + 0.1).is_some());
        let offsets = page.offsets.clone();
        page.metrics();
        for (expected, actual) in offsets.iter().zip(&page.offsets) {
            assert!((expected - actual).abs() < 0.001);
        }
    }
}
