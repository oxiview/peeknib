//! Reading modes address rendered text. Coordinates are byte boundaries between
//! extended graphemes. Source lines stay independent of wraps and table cells.
use super::{Body, Preview, ROW};
use crate::{canvas::*, field::word_motion};
use oxiview::{Point, Rect, desktop::KeyCode, luminous::with_alpha, text::TextLayout};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReadMode {
    #[default]
    Normal,
    Visual,
    VisualLine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    row: usize,
    byte: usize,
}

// Only the current viewport's shaped runs are retained for pointer hit tests.
struct Fragment {
    row: usize,
    start: usize,
    origin: Point,
    layout: TextLayout,
}

#[derive(Default)]
pub(super) struct Reader {
    at: Position,
    anchor: Option<Position>,
    mode: ReadMode,
    desired: Option<usize>,
    reveal: bool,
    fragments: Vec<Fragment>,
    blink: bool,
    scalar_col: usize,
}

fn snap(s: &str, at: usize) -> usize {
    if at == 0 || s.is_empty() {
        return 0;
    }
    s.grapheme_indices(true)
        .take_while(|(i, _)| *i <= at)
        .last()
        .map_or(0, |(i, _)| i)
}

fn after(s: &str, at: usize) -> usize {
    let at = s.floor_char_boundary(at);
    at + s[at..].graphemes(true).next().map_or(0, str::len)
}

fn line_text(row: &peeknib_format::Row) -> String {
    if let Some(table) = &row.table {
        table
            .cells
            .iter()
            .map(|cell| {
                cell.iter()
                    .map(|s| s.text.as_str())
                    .collect::<String>()
                    .replace('\t', "    ")
            })
            .collect::<Vec<_>>()
            .join("\t")
    } else {
        row.text().replace('\t', "    ")
    }
}

fn grid_text(row: &[String]) -> String {
    row.iter()
        .map(|s| s.replace(['\t', '\n', '\r'], " "))
        .collect::<Vec<_>>()
        .join("\t")
}

impl Preview {
    pub fn read_mode(&self) -> ReadMode {
        self.reader.mode
    }
    pub fn clear_selection(&mut self) {
        self.reader.mode = ReadMode::Normal;
        self.reader.anchor = None;
    }
    fn row_text(&mut self, index: usize) -> Option<String> {
        match &mut self.doc.as_mut()?.body {
            Body::Rich(doc, ..) => doc.rows.get(index).map(line_text),
            Body::Grid(data) => data.rows(index, 1).ok()?.first().map(|r| grid_text(r)),
            Body::Image(_) => None,
        }
    }
    fn row_count(&self) -> usize {
        match self.body() {
            Some(Body::Rich(doc, ..)) => doc.rows.len(),
            Some(Body::Grid(data)) => data.len(),
            _ => 0,
        }
    }
    /// Return the one-based source line and Unicode scalar column in the display row.
    pub fn read_position(&self) -> (usize, usize) {
        let row = self.active;
        let line = match self.body() {
            Some(Body::Rich(doc, ..)) => doc.rows.get(row).map_or(1, |r| r.line),
            _ => row.saturating_add(1),
        };
        let column = if self.reader.at.row == row {
            self.reader.scalar_col.max(1)
        } else {
            1
        };
        (line, column)
    }
    pub fn set_read_position(&mut self, line: usize, column: usize) {
        self.clear_selection();
        let row = self
            .source_row(line.max(1))
            .min(self.row_count().saturating_sub(1));
        self.jump(row);
        if let Some(s) = self.row_text(row) {
            let byte = s
                .char_indices()
                .nth(column.saturating_sub(1))
                .map_or(s.len(), |(i, _)| i);
            self.place_at(row, snap(&s, byte), &s, false);
        }
    }
    /// A buffer picker addresses raw source. Resolve its occurrence in rendered
    /// text even when Markdown has stripped prefixes, links, or emphasis markers.
    pub fn set_search_position(&mut self, line: usize, column: usize, query: &str) {
        self.clear_selection();
        self.find(query.to_owned(), false);
        let Some(Body::Rich(d, source, _)) = self.body() else {
            self.set_read_position(line, column);
            return;
        };
        let needle = query.to_ascii_lowercase();
        let ordinal = source.lines().nth(line.saturating_sub(1)).map_or(0, |raw| {
            let prefix = raw
                .char_indices()
                .nth(column.saturating_sub(1))
                .map_or(raw.len(), |(i, _)| i);
            raw[..prefix].to_ascii_lowercase().matches(&needle).count()
        });
        let mut candidates = self
            .matches
            .iter()
            .copied()
            .filter(|&i| d.rows[i].line == line)
            .flat_map(|i| {
                let text = line_text(&d.rows[i]).to_ascii_lowercase();
                text.match_indices(&needle)
                    .map(|(byte, _)| (i, byte))
                    .collect::<Vec<_>>()
            });
        let first = candidates.next();
        let Some((row, byte)) = (if ordinal == 0 {
            first
        } else {
            candidates.nth(ordinal - 1).or(first)
        }) else {
            self.set_read_position(line, column);
            return;
        };
        let text = line_text(&d.rows[row]);
        self.jump(row);
        self.place_at(row, snap(&text, byte), &text, false)
    }

