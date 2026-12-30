//! A flat, pre-order index of nested values. No visible closing rows are needed.
//! JSON and YAML stream directly into it. TOML keeps source spans in its syntax tree.
use std::collections::HashSet;

use crate::{Format, Kind, Lines, MAX_BYTES, MAX_ROWS, Row, Tone};

pub fn parse(format: Format, source: &str) -> Result<Vec<Row>, String> {
    let mut tree = Tree::default();
    match format {
        Format::Json => json(&mut tree, source)?,
        Format::Yaml => yaml(&mut tree, source)?,
        Format::Toml => {
            // Cap pathological dense arrays before allocating an entire TOML syntax tree.
            if source.matches(',').nth(MAX_ROWS).is_some() {
                return Err("TOML exceeds the tree preview limit. Showing source.".into());
            }
            let doc = toml_edit::Document::parse(source).map_err(|err| err.to_string())?;
            toml(&mut tree, source, &Lines::new(source), doc.as_item())?;
        }
        _ => return Err("Expected structured data".into()),
    }
    Ok(tree.rows)
}

struct Parent {
    start: usize,
    keys: Option<HashSet<String>>,
    count: usize,
}

#[derive(Default)]
struct Tree {
    rows: Vec<Row>,
    stack: Vec<Parent>,
    key: Option<(String, usize)>,
    path_bytes: usize,
}

fn quote(text: &str) -> String {
    serde_json::Value::String(text.into()).to_string()
}

fn key_segment(key: &str) -> (String, String) {
    if key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        (key.to_owned(), format!(".{key}"))
    } else {
        let quoted = quote(key);
        (quoted.clone(), format!("[{quoted}]"))
    }
}

impl Tree {
    fn needs_key(&self) -> bool {
        self.key.is_none() && self.stack.last().is_some_and(|p| p.keys.is_some())
    }

    fn push(&mut self, mut line: usize) -> Result<&mut Row, String> {
        if self.rows.len() >= MAX_ROWS || self.stack.len() > 64 {
            return Err("Tree exceeds 50,000 nodes or 64 levels. Showing source.".into());
        }
        let mut row = Row::new(line, Kind::Tree);
        row.depth = self.stack.len();
        let path = if let Some(parent) = self.stack.last_mut() {
            let prefix = self.rows[parent.start].path.as_deref().unwrap_or("$");
            let suffix = if let Some(keys) = &mut parent.keys {
                let Some((key, key_line)) = self.key.take() else {
                    return Err(format!("Complex key on line {line}. Showing source."));
                };
                line = key_line;
                let (label, suffix) = key_segment(&key);
                if !keys.insert(key) {
                    return Err(format!("Duplicate key on line {line}. Showing source."));
                }
                row.push(&label, Tone::Key);
                row.push(": ", Tone::Muted);
                suffix
            } else {
                let index = format!("[{}]", parent.count);
                row.push(&format!("{index}  "), Tone::Muted);
                index
            };
            parent.count += 1;
            format!("{prefix}{suffix}")
        } else {
            if !self.rows.is_empty() {
                return Err("Multiple documents. Showing source.".into());
            }
            row.push("$  ", Tone::Key);
            "$".into()
        };
        self.path_bytes += path.len();
        if self.path_bytes > 2 * MAX_BYTES {
            return Err("Tree paths exceed the preview limit. Showing source.".into());
        }
        row.line = line;
        row.path = Some(path);
        Ok(self.rows.push_mut(row))
    }

    fn start(&mut self, line: usize, object: bool) -> Result<(), String> {
        let start = self.rows.len();
        self.push(line)?;
        self.stack.push(Parent {
            start,
            keys: object.then(HashSet::new),
            count: 0,
        });
        Ok(())
    }

