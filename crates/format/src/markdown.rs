use crate::{Alignment, Kind, Lines, MAX_ROWS, MAX_SPANS, Row, TableRow, Tone, code::Lexer};
use pulldown_cmark::{Alignment as Align, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::sync::Arc;

const MAX_COLUMNS: usize = 256;
// Include empty cells inserted by CommonMark for short rows.
const MAX_CELLS: usize = 128 * 1024;

pub fn parse(source: &str) -> Result<Vec<Row>, String> {
    let lines = Lines::new(source);
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut md = Markdown::default();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        let line = lines.at(range.start);
        match event {
            Event::Start(tag) => md.start(line, tag)?,
            Event::End(tag) => md.end(tag),
            Event::Text(text) if md.code.is_some() => md.code_text(line, &text),
            Event::Text(text) => {
                let tone = md.styles.last().copied().unwrap_or(Tone::Normal);
                md.row(line).push(&text, tone);
            }
            Event::Code(text) => md.row(line).push(&text, Tone::Literal),
            Event::InlineHtml(html) if md.table.is_some() && is_break(&html) => {
                let tone = md.styles.last().copied().unwrap_or(Tone::Normal);
                md.row(line).push("\n", tone);
            }
            Event::InlineHtml(html) => md.row(line).push(&html, Tone::Muted),
            Event::Html(html) => {
                for (i, source) in html.lines().enumerate() {
                    md.row(line + i).push(source, Tone::Muted);
                    md.flush();
                }
            }
            Event::Rule => {
                md.flush();
                md.rows.push(Row::new(line, Kind::Rule));
            }
            Event::HardBreak | Event::SoftBreak if md.table.is_some() => {
                md.row(line).push("\n", Tone::Normal);
            }
            Event::HardBreak | Event::SoftBreak => md.flush(),
            Event::TaskListMarker(done) => {
                let row = md.row(line);
                if row.spans.last().is_some_and(|s| s.text == "•  ") {
                    row.spans.pop();
                }
                row.push(if done { "☑  " } else { "☐  " }, Tone::Key);
            }
            _ => {}
        }
        if md.rows.len() > MAX_ROWS || md.spans > MAX_SPANS || md.lists.len() + md.quotes > 64 {
            return Err("Markdown exceeds the preview limit. Showing source.".into());
        }
    }
    md.flush();
    md.finish_sections(0);
    Ok(md.rows)
}

fn is_break(html: &str) -> bool {
    html.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .is_some_and(|s| {
            s.trim_end()
                .trim_end_matches('/')
                .trim_end()
                .eq_ignore_ascii_case("br")
        })
}

#[derive(Default)]
struct Markdown {
    rows: Vec<Row>,
    spans: usize,
    current: Option<Row>,
    sections: Vec<(u8, usize)>,
    styles: Vec<Tone>,
    quotes: usize,
    lists: Vec<Option<u64>>,
    table: Option<(usize, Arc<[Alignment]>)>,
    cells: usize,
    code: Option<Lexer>,
    code_buffer: String,
}

impl Markdown {
    fn row(&mut self, line: usize) -> &mut Row {
        self.current.get_or_insert_with(|| {
            let kind = if self.quotes == 0 {
                Kind::Body
            } else {
                Kind::Quote
            };
            let mut row = Row::new(line, kind);
            row.depth = self.lists.len().saturating_sub(1) + self.quotes.saturating_sub(1);
            row
        })
    }

    fn flush(&mut self) {
        if let Some(row) = self.current.take() {
            self.spans += row.spans.len();
            self.rows.push(row);
        }
    }

    fn finish_sections(&mut self, next_level: u8) {
        while let Some(&(level, index)) = self.sections.last() {
            if level < next_level {
                break;
            }
            self.sections.pop();
            let end = self.rows.len();
            if end > index + 1 {
                self.rows[index].fold_end = Some(end);
            }
        }
    }

