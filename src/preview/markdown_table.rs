//! A Markdown table shares column geometry, but its source rows scroll and fold
//! like ordinary paragraphs. Measure a bounded sample once, even on a jump.
use crate::canvas::*;
use oxiview::{
    Rect,
    text::{TextAlign, TextLayout, TextOverflow, TextStyle},
};
use peeknib_format::{Alignment, Row, TableRow};

pub(super) struct Columns {
    widths: Vec<f64>,
    padding: f64,
    zoom: f64,
    pub width: f64,
    compact: bool,
}

fn style(c: &Canvas, header: bool, zoom: f64, compact: bool) -> TextStyle {
    let mut style = font(
        (if compact {
            15.
        } else if header {
            13.
        } else {
            16.
        }) * zoom,
        if header { c.p.dim } else { c.p.ink },
        if header { 550 } else { 400 },
    );
    style.line_height = 1.48;
    style.tabular_nums = true;
    style
}

impl Columns {
    pub fn measure(
        c: &mut Canvas,
        rows: &[Row],
        table: &TableRow,
        available: f64,
        zoom: f64,
    ) -> Result<Self> {
        let n = table.alignments.len();
        if n == 0 {
            return Err(error("Markdown table has no columns"));
        }
        let padding = (13. * zoom).clamp(8., 18.);
        let min = (72. * zoom).max(2. * padding + 36. * zoom);
        let width = available.max(n as f64 * min);
        let compact = available < 480. || width > available;
        let mut widths = vec![min; n];
        // Bound shaping cost independently of the number of rows in the document.
        let sample = (256 / n).clamp(1, 48);
        for (offset, row) in rows[table.start..].iter().take(sample).enumerate() {
            let Some(t) = &row.table else { break };
            if t.start != table.start {
                break;
            }
            let base = style(c, offset == 0, zoom, compact);
            for (wanted, cell) in widths.iter_mut().zip(&t.cells) {
                if *wanted >= width || cell.is_empty() {
                    continue;
                }
                let bytes: usize = cell.iter().map(|s| s.text.len()).sum();
                let natural = if bytes > 512 {
                    width
                } else {
                    c.inline(cell, &base, None)?.size().width().ceil() + 2. * padding + 3.
                };
                *wanted = wanted.max(natural.min(width));
            }
            if t.last {
                break;
            }
        }
        // Short labels take their intrinsic width. Share the remaining space
        // between verbose columns so an outlier never squeezes its neighbors.
        let sum: f64 = widths.iter().sum();
        if sum <= width {
            for w in &mut widths {
                *w *= width / sum;
            }
        } else {
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_unstable_by(|&a, &b| widths[a].total_cmp(&widths[b]));
            let mut remaining = width;
            for (i, j) in order.into_iter().enumerate() {
                widths[j] = widths[j].min(remaining / (n - i) as f64);
                remaining -= widths[j];
            }
        }
        // Round cumulative boundaries, not individual widths. This keeps
        // one-point rules sharp at 1x without drifting past the right edge.
        let mut edge: f64 = 0.;
        for w in &mut widths {
            let left = edge;
            edge += *w;
            *w = edge.round() - left.round();
        }
        Ok(Self {
            widths,
            padding,
            zoom,
            width,
            compact,
        })
    }

    pub fn layout(&self, c: &mut Canvas, row: &TableRow, header: bool) -> Result<Cells> {
        let mut base = style(c, header, self.zoom, self.compact);
        // oxiview enables emergency word breaks in multiline ellipsis mode.
        // A byte-count upper bound leaves room for every grapheme plus a final newline.
        base.overflow = TextOverflow::Ellipsis;
        let mut layouts = Vec::with_capacity(self.widths.len());
        let mut height = base.font_size * base.line_height;
        for ((spans, align), width) in row
            .cells
            .iter()
            .zip(row.alignments.iter())
            .zip(&self.widths)
        {
            base.align = match align {
                Alignment::Left => TextAlign::Start,
                Alignment::Right => TextAlign::End,
                Alignment::Center => TextAlign::Center,
            };
            base.max_lines = Some(2 + spans.iter().map(|s| s.text.len()).sum::<usize>());
            let layout = c.inline(spans, &base, Some(width - 2. * self.padding))?;
            height = height.max(layout.size().height());
            layouts.push(layout);
        }
        let height = (height + if self.compact { 16. } else { 20. } * self.zoom).ceil();
        Ok(Cells {
            layouts,
            height,
            header,
            last: row.last,
        })
    }
}