    fn end(&mut self) -> Result<(), String> {
        let parent = self.stack.pop().ok_or("Unexpected end of collection")?;
        let end = self.rows.len();
        let row = &mut self.rows[parent.start];
        let count = parent.count;
        let label = if parent.keys.is_some() {
            if count == 0 {
                "{}".to_owned()
            } else {
                format!("{{ {count} }}")
            }
        } else if count == 0 {
            "[]".to_owned()
        } else {
            format!("[ {count} ]")
        };
        row.push(&label, Tone::Muted);
        row.fold_end = (count > 0).then_some(end);
        Ok(())
    }
}

fn json(tree: &mut Tree, source: &str) -> Result<(), String> {
    use json_event_parser::{JsonEvent as Event, LowLevelJsonParser};
    let mut parser = LowLevelJsonParser::new();
    let mut input = source.as_bytes();
    let mut line = 1;
    loop {
        let next = parser.parse_next(input, true);
        let Some(event) = next.event else {
            return Ok(());
        };
        let (consumed, rest) = input.split_at(next.consumed_bytes);
        // A JSON token cannot contain literal newlines, only the preceding trivia can.
        line += consumed.iter().filter(|&&b| b == b'\n').count();
        input = rest;
        match event.map_err(|e| e.to_string())? {
            Event::StartObject => tree.start(line, true)?,
            Event::StartArray => tree.start(line, false)?,
            Event::EndObject | Event::EndArray => tree.end()?,
            Event::ObjectKey(name) => tree.key = Some((name.into_owned(), line)),
            Event::String(v) => tree.push(line)?.push(&quote(&v), Tone::String),
            Event::Number(n) => tree.push(line)?.push(&n, Tone::Number),
            Event::Boolean(b) => tree
                .push(line)?
                .push(if b { "true" } else { "false" }, Tone::Keyword),
            Event::Null => tree.push(line)?.push("null", Tone::Keyword),
        }
    }
}

fn yaml(tree: &mut Tree, source: &str) -> Result<(), String> {
    use yaml_rust2::{
        parser::{Event, Parser},
        scanner::TScalarStyle,
    };
    let mut parser = Parser::new_from_str(source);
    loop {
        let (event, marker) = parser.next_token().map_err(|e| e.to_string())?;
        let line = marker.line();
        match event {
            Event::MappingStart(_, _) => tree.start(line, true)?,
            Event::SequenceStart(_, _) => tree.start(line, false)?,
            Event::MappingEnd | Event::SequenceEnd => tree.end()?,
            Event::Scalar(text, style, _, tag) => {
                if tree.needs_key() {
                    tree.key = Some((text, line));
                    continue;
                }
                let row = tree.push(line)?;
                if let Some(tag) = tag {
                    row.push(&format!("{}{} ", tag.handle, tag.suffix), Tone::Muted);
                }
                if style == TScalarStyle::Plain && text.is_empty() {
                    row.push("null", Tone::Keyword);
                } else if style == TScalarStyle::Plain
                    && matches!(&*text, "true" | "false" | "null" | "~")
                {
                    row.push(&text, Tone::Keyword);
                } else if style == TScalarStyle::Plain && text.parse::<f64>().is_ok() {
                    row.push(&text, Tone::Number);
                } else {
                    row.push(&quote(&text), Tone::String);
                }
            }
            // Display the original source instead of expanding untrusted aliases.
            Event::Alias(_) => return Err(format!("YAML alias on line {line}. Showing source.")),
            Event::StreamEnd => return Ok(()),
            _ => {}
        }
    }
}