    pub fn read_word(&self) -> Option<String> {
        let Body::Rich(d, ..) = self.body()? else {
            return None;
        };
        let s = line_text(d.rows.get(self.active)?);
        let at = snap(&s, self.reader.position_byte(self.active));
        let i = at + s[at..].find(|c: char| c.is_alphanumeric() || c == '_')?;
        let start = word_motion(&s, after(&s, i), 'b', 1);
        let end = word_motion(&s, start, 'w', 1);
        // Include grapheme extenders, but stop before the whitespace preceding
        // the next keyword. Reuse the editor's Vim keyword classification.
        Some(s[start..end].trim_end().into())
    }

    pub fn read_selection(&mut self) -> Option<String> {
        let (a, b) = self.reader.bounds()?;
        let mut out = String::new();
        let body = &mut self.doc.as_mut()?.body;
        if matches!(body, Body::Grid(_)) && b.row - a.row >= 4096 {
            return None;
        }
        let mut batch = Vec::new().into_iter();
        for i in a.row..=b.row {
            if i > a.row {
                out.push('\n')
            }
            let s = match body {
                Body::Rich(doc, ..) => line_text(doc.rows.get(i)?),
                Body::Grid(data) => {
                    if batch.len() == 0 {
                        batch = data.rows(i, (b.row - i + 1).min(16)).ok()?.into_iter();
                    }
                    grid_text(&batch.next()?)
                }
                Body::Image(_) => return None,
            };
            if self.reader.mode == ReadMode::VisualLine {
                out.push_str(&s)
            } else {
                let start = if i == a.row { snap(&s, a.byte) } else { 0 };
                let end = if i == b.row {
                    after(&s, snap(&s, b.byte))
                } else {
                    s.len()
                };
                out.push_str(s.get(start..end)?)
            }
            if out.len() > 4 << 20 {
                return None;
            }
        }
        Some(out)
    }

    pub fn place_cursor(&mut self, p: Point) {
        let row = self.active;
        let nearest = self
            .reader
            .fragments
            .iter()
            .filter(|f| f.row == row)
            .min_by(|a, b| {
                let distance = |f: &Fragment| {
                    let x = p.x() - f.origin.x();
                    (-x).max(x - f.layout.size().width()).max(0.)
                };
                distance(a).total_cmp(&distance(b))
            });
        if let Some(f) = nearest {
            let local = Point::new(p.x() - f.origin.x(), p.y() - f.origin.y());
            let offset = f.start + snap(f.layout.source_text(), f.layout.hit_test_point(local));
            if let Some(s) = self.row_text(row) {
                self.place_at(row, snap(&s, offset), &s, false)
            }
        }
    }

