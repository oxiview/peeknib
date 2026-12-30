//! A lexical preview for common C-like languages and scripting languages.
//! Keep source text exact and ignore braces inside comments and strings.
use crate::{Kind, MAX_SPANS, Row, Tone};

pub fn parse(source: &str, extension: &str) -> Result<Vec<Row>, String> {
    let mut lexer = Lexer::new(extension);
    let mut rows: Vec<Row> = Vec::new();
    let mut openings = Vec::new();
    let mut spans = 0;
    for (i, line) in source.lines().enumerate() {
        let row = lexer.line(i + 1, line);
        spans += row.spans.len();
        if spans > MAX_SPANS {
            return Err("Too many syntax tokens. Showing source.".into());
        }
        for span in &row.spans {
            if span.tone != Tone::Normal {
                continue;
            }
            for brace in span.text.bytes() {
                match brace {
                    b'{' | b'[' if openings.len() >= 4096 => {
                        return Err("Excessive code nesting. Showing source.".into());
                    }
                    b'{' | b'[' => openings.push(i),
                    b'}' | b']' => {
                        if let Some(start) = openings.pop()
                            && start < i
                        {
                            rows[start].fold_end = Some(i + 1);
                        }
                    }
                    _ => {}
                }
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

pub struct Lexer {
    hash_comments: bool,
    python: bool,
    rust: bool,
    until: Option<&'static str>,
}

impl Lexer {
    pub fn new(extension: &str) -> Self {
        let ext = extension.trim_start_matches('.').to_ascii_lowercase();
        let python = matches!(&*ext, "py" | "pyi" | "python");
        Self {
            hash_comments: python
                || matches!(
                    &*ext,
                    "rb" | "ruby" | "sh" | "zsh" | "bash" | "toml" | "yaml" | "yml" | "r"
                ),
            python,
            rust: matches!(&*ext, "rs" | "rust"),
            until: None,
        }
    }

    pub fn line(&mut self, number: usize, mut text: &str) -> Row {
        let mut row = Row::new(number, Kind::Code);
        while !text.is_empty() {
            let (len, tone) = self.token(text);
            let (token, tail) = text.split_at(len);
            row.push(token, tone);
            text = tail;
        }
        row
    }

    fn token(&mut self, text: &str) -> (usize, Tone) {
        let first = text.as_bytes()[0];
        if let Some(end) = self.until {
            return self.delimited(text, 0, end);
        }
        if (self.hash_comments && first == b'#') || (!self.hash_comments && text.starts_with("//"))
        {
            return (text.len(), Tone::Comment);
        }
        if !self.hash_comments && text.starts_with("/*") {
            return self.delimited(text, 2, "*/");
        }
        if self.python && text.starts_with("\"\"\"") {
            return self.delimited(text, 3, "\"\"\"");
        }
        if self.python && text.starts_with("'''") {
            return self.delimited(text, 3, "'''");
        }
        if first == b'`' {
            return self.delimited(text, 1, "`");
        }
        if first == b'\''
            && self.rust
            && !text[1..].starts_with('\\')
            && text.chars().nth(2) != Some('\'')
        {
            // Rust lifetimes such as 'a and 'static are not string literals.
            return (1, Tone::Normal);
        }
        if matches!(first, b'\'' | b'"') {
            let mut escaped = false;
            for (i, ch) in text.bytes().enumerate().skip(1) {
                if ch == first && !escaped {
                    return (i + 1, Tone::String);
                }
                escaped = !escaped && ch == b'\\';
            }
            return (text.len(), Tone::String);
        }
        if first.is_ascii_digit() {
            let len = text
                .bytes()
                .take_while(|&ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'_'))
                .count();
            return (len, Tone::Number);
        }
        if first.is_ascii_alphabetic() || first == b'_' {
            let len = text
                .bytes()
                .take_while(|&ch| ch.is_ascii_alphanumeric() || ch == b'_')
                .count();
            let tone = match &text[..len] {
                "as" | "async" | "await" | "break" | "case" | "catch" | "class" | "const"
                | "continue" | "def" | "default" | "defer" | "do" | "dyn" | "elif" | "else"
                | "enum" | "except" | "export" | "extends" | "false" | "False" | "finally"
                | "fn" | "for" | "from" | "func" | "function" | "go" | "if" | "impl" | "import"
                | "in" | "interface" | "is" | "let" | "loop" | "match" | "mod" | "mut" | "new"
                | "nil" | "None" | "null" | "package" | "pass" | "priv" | "pub" | "public"
                | "private" | "raise" | "range" | "ref" | "return" | "self" | "static"
                | "struct" | "super" | "switch" | "this" | "throw" | "trait" | "true" | "True"
                | "try" | "type" | "unsafe" | "use" | "var" | "void" | "where" | "while"
                | "with" | "yield" => Tone::Keyword,
                _ if text[len..].starts_with(['(', '!']) => Tone::Key,
                _ => Tone::Normal,
            };
            return (len, tone);
        }
        (text.chars().next().map_or(0, char::len_utf8), Tone::Normal)
    }

    fn delimited(&mut self, text: &str, skip: usize, end: &'static str) -> (usize, Tone) {
        let tone = if end == "*/" {
            Tone::Comment
        } else {
            Tone::String
        };
        if let Some(pos) = text[skip..].find(end) {
            self.until = None;
            (skip + pos + end.len(), tone)
        } else {
            self.until = Some(end);
            (text.len(), tone)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braces_in_comments_and_literals_do_not_close_functions() {
        let src = "fn 福<'a>() {\n  /* }\n    */ let s = \"}\"; // }\n}";
        let rows = parse(src, "rs").unwrap();
        assert_eq!(rows[0].fold_end, Some(4));
        assert_eq!(rows[0].spans[0].tone, Tone::Keyword);
        assert_eq!(rows[2].spans[0].tone, Tone::Comment);
        assert_eq!(
            rows.iter().map(Row::text).collect::<Vec<_>>().join("\n"),
            src
        );
    }

    #[test]
    fn python_comments_differ_from_integer_division() {
        let rows = parse("value = 3 // 2 # result", "py").unwrap();
        assert_eq!(rows[0].spans.last().unwrap().text, "# result");
        assert_eq!(rows[0].spans.last().unwrap().tone, Tone::Comment);
    }
}