fn toml(
    tree: &mut Tree,
    source: &str,
    lines: &Lines,
    item: &toml_edit::Item,
) -> Result<(), String> {
    let span = item.span().unwrap_or(0..0);
    let line = lines.at(span.start);
    if let Some(table) = item.as_table_like() {
        tree.start(line, true)?;
        for (name, value) in table.iter() {
            let key_line = table
                .key(name)
                .and_then(|key| key.span())
                .or_else(|| value.span())
                .map_or(line, |s| lines.at(s.start));
            tree.key = Some((name.to_owned(), key_line));
            toml(tree, source, lines, value)?;
        }
        tree.end()
    } else if item.is_array_of_tables() || item.is_array() {
        tree.start(line, false)?;
        let mut index = 0;
        while let Some(value) = item.get(index) {
            toml(tree, source, lines, value)?;
            index += 1;
        }
        tree.end()
    } else {
        let row = tree.push(line)?;
        if let Some(text) = item.as_str() {
            row.push(&quote(text), Tone::String);
        } else {
            let tone = if item.is_bool() {
                Tone::Keyword
            } else if item.is_datetime() {
                Tone::Literal
            } else {
                Tone::Number
            };
            row.push(&source[span], tone);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{Format, Kind, Tone, parse};

    #[test]
    fn json_paths_escape_names_and_preserve_numbers_and_order() {
        let d = parse(
            Format::Json,
            "{\n  \"users\": [\n    {\"a.b\": 1.00e+01}\n  ],\n  \"app\": true\n}",
            "",
        );
        assert_eq!(d.warning, None);
        assert_eq!(d.rows.len(), 5);
        assert_eq!(d.rows[0].kind, Kind::Tree);
        assert_eq!(d.rows[0].path.as_deref(), Some("$"));
        assert_eq!(d.rows[0].fold_end, Some(5));
        assert_eq!(d.rows[1].line, 2);
        assert_eq!(d.rows[1].fold_end, Some(4));
        assert_eq!(d.rows[3].depth, 3);
        assert_eq!(d.rows[3].path.as_deref(), Some(r#"$.users[0]["a.b"]"#));
        assert_eq!(d.rows[3].text(), r#""a.b": 1.00e+01"#);
        assert_eq!(d.rows[3].fold_end, None);
        assert_eq!(d.rows[4].line, 5);
        assert_eq!(d.rows[4].spans.last().unwrap().tone, Tone::Keyword);
    }

    #[test]
    fn toml_handles_tables_arrays_datetimes_and_implicit_parents() {
        let d = parse(
            Format::Toml,
            "[app.window]\nsize = [100, 200]\n[[tasks]]\nday = 1979-05-27\nconfig = { x = 5 }",
            "",
        );
        assert_eq!(d.warning, None);
        let lookup = |path| {
            d.rows
                .iter()
                .find(|r| r.path.as_deref() == Some(path))
                .unwrap()
        };
        assert_eq!(lookup("$.app.window.size[1]").line, 2);
        assert_eq!(lookup("$.tasks[0].day").line, 4);
        assert_eq!(lookup("$.tasks[0].day").text(), "day: 1979-05-27");
        assert_eq!(lookup("$.tasks[0].config.x").text(), "x: 5");
    }

    #[test]
    fn yaml_sequence_paths_and_quoted_values() {
        let d = parse(
            Format::Yaml,
            "entries:\n  - key: true\n  - key: 'true'\n",
            "",
        );
        assert_eq!(d.warning, None);
        assert_eq!(d.rows[3].line, 2);
        assert_eq!(d.rows[3].text(), "key: true");
        assert_eq!(d.rows[5].text(), "key: \"true\"");
        assert_eq!(d.rows[5].path.as_deref(), Some("$.entries[1].key"));
    }

    #[test]
    fn parse_errors_preserve_source_with_warning() {
        for (format, source) in [
            (Format::Json, "{\"bad\": }"),
            (Format::Json, "[1,]"),
            (Format::Json, "1 true"),
            (Format::Yaml, "key: ["),
            (Format::Yaml, "value: &a [1]\ncopy: *a"),
            (Format::Toml, "key = 3\nkey = 4"),
        ] {
            let d = parse(format, source, "");
            assert!(d.warning.is_some(), "{source}");
            assert_eq!(d.rows[0].kind, Kind::Body);
            assert_eq!(d.rows[0].text(), source.lines().next().unwrap());
        }
    }

    #[test]
    fn deep_json_nesting_is_bounded() {
        let source = "[".repeat(5_000) + &"]".repeat(5_000);
        let d = parse(Format::Json, &source, "");
        assert!(d.warning.is_some());
        assert_eq!(d.rows[0].text(), source);
    }
}