    fn place_at(&mut self, row: usize, byte: usize, text: &str, vertical: bool) {
        self.active = row;
        self.reader.at = Position { row, byte };
        self.reader.scalar_col = text[..byte].chars().count() + 1;
        if !vertical {
            self.reader.desired = None
        }
        self.reader.reveal = true;
        self.follow_first = false;
        self.pending_end = false;
        self.anchor = None;
        let header = self.grid_header();
        let (top, bottom) = if self.offsets.is_empty() {
            ((row as f64) * ROW, (row as f64 + 1.) * ROW)
        } else {
            (self.offset(row), self.offset(row + 1))
        };
        let height = (self.view_height - header).max(1.);
        if top < self.y || bottom > self.y + height {
            if bottom - top <= height {
                self.y = self.y.max(bottom - height).min(top)
            } else if bottom <= self.y || top >= self.y + height {
                self.y = top
            }
            self.y = self.y.clamp(0., self.max_y)
        }
        self.reveal_active();
    }
    fn grid_header(&self) -> f64 {
        if let Some(Body::Grid(data)) = self.body()
            && !data.headers().is_empty()
        {
            ROW + 4.
        } else {
            0.
        }
    }
    fn step_row(&self, at: usize, back: bool) -> Option<usize> {
        let n = self.row_count();
        if back {
            if at == 0 {
                return None;
            }
            if self.offsets.is_empty() {
                Some(at - 1)
            } else {
                Some(
                    self.offsets
                        .partition_point(|&p| p < self.offset(at))
                        .saturating_sub(1),
                )
            }
        } else {
            let next = if self.folded.contains(&at)
                && let Some(Body::Rich(doc, ..)) = self.body()
            {
                doc.rows.get(at)?.fold_end.unwrap_or(at + 1)
            } else {
                at + 1
            };
            (next < n).then_some(next)
        }
    }

    pub fn read_key(&mut self, code: KeyCode, shift: bool) -> bool {
        use KeyCode::*;
        let eligible = matches!(
            code,
            KeyV | KeyH
                | KeyJ
                | KeyK
                | KeyL
                | ArrowLeft
                | ArrowDown
                | ArrowUp
                | ArrowRight
                | KeyW
                | KeyE
                | KeyB
                | KeyG
                | Digit0
                | Home
                | End
        ) || shift && matches!(code, Digit4 | Digit6);
        if !eligible {
            return false;
        }
        let mut row = self.active.min(self.row_count().saturating_sub(1));
        // A recognized Vim key must never fall through to a legacy binding
        // (e.g. opening an external editor with e on an empty document).
        let Some(mut text) = self.row_text(row) else {
            return true;
        };
        let mut byte = snap(&text, self.reader.position_byte(row));
        let mut vertical = false;
        match code {
            KeyV => {
                let mode = if shift {
                    ReadMode::VisualLine
                } else {
                    ReadMode::Visual
                };
                if self.reader.mode == mode {
                    self.clear_selection();
                    return true;
                }
                self.reader.anchor.get_or_insert(Position { row, byte });
                self.reader.mode = mode;
            }
            KeyH | ArrowLeft => {
                byte = text[..byte]
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i)
            }
            KeyL | ArrowRight => byte = snap(&text, after(&text, byte)),
            KeyJ | KeyK | ArrowDown | ArrowUp => {
                vertical = true;
                let desired = *self
                    .reader
                    .desired
                    .get_or_insert_with(|| text[..byte].graphemes(true).count());
                if let Some(next) = self.step_row(row, matches!(code, KeyK | ArrowUp))
                    && let Some(s) = self.row_text(next)
                {
                    row = next;
                    text = s;
                    byte = text
                        .grapheme_indices(true)
                        .nth(desired)
                        .map_or_else(|| snap(&text, text.len()), |(i, _)| i);
                }
            }
            KeyW | KeyE | KeyB => {
                let mut motion = match code {
                    KeyW => 'w',
                    KeyE => 'e',
                    _ => 'b',
                };
                if shift {
                    motion = motion.to_ascii_uppercase()
                }
                let back = code == KeyB;
                let to = word_motion(&text, byte, motion, 1);
                if back && text[..byte].trim().is_empty() || !back && to >= text.len() {
                    if let Some(next) = self.step_row(row, back)
                        && let Some(s) = self.row_text(next)
                    {
                        row = next;
                        text = s;
                        byte = match code {
                            KeyB => word_motion(&text, text.len(), motion, 1),
                            KeyE => {
                                word_motion(&format!(" {text}"), 0, motion, 1).saturating_sub(1)
                            }
                            _ => text.len() - text.trim_start().len(),
                        };
                    } else {
                        byte = to
                    }
                } else {
                    byte = to
                }
                byte = snap(&text, byte);
            }
            Digit0 | Home => byte = 0,
            Digit6 if shift => byte = snap(&text, text.len() - text.trim_start().len()),
            End | Digit4 if code == End || shift => byte = snap(&text, text.len()),
            KeyG => {
                row = if shift {
                    self.row_count().saturating_sub(1)
                } else {
                    0
                };
                self.jump(row);
                text = self.row_text(row).unwrap_or_default();
                byte = snap(&text, text.len() - text.trim_start().len());
            }
            _ => return false,
        }
        self.place_at(row, byte, &text, vertical);
        true
    }
}
impl Reader {
    pub(super) fn position_byte(&self, row: usize) -> usize {
        if self.at.row == row { self.at.byte } else { 0 }
    }
    pub(super) fn take_reveal(&mut self) -> bool {
        std::mem::take(&mut self.reveal)
    }
    fn bounds(&self) -> Option<(Position, Position)> {
        let a = self.anchor?;
        Some((a.min(self.at), a.max(self.at)))
    }
}

