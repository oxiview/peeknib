//! Source-anchored rows shared by the native renderer and text-only consumers.

mod code;
mod markdown;
mod tree;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Code,
    Diff,
    Text,
    Json,
    Yaml,
    Toml,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub rows: Vec<Row>,
    /// A parse error or limit that triggered a plain source preview.
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// One-based source line, independent of wrapping and folding.
    pub line: usize,
    pub kind: Kind,
    pub spans: Vec<Span>,
    /// Markdown tables store inline text in cells instead of `spans`.
    pub table: Option<Box<TableRow>>,
    pub depth: usize,
    /// A JSONPath-style access path to this value.
    pub path: Option<String>,
    /// Exclusive end of this subtree in the unfiltered row vector.
    pub fold_end: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRow {
    /// Absolute row index of this table's header in the original document.
    pub start: usize,
    pub cells: Vec<Vec<Span>>,
    pub alignments: Arc<[Alignment]>,
    pub last: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Heading(u8),
    Body,
    Quote,
    Code,
    Added,
    Removed,
    Hunk,
    Rule,
    Tree,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Strong,
    Emphasis,
    Link,
    Literal,
    Comment,
    Keyword,
    Number,
    String,
    Key,
    Muted,
}

impl Row {
    pub fn new(line: usize, kind: Kind) -> Self {
        Self {
            line,
            kind,
            spans: Vec::new(),
            table: None,
            depth: 0,
            path: None,
            fold_end: None,
        }
    }

    pub fn text(&self) -> String {
        if let Some(table) = &self.table {
            let mut text = String::new();
            for (i, cell) in table.cells.iter().enumerate() {
                if i != 0 {
                    text.push('\t');
                }
                text.extend(cell.iter().map(|span| span.text.as_str()));
            }
            return text;
        }
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }

    fn push(&mut self, text: &str, tone: Tone) {
        if text.is_empty() {
            return;
        }
        // Avoid allocating a span for every individual token on minified lines.
        let full = self.spans.len() >= 512;
        if let Some(last) = self.spans.last_mut()
            && (last.tone == tone || full)
        {
            last.text.push_str(text);
        } else {
            self.spans.push(Span {
                text: text.to_owned(),
                tone,
            });
        }
    }
}

struct Lines(Vec<usize>);

impl Lines {
    fn new(source: &str) -> Self {
        Self(source.match_indices('\n').map(|(i, _)| i).collect())
    }

    fn at(&self, offset: usize) -> usize {
        1 + self.0.partition_point(|&end| end < offset)
    }
}

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 50_000;
// A dense sequence of tiny colored tokens can cost much more than the source.
const MAX_SPANS: usize = 256 * 1024;

/// Parse a bounded in-memory input. Larger files should use the virtual line reader.
pub fn parse(format: Format, source: &str, extension: &str) -> Document {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if source.len() > MAX_BYTES || source.lines().nth(MAX_ROWS).is_some() {
        return Document {
            rows: plain(&source[..source.floor_char_boundary(MAX_BYTES)]),
            warning: Some("Showing the first 4 MiB or 50,000 lines as text".into()),
        };
    }
    let rows = match format {
        Format::Text => Ok(plain(source)),
        Format::Diff => Ok(diff(source)),
        Format::Code => code::parse(source, extension),
        Format::Markdown => markdown::parse(source),
        Format::Json | Format::Yaml | Format::Toml => tree::parse(format, source),
    };
    match rows {
        Ok(rows) => Document {
            rows,
            warning: None,
        },
        Err(warning) => Document {
            rows: plain(source),
            warning: Some(warning.chars().take(240).collect()),
        },
    }
}

fn plain(source: &str) -> Vec<Row> {
    source
        .lines()
        .take(MAX_ROWS)
        .enumerate()
        .map(|(i, line)| {
            let mut row = Row::new(i + 1, Kind::Body);
            row.push(line, Tone::Normal);
            row
        })
        .collect()
}

fn diff(source: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut hunk: Option<usize> = None;
    for (i, line) in source.lines().enumerate() {
        let new_file = line.starts_with("diff ");
        let header = line.starts_with("@@");
        if (new_file || header)
            && let Some(start) = hunk.take()
            && i > start + 1
        {
            rows[start].fold_end = Some(i);
        }
        let kind = if header {
            hunk = Some(i);
            Kind::Hunk
        } else if new_file
            || line.starts_with("index ")
            || (hunk.is_none() && (line.starts_with("+++ ") || line.starts_with("--- ")))
        {
            Kind::Hunk
        } else if line.starts_with('+') {
            Kind::Added
        } else if line.starts_with('-') {
            Kind::Removed
        } else {
            Kind::Code
        };
        let mut row = Row::new(i + 1, kind);
        row.push(line, Tone::Normal);
        rows.push(row);
    }
    if let Some(start) = hunk
        && rows.len() > start + 1
    {
        rows[start].fold_end = Some(rows.len());
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_distinguishes_files_from_edits() {
        let d = parse(
            Format::Diff,
            "--- a\n+++ b\n@@ -1 +1 @@\n--- content\n+++ new\n@@ -3 +3 @@\n x",
            "",
        );
        assert_eq!(d.rows[1].kind, Kind::Hunk);
        assert_eq!(d.rows[2].fold_end, Some(5));
        assert_eq!(d.rows[3].kind, Kind::Removed);
        assert_eq!(d.rows[4].kind, Kind::Added);
        assert_eq!(d.rows[5].fold_end, Some(7));
    }

    #[test]
    fn text_keeps_empty_lines_and_handles_bom_and_crlf() {
        let doc = parse(Format::Text, "\u{feff}第一\r\n\r\n末尾\r\n", "");
        assert_eq!(
            doc.rows.iter().map(Row::text).collect::<Vec<_>>(),
            ["第一", "", "末尾"]
        );
        assert_eq!(doc.rows[2].line, 3);
    }

    #[test]
    fn excessive_nesting_keeps_the_original_source_visible() {
        let source = "{".repeat(5000);
        let doc = parse(Format::Code, &source, "rs");
        assert!(doc.warning.is_some());
        assert_eq!(doc.rows[0].text(), source);
    }

    #[test]
    fn overly_large_input_is_cut_at_a_character_boundary() {
        let source = "一".repeat(MAX_BYTES / 3 + 1);
        let doc = parse(Format::Text, &source, "");
        assert!(doc.warning.is_some());
        assert!(doc.rows[0].text().len() <= MAX_BYTES);
    }
}