    fn start(&mut self, line: usize, tag: Tag<'_>) -> Result<(), String> {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                self.finish_sections(level as u8);
                self.sections.push((level as u8, self.rows.len()));
                self.row(line).kind = Kind::Heading(level as u8);
            }
            Tag::List(order) => {
                self.flush();
                self.lists.push(order);
            }
            Tag::Item => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.  ", *n - 1)
                    }
                    _ => "•  ".to_owned(),
                };
                self.row(line).push(&marker, Tone::Key);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quotes += 1;
            }
            Tag::CodeBlock(block) => {
                self.flush();
                let ext = match &block {
                    CodeBlockKind::Fenced(lang) => lang.split_whitespace().next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                self.code = Some(Lexer::new(ext));
            }
            Tag::Table(columns) => {
                self.flush();
                if columns.len() > MAX_COLUMNS {
                    return Err("Table exceeds 256 columns. Showing source.".into());
                }
                let alignments = columns
                    .into_iter()
                    .map(|align| match align {
                        Align::None | Align::Left => Alignment::Left,
                        Align::Center => Alignment::Center,
                        Align::Right => Alignment::Right,
                    })
                    .collect();
                self.table = Some((self.rows.len(), alignments));
            }
            Tag::TableHead | Tag::TableRow => {
                let (start, alignments) = self.table.clone().ok_or("Missing Markdown table")?;
                self.cells += alignments.len();
                if self.cells > MAX_CELLS {
                    return Err("Too many Markdown table cells. Showing source.".into());
                }
                if matches!(tag, Tag::TableHead) {
                    self.styles.push(Tone::Strong);
                }
                self.row(line).table = Some(Box::new(TableRow {
                    start,
                    cells: Vec::with_capacity(alignments.len()),
                    alignments,
                    last: false,
                }));
            }
            Tag::Emphasis => self.styles.push(Tone::Emphasis),
            Tag::Strong => self.styles.push(Tone::Strong),
            Tag::Strikethrough => self.styles.push(Tone::Muted),
            Tag::Link { .. } => self.styles.push(Tone::Link),
            Tag::Image { .. } => {
                // Never dereference paths or URLs in embedded images.
                self.styles.push(Tone::Link);
                self.row(line).push("▧  ", Tone::Muted);
            }
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => {
                self.styles.pop();
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quotes -= 1;
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::CodeBlock => {
                self.flush_code();
                self.code = None;
            }
            TagEnd::TableCell => {
                // Use the same inline style handling as paragraphs, then move
                // the complete cell (including empty cells) into its own column.
                if let Some(row) = &mut self.current
                    && let Some(table) = &mut row.table
                {
                    self.spans += row.spans.len();
                    table.cells.push(std::mem::take(&mut row.spans));
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if tag == TagEnd::TableHead {
                    self.styles.pop();
                }
                self.flush();
            }
            TagEnd::Table => {
                if let Some(table) = self.rows.last_mut().and_then(|row| row.table.as_mut()) {
                    table.last = true;
                }
                self.table = None;
            }
            TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item => self.flush(),
            _ => {}
        }
    }

    // Pulldown can split a code line into more than one text event, e.g. at a tab.
    fn code_text(&mut self, line: usize, text: &str) {
        for (i, chunk) in text.split_inclusive('\n').enumerate() {
            self.row(line + i);
            self.code_buffer
                .push_str(chunk.trim_end_matches(['\r', '\n']));
            if chunk.ends_with('\n') {
                self.flush_code();
                if self.spans > MAX_SPANS {
                    break;
                }
            }
        }
    }

    fn flush_code(&mut self) {
        if let (Some(code), Some(row)) = (&mut self.code, self.current.take()) {
            let mut highlighted = code.line(row.line, &self.code_buffer);
            highlighted.depth = row.depth;
            self.spans += highlighted.spans.len();
            self.rows.push(highlighted);
        }
        self.code_buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_and_nested_sections_keep_source_offsets() {
        let src = "# 第一章\n\n> 引用 **强调** 和 [链接](https://example.org)\n\n## 标题\n\n- apple\n  - pear\n\n# 新章";
        let rows = parse(src).unwrap();
        assert_eq!(rows[0].fold_end, Some(5));
        assert_eq!(rows[1].kind, Kind::Quote);
        assert_eq!(rows[1].line, 3);
        assert_eq!(rows[1].spans[1].tone, Tone::Strong);
        assert_eq!(rows[1].spans[3].tone, Tone::Link);
        assert_eq!(rows[2].fold_end, Some(5));
        assert_eq!(rows[4].depth, 1);
        assert_eq!(rows[5].text(), "新章");
        assert_eq!(rows[5].fold_end, None);
    }

    #[test]
    fn code_blocks_preserve_indentation_blank_lines_and_line_numbers() {
        let rows =
            parse("3. test\r\n\r\n```rs\r\nfn hi() {\r\n\r\n  hello();\r\n}\r\n```").unwrap();
        assert_eq!(rows[0].text(), "3.  test");
        assert_eq!(rows[1].kind, Kind::Code);
        assert_eq!(rows[1].spans[0].tone, Tone::Keyword);
        assert_eq!(rows[2].text(), "");
        assert_eq!(rows[3].line, 6);
        assert_eq!(rows[3].text(), "  hello();");
    }

    #[test]
    fn tasks_tables_and_rules() {
        let rows = parse("- [x] done\n- [ ] todo\n\n---\n\n|a|b|\n|-|-|\n|3|4|").unwrap();
        assert_eq!(rows[0].text(), "☑  done");
        assert_eq!(rows[1].text(), "☐  todo");
        assert_eq!(rows[2].kind, Kind::Rule);
        let header = rows[3].table.as_ref().unwrap();
        assert_eq!(header.start, 3);
        assert_eq!(header.cells[0][0].tone, Tone::Strong);
        assert!(!header.last);
        assert_eq!(rows[4].text(), "3\t4");
        assert!(rows[4].table.as_ref().unwrap().last);
    }

    #[test]
    fn table_preserves_styled_cells_alignment_and_explicit_breaks() {
        let source = r#"# Summary

| 名称 | 类型 | 说明 |
| :--- | :---: | ---: |
| A\|B | `foo\|bar` | **bold**<br>next |
|      | *second* | [link](https://example.org)<BR />尾<br/>end |
| last |

After"#;
        let rows = parse(source).unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].fold_end, Some(6));
        let header = rows[1].table.as_deref().unwrap();
        assert_eq!(
            &*header.alignments,
            &[Alignment::Left, Alignment::Center, Alignment::Right]
        );
        assert_eq!(rows[1].text(), "名称\t类型\t说明");
        for (i, row) in rows[1..5].iter().enumerate() {
            let table = row.table.as_deref().unwrap();
            assert!(row.spans.is_empty());
            assert_eq!(row.line, [3, 5, 6, 7][i]);
            assert_eq!(table.start, 1);
            assert_eq!(table.cells.len(), 3);
            assert!(Arc::ptr_eq(&header.alignments, &table.alignments));
            assert_eq!(table.last, i == 3);
        }
        assert_eq!(rows[2].text(), "A|B\tfoo|bar\tbold\nnext");
        let first = rows[2].table.as_deref().unwrap();
        assert_eq!(first.cells[1][0].tone, Tone::Literal);
        assert_eq!(first.cells[2][0].tone, Tone::Strong);
        assert_eq!(rows[3].text(), "\tsecond\tlink\n尾\nend");
        let second = rows[3].table.as_deref().unwrap();
        assert!(second.cells[0].is_empty());
        assert_eq!(second.cells[1][0].tone, Tone::Emphasis);
        assert_eq!(second.cells[2][0].tone, Tone::Link);
        assert_eq!(rows[4].text(), "last\t\t");
        assert_eq!(rows[5].text(), "After");
        assert!(rows[5].table.is_none());
    }

    #[test]
    fn quoted_and_header_only_tables_keep_separate_indices() {
        let rows = parse("> | a | b |\n> |---|---|\n\n| c | d |\n|---|---|\n| e | f |").unwrap();
        assert_eq!(rows[0].kind, Kind::Quote);
        assert!(rows[0].table.as_ref().unwrap().last);
        assert_eq!(rows[1].kind, Kind::Body);
        assert_eq!(rows[1].table.as_ref().unwrap().start, 1);
        assert_eq!(rows[2].table.as_ref().unwrap().start, 1);
    }

    #[test]
    fn very_wide_tables_and_excessive_padding_fall_back_to_source() {
        let header = |count| format!("|{}\n|{}\n", "a|".repeat(count), "--|".repeat(count));
        assert!(parse(&header(MAX_COLUMNS + 1)).is_err());
        let sparse = header(MAX_COLUMNS) + &"|x|\n".repeat(MAX_CELLS / MAX_COLUMNS);
        assert!(parse(&sparse).is_err());
    }
}