impl Reader {
    pub(super) fn activate(&mut self, row: usize) {
        if self.at.row != row {
            self.at = Position { row, byte: 0 };
            self.scalar_col = 1;
            self.desired = None;
        }
    }
    pub(super) fn begin(&mut self, active: usize, blink: bool) {
        self.fragments.clear();
        self.activate(active);
        self.blink = blink;
    }
    fn selected(&self, row: usize, part: Range<usize>, text: &str) -> Option<Range<usize>> {
        let (a, b) = self.bounds()?;
        if row < a.row || row > b.row {
            return None;
        }
        let entire = self.mode == ReadMode::VisualLine;
        let start = if !entire && row == a.row {
            a.byte.saturating_sub(part.start)
        } else {
            0
        };
        let end = if !entire && row == b.row {
            if b.byte < part.start {
                return None;
            }
            if b.byte >= part.end {
                text.len()
            } else {
                after(text, b.byte - part.start)
            }
        } else {
            text.len()
        };
        (start < end).then_some(start..end)
    }

    /// Paint in the coordinate system of each shaped fragment, using the same
    /// geometry for highlighting and pointer targeting (including bidi text).
    pub(super) fn paint(
        &mut self,
        c: &mut Canvas,
        row: usize,
        start: usize,
        origin: Point,
        layout: &TextLayout,
    ) -> Result {
        self.fragments.push(Fragment {
            row,
            start,
            origin,
            layout: layout.clone(),
        });
        let text = layout.source_text();
        let end = start + text.len();
        if let Some(range) = self.selected(row, start..end, text) {
            for area in layout.selection_rects(range) {
                let [l, t, r, b] = area.edges();
                c.fill(
                    rect(origin.x() + l, origin.y() + t, r - l, b - t),
                    2.,
                    with_alpha(c.p.accent, 0.28),
                )?;
            }
        }
        if self.blink && row == self.at.row && (start..=end).contains(&self.at.byte) {
            let b = caret(layout, self.at.byte - start);
            let x = origin.x() + b.origin().x();
            let y = origin.y() + b.origin().y();
            let h = b.size().height();
            let w = b.size().width().clamp(6., 48.);
            c.fill(rect(x, y + 2., w, h - 4.), 1., with_alpha(c.p.accent, 0.28))?;
            c.fill(rect(x, y + 2., 2., h - 4.), 1., c.p.accent)?;
        }
        Ok(())
    }
}