pub(super) struct Cells {
    layouts: Vec<TextLayout>,
    height: f64,
    header: bool,
    last: bool,
}
impl Cells {
    pub fn glyph_count(&self) -> usize {
        self.layouts.iter().map(TextLayout::glyph_count).sum()
    }
    pub fn advance(&self) -> f64 {
        self.height + if self.last { 16. } else { 0. }
    }
    pub fn caret_rect(&self, columns: &Columns, byte: usize) -> Rect {
        let mut x = if columns.compact { columns.padding } else { 0. };
        let top = if columns.compact { 8. } else { 10. } * columns.zoom;
        let mut start = 0;
        for (layout, width) in self.layouts.iter().zip(&columns.widths) {
            let end = start + layout.source_text().len();
            if byte <= end {
                let [l, t, r, b] = super::cursor::caret(layout, byte - start).edges();
                return Rect::new(x + l, top + t, x + r, top + b);
            }
            x += width;
            start = end + 1;
        }
        rect(x, top, 6., 18.)
    }
    pub fn draw(
        &self,
        c: &mut Canvas,
        columns: &Columns,
        area: Rect,
        scroll: f64,
        query: &str,
        reader: (usize, &mut super::Reader),
    ) -> Result {
        let p = c.p;
        let w = columns.width;
        let h = self.height;
        let x = area.origin().x() - scroll.min((w - area.size().width()).max(0.));
        let y = area.origin().y();
        c.clip(area, |c| {
            if self.header && columns.compact {
                c.fill(rect(x, y, w, h), 0., p.tint)?;
                c.fill(rect(x, y, w, 1.), 0., p.line)?;
            }
            if !self.last || self.header || columns.compact {
                c.fill(rect(x, y + h - 1., w, 1.), 0., p.line)?;
            }
            let mut left = x;
            let mut start = 0;
            for (layout, &width) in self.layouts.iter().zip(&columns.widths) {
                let right = left + width;
                if right > area.origin().x() && left < area.edges()[2] {
                    if columns.compact {
                        c.fill(rect(left, y, 1., h), 0., p.line)?;
                    }
                    let origin = left + if columns.compact { columns.padding } else { 0. };
                    let top = y + if columns.compact { 8. } else { 10. } * columns.zoom;
                    c.clip(rect(left, y, width, h - 1.), |c| {
                        c.put_marked(layout, origin, top, query)?;
                        reader
                            .1
                            .paint(c, reader.0, start, oxiview::Point::new(origin, top), layout)
                    })?;
                }
                left = right;
                start += layout.source_text().len() + 1;
            }
            if columns.compact {
                c.fill(rect(x + w - 1., y, 1., h), 0., p.line)?
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxiview::text::TextSystem;
    use peeknib_format::{Format, parse};

    #[test]
    fn alignment_and_wrapping_stay_inside_the_cell() {
        let mut text = TextSystem::default();
        let mut c = Canvas::new(&mut text, 1., Palette::new(false), None).unwrap();
        let doc = parse(
            Format::Markdown,
            "|Left|Center|Right|\n|:---|:---:|---:|\n|X|X|X|\n||a<br>b|0123456789abcdef0123456789abcdef|",
            "md",
        );
        let table = |i: usize| doc.rows[i].table.as_deref().unwrap();
        let cols = Columns::measure(&mut c, &doc.rows, table(0), 360., 1.).unwrap();
        let short = cols.layout(&mut c, table(1), false).unwrap();
        for (col, layout) in short.layouts.iter().enumerate() {
            let [left, _, right, _] = layout.selection_rects(0..1)[0].edges();
            let remaining = cols.widths[col] - 2. * cols.padding - right;
            match col {
                0 => assert!(left.abs() < 1.),
                1 => assert!((left - remaining).abs() < 1.),
                _ => assert!(remaining.abs() < 1.),
            }
        }
        let tall = cols.layout(&mut c, table(2), false).unwrap();
        assert!(tall.layouts[0].source_text().is_empty());
        assert_eq!(tall.layouts[1].line_count(), 2);
        assert!(tall.layouts[2].line_count() > 1);
        assert!(!tall.layouts[2].selection_rects(31..32).is_empty());
        assert!(tall.height > short.height);
        for (layout, width) in tall.layouts.iter().zip(&cols.widths) {
            assert!(layout.size().height() + 16. <= tall.height);
            assert!(layout.size().width() <= width - 2. * cols.padding + 1.);
        }
    }
}