pub(super) fn caret(layout: &TextLayout, byte: usize) -> Rect {
    let s = layout.source_text();
    if let Some(b) = layout.selection_rects(byte..byte.saturating_add(1)).first() {
        return *b;
    }
    if let Some(b) = layout
        .selection_rects(s.len().saturating_sub(1)..s.len())
        .last()
    {
        let [_, y, x, b] = b.edges();
        return rect(x, y, 6., b - y);
    }
    rect(0., 0., 6., layout.size().height().max(20.))
}

impl Preview {
    pub(super) fn follow_scroll(&mut self) {
        let Some(Body::Rich(d, _, format)) = self.body() else {
            return;
        };
        let col = super::Column::new(*format, self.width, self.skin, self.mode);
        let i = self.first;
        if i >= d.rows.len() {
            return;
        }
        let Some(super::RowLayout::Paragraph(p)) = self.layouts.get(&i) else {
            return;
        };
        let (before, _) = col.spacing(&d.rows, i, self.zoom);
        let obscured = self.y - self.offset(i) - before;
        if obscured <= 0. {
            return;
        }
        if obscured >= p.size().height() - 2. {
            if let Some(row) = self.step_row(i, false) {
                self.active = row;
                self.reveal_active();
            }
            return;
        }
        // A single paragraph can span many screens. Use its shaped visual
        // lines to put the cursor on the first one that is still visible.
        if p.line_count() > 1 {
            let y = obscured + p.size().height() / p.line_count() as f64 * 0.6;
            let offset = p.hit_test_point(Point::new(0., y));
            let text = p.source_text();
            let byte = if offset == text.len() {
                snap(text, offset)
            } else {
                offset
            };
            self.reader.at = Position { row: i, byte };
            self.reader.scalar_col = text[..byte].chars().count() + 1;
            self.reader.desired = None;
        }
    }

    /// Once shaping establishes the requested row's actual height, pan only
    /// enough to keep its active grapheme in view.
    pub(super) fn reveal_reader(&mut self) -> bool {
        if !matches!(self.body(), Some(Body::Rich(..))) || !self.reader.take_reveal() {
            return false;
        }
        let i = self.active;
        let byte = self.reader.position_byte(i);
        let Some(Body::Rich(d, _, format)) = self.body() else {
            return false;
        };
        let Some(row) = d.rows.get(i) else {
            return false;
        };
        let Some(layout) = self.layouts.get(&i) else {
            return false;
        };
        let col = super::Column::new(*format, self.width, self.skin, self.mode);
        let width = col.available(row);
        let (area, limit) = match layout {
            super::RowLayout::Paragraph(p) => {
                let (before, _) = col.spacing(&d.rows, i, self.zoom);
                let [x, y, r, b] = caret(p, byte).edges();
                (
                    Rect::new(x, y + before, r, b + before),
                    (p.size().width() - width).max(0.),
                )
            }
            super::RowLayout::Table(cells) => {
                let Some(cols) = row.table.as_ref().and_then(|t| self.tables.get(&t.start)) else {
                    return false;
                };
                (cells.caret_rect(cols, byte), (cols.width - width).max(0.))
            }
        };
        let [l, t, r, b] = area.edges();
        let top = self.offset(i);
        let prior = self.y;
        self.x = self.x.max(r + 2. - width).min(l).clamp(0., limit);
        self.y = self
            .y
            .max(top + b - self.view_height)
            .min(top + t)
            .clamp(0., self.max_y);
        if self.y != prior {
            self.first = self.row_at(self.y);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{Loaded, Target};
    use KeyCode::*;
    use oxiview::text::TextSystem;
    use peeknib_format::Format;

    fn sample(s: &str, fmt: Format) -> Preview {
        let mut p = Preview::new();
        p.install(
            Loaded {
                target: Target::default(),
                label: "test".into(),
                body: Body::Rich(peeknib_format::parse(fmt, s, "md"), s.into(), fmt),
            },
            true,
            0,
        );
        p.caret_visible = true;
        p
    }
    fn paint(v: &mut Preview, w: f64, h: f64) {
        let mut fonts = TextSystem::default();
        let mut c = Canvas::new(&mut fonts, 1., Palette::new(false), None).unwrap();
        v.hits.0.clear();
        v.render(&mut c, rect(10., 20., w, h)).unwrap();
    }

    #[test]
    fn forward_backward_inclusive_words_and_visual_line() {
        let mut p = sample("alpha beta\nnext line", Format::Text);
        assert!(p.read_key(KeyV, false));
        p.read_key(KeyE, false);
        assert_eq!(p.read_selection().as_deref(), Some("alpha"));
        p.clear_selection();
        p.read_key(KeyW, false);
        assert_eq!(p.read_position(), (1, 7));
        assert_eq!(p.read_word().as_deref(), Some("beta"));
        p.read_key(KeyV, false);
        p.read_key(KeyB, false);
        assert_eq!(p.read_selection().as_deref(), Some("alpha b"));
        p.read_key(KeyV, true);
        p.read_key(KeyJ, false);
        assert_eq!(p.read_selection().as_deref(), Some("alpha beta\nnext line"));
        p.read_key(KeyV, true);
        assert!(p.read_selection().is_none());
    }
    #[test]
    fn grapheme_movement_keeps_emoji_combining_marks_and_cjk_whole() {
        let mut p = sample("中👩🏽‍🌾e\u{301} 好\n乙", Format::Text);
        p.read_key(KeyL, false);
        p.read_key(KeyV, false);
        assert_eq!(p.read_position(), (1, 2));
        p.read_key(KeyL, false);
        assert_eq!(p.read_selection().as_deref(), Some("👩🏽‍🌾e\u{301}"));
        p.read_key(KeyJ, false);
        assert_eq!(p.read_position(), (2, 1));
        p.read_key(KeyK, false);
        assert_eq!(p.read_position(), (1, 6));
        p.set_read_position(1, 4);
        assert_eq!(p.read_position(), (1, 2));
        p.read_key(KeyH, false);
        assert_eq!(p.read_position(), (1, 1));
    }
    #[test]
    fn table_hit_testing_and_cross_cell_selection() {
        let mut p = sample("| 甲 | 乙 |\n|---|---|\n| **左** | 右 |", Format::Markdown);
        paint(&mut p, 580., 320.);
        let piece = p.reader.fragments.last().unwrap();
        let origin = piece.origin;
        p.active = 1;
        p.place_cursor(origin);
        assert_eq!(p.read_position(), (3, 3));
        p.read_key(KeyV, false);
        p.read_key(KeyB, false);
        assert_eq!(p.read_selection().as_deref(), Some("左\t右"));
        paint(&mut p, 350., 250.);
        assert_eq!(p.read_selection().as_deref(), Some("左\t右"));
    }
    #[test]
    fn search_result_resolves_source_column_after_markup() {
        let mut p = sample("# 你好 **晚安** 你好", Format::Markdown);
        p.set_search_position(1, 13, "你好");
        assert_eq!(p.read_position(), (1, 7));
        assert_eq!(p.read_word().as_deref(), Some("你好"));
        p.read_key(KeyV, false);
        p.read_key(KeyE, false);
        assert_eq!(p.read_selection().as_deref(), Some("你好"));
    }

    #[test]
    fn page_scroll_follows_visible_text_inside_long_paragraph() {
        let mut p = sample(&"世界".repeat(400), Format::Text);
        paint(&mut p, 360., 200.);
        p.scroll(0., 325.);
        paint(&mut p, 360., 200.);
        assert!(p.read_position().1 > 20);
        p.read_key(KeyV, false);
        assert!(matches!(p.read_selection().as_deref(), Some("世" | "界")));
    }
    #[test]
    fn virtual_grid_selections_use_tsv_and_do_not_read_the_whole_table() {
        let file = tempfile::Builder::new()
            .suffix(".csv")
            .tempfile_in(crate::source::scratch().unwrap())
            .unwrap();
        let src = format!(
            "Id,Name\n{}",
            (1..=5000)
                .map(|i| format!("{i},第{i}章\n"))
                .collect::<String>()
        );
        std::fs::write(file.path(), src).unwrap();
        let mut p = Preview::new();
        let target = Target::file(file.path().to_owned());
        p.install(
            crate::source::load(&crate::source::Request {
                target,
                ..Default::default()
            })
            .unwrap(),
            true,
            0,
        );
        paint(&mut p, 370., 150.);
        p.read_key(KeyV, true);
        p.read_key(KeyJ, false);
        assert_eq!(p.read_selection().as_deref(), Some("1\t第1章\n2\t第2章"));
        p.read_key(KeyG, true);
        assert_eq!(p.read_position(), (5000, 1));
        assert!(p.read_selection().is_none());
    }
    #[test]
    fn blink_changes_caret_pixels_without_changing_selection() {
        let mut p = sample("Simple **text**", Format::Markdown);
        let mut fonts = TextSystem::default();
        let mut shot = |v: &mut Preview, visible: bool| {
            v.caret_visible = visible;
            let mut c = Canvas::new(&mut fonts, 1., Palette::new(false), None).unwrap();
            v.render(&mut c, rect(0., 0., 400., 140.)).unwrap();
            oxiview::headless::render_headless_scene(
                &c.paint,
                oxiview::PixelSize {
                    width: 400,
                    height: 140,
                },
            )
            .unwrap()
        };
        let off = shot(&mut p, false);
        assert_ne!(off, shot(&mut p, true));
        p.read_key(KeyV, false);
        p.read_key(KeyE, false);
        assert_ne!(off, shot(&mut p, false));
        assert_eq!(p.read_selection().as_deref(), Some("Simple"));
    }
    #[test]
    fn visual_at_end_returns_last_line() {
        let mut p = sample("first\nsecond\nthird", Format::Text);
        paint(&mut p, 300., 300.);
        p.end();
        paint(&mut p, 300., 300.);
        p.read_key(KeyV, true);
        assert_eq!(p.read_selection().as_deref(), Some("third"));
        p.read_key(KeyG, false);
        assert_eq!(p.read_selection().as_deref(), Some("first\nsecond\nthird"));
    }

    #[test]
    fn reverse_from_viewport_boundary_enters_the_preceding_tall_row() {
        let long = "文字".repeat(101);
        let mut p = sample(&format!("{long}\n\n{long}\n\n{long}"), Format::Markdown);
        for expected in [0, 1, 2, 1, 0] {
            if expected != p.active {
                let key = if expected > p.active { KeyJ } else { KeyK };
                p.read_key(key, false);
            }
            paint(&mut p, 500., 180.);
            assert_eq!(p.active, expected);
        }
    }
    #[test]
    fn cursor_survives_wrap_and_folds() {
        let mut p = sample(
            &format!("# One\n{}\n# Two\nbody", "很长的段落".repeat(80)),
            Format::Markdown,
        );
        paint(&mut p, 340., 165.);
        p.read_key(KeyJ, false);
        p.read_key(Digit4, true);
        paint(&mut p, 340., 165.);
        assert!(p.y > 100.);
        assert_eq!(p.read_position(), (2, 400));
        p.read_key(Digit0, false);
        paint(&mut p, 340., 165.);
        assert_eq!(p.read_position(), (2, 1));
        p.set_read_position(1, 1);
        p.fold(0);
        p.read_key(KeyJ, false);
        assert_eq!(p.read_position(), (3, 1));
        p.read_key(KeyK, false);
        assert_eq!(p.read_position(), (1, 1));
    }
}
