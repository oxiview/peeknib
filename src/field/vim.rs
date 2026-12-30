//! Vim commands work against the same UTF-8 model and undo history as the IME.
use super::*;
use oxiview::text::Editor;
use std::{ops::Range, time::Duration};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

#[derive(Default)]
pub(super) struct Vim {
    mode: VimMode,
    disabled: bool,
    inserting: Option<(Command, usize, u64)>,
    last: Option<(Command, String)>,
    // Map a completed insert command to the document state before its first
    // edit. Text and undo deltas stay in oxiview, including IME composition.
    undo_start: std::collections::HashMap<u64, u64>,
    redo_end: std::collections::HashMap<u64, u64>,
    pending: Pending,
    visual: Option<(usize, usize)>, // inclusive anchor and current grapheme
    preferred_column: Option<usize>,
    register: String,
    register_changed: bool,
    linewise: bool,
    pub(super) clipboard: Option<String>,
}

#[derive(Default)]
struct Pending {
    count: usize,
    op: Option<(char, usize)>,
    prefix: Option<char>,
}

fn next(text: &str, at: usize) -> usize {
    text[at..]
        .graphemes(true)
        .next()
        .map_or(at, |g| at + g.len())
}

fn prev(text: &str, at: usize) -> usize {
    text[..at]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

fn class(g: &str, big: bool) -> u8 {
    let Some(ch) = g.chars().next() else { return 0 };
    if ch.is_whitespace() {
        0
    } else if big {
        1
    } else if matches!(ch,'\u{3400}'..='\u{9fff}'|'\u{F900}'..='\u{FAFF}'|'\u{20000}'..='\u{323af}')
    {
        2
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        3
    }
}

// Byte positions are always grapheme boundaries. The end sentinel lets
// callers distinguish exhausting this row from landing on its final word.
pub(crate) fn word_motion(text: &str, at: usize, motion: char, count: usize) -> usize {
    let mut at = text.floor_char_boundary(at.min(text.len()));
    let big = motion.is_ascii_uppercase();
    for _ in 0..count.max(1) {
        let before = at;
        match motion.to_ascii_lowercase() {
            'w' => {
                let mut chars = text[at..].grapheme_indices(true);
                let Some((_, g)) = chars.next() else { break };
                let initial = class(g, big);
                let mut gap = false;
                let offset = chars.find_map(|(offset, g)| {
                    let c = class(g, big);
                    if c == 0 {
                        gap = true;
                        None
                    } else {
                        (gap || c != initial).then_some(offset)
                    }
                });
                at = offset.map_or(text.len(), |i| at + i);
            }
            'e' => {
                let start = next(text, at);
                let mut chars = text[start..]
                    .grapheme_indices(true)
                    .skip_while(|(_, g)| class(g, big) == 0);
                let Some((i, g)) = chars.next() else {
                    return text.len();
                };
                let initial = class(g, big);
                at = start
                    + chars
                        .take_while(|(_, g)| class(g, big) == initial)
                        .last()
                        .map_or(i, |(n, _)| n);
            }
            'b' => {
                let mut chars = text[..at]
                    .grapheme_indices(true)
                    .rev()
                    .skip_while(|(_, g)| class(g, big) == 0);
                let Some((i, g)) = chars.next() else { return 0 };
                let initial = class(g, big);
                at = chars
                    .take_while(|(_, g)| class(g, big) == initial)
                    .last()
                    .map_or(i, |(n, _)| n);
            }
            _ => break,
        }
        if at == before {
            break;
        }
    }
    at
}

fn beginning(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}
fn end(text: &str, at: usize) -> usize {
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    if text.as_bytes().get(end.wrapping_sub(1)) == Some(&b'\r') && end < text.len() {
        end - 1
    } else {
        end
    }
}
fn first_nonblank(text: &str, start: usize) -> usize {
    let line = &text[start..end(text, start)];
    start + line.len() - line.trim_start().len()
}
fn normal_offset(text: &str, at: usize) -> usize {
    let at = text.floor_char_boundary(at.min(text.len()));
    let start = beginning(text, at);
    let eol = end(text, at);
    if at >= eol && start < eol {
        prev(text, eol)
    } else {
        at
    }
}

impl Field {
    /// Import the app's unnamed register without publishing another yank.
    /// The reader may omit the line terminator, unlike Vim's linewise register.
    pub fn set_register(&mut self, mut text: String, linewise: bool) {
        if linewise {
            if text.contains("\r\n") {
                text = text.replace("\r\n", "\n")
            }
            if !text.ends_with('\n') {
                text.push('\n')
            }
            if self.field.editor().borrow().source().contains("\r\n") {
                text = text.replace('\n', "\r\n")
            }
        }
        self.vim.register = text;
        self.vim.linewise = linewise;
        self.vim.register_changed = false;
    }

    /// Consume only the notification. Repeated p/P and the native clipboard
    /// request are independent of the shared register update.
    pub fn take_yank(&mut self) -> Option<(String, bool)> {
        std::mem::take(&mut self.vim.register_changed)
            .then(|| (self.vim.register.clone(), self.vim.linewise))
    }

    pub fn vim_mode(&self) -> VimMode {
        if self.writing() {
            self.vim.mode
        } else {
            VimMode::Insert
        }
    }
    pub fn set_vim(&mut self, enabled: bool) -> Result {
        if self.writing() && !self.marked() {
            self.vim.cancel_pending();
            self.vim.inserting = None;
            self.vim.disabled = !enabled;
            self.vim.mode = if enabled {
                VimMode::Normal
            } else {
                VimMode::Insert
            };
            self.field
                .editor()
                .borrow_mut()
                .rebase_input()
                .map_err(error)?;
        }
        Ok(())
    }

    pub fn enter_insert(&mut self) -> Result {
        if self.writing()
            && !self.field.is_read_only()
            && !self.marked()
            && self.vim.mode != VimMode::Insert
        {
            let model = self.field.editor();
            let mut editor = model.borrow_mut();
            let start = editor.selection().range().start;
            self.vim.cancel_pending();
            self.vim.mode = VimMode::Insert;
            self.vim.inserting = Some((
                Command {
                    op: None,
                    prefix: None,
                    key: 'i',
                    count: 1,
                },
                start,
                editor.document_state(),
            ));
            editor.rebase_input().map_err(error)?;
        }
        Ok(())
    }

    pub fn normal(&mut self) -> Result {
        if self.writing() && !self.vim.disabled && !self.marked() {
            self.vim.normal(&mut self.field.editor().borrow_mut())?;
            self.tree.refresh_editor(self.id)?;
        }
        Ok(())
    }

    pub fn set_position(&mut self, line: usize, column: usize) -> Result {
        if self.marked() {
            return Ok(());
        }
        let model = self.field.editor();
        let mut editor = model.borrow_mut();
        let text = editor.source();
        let start = line_start(text, line);
        let stop = end(text, start);
        let at = text[start..stop]
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(stop, |(i, _)| start + i);
        let pos = if at == stop {
            at
        } else {
            text[start..stop]
                .grapheme_indices(true)
                .take_while(|(i, _)| start + i <= at)
                .last()
                .map_or(start, |(i, _)| start + i)
        };
        self.vim.cancel_pending();
        editor.set_selection(Selection::caret(pos)).map_err(error)?;
        drop(editor);
        self.tree.refresh_editor(self.id)?;
        Ok(())
    }

    pub fn position(&self) -> (usize, usize) {
        let model = self.field.editor();
        let editor = model.borrow();
        let text = editor.source();
        let pos = self.vim.cursor(&editor);
        (
            line_at(text, pos),
            text[beginning(text, pos)..pos].chars().count() + 1,
        )
    }

    pub(super) fn vim_history(&mut self, event: &WindowEvent) -> Result<bool> {
        if !self.writing() || self.vim.disabled || self.marked() || self.field.is_read_only() {
            return Ok(false);
        }
        let redo = match event {
            WindowEvent::EditAction {
                action: EditAction::Undo,
                ..
            } => false,
            WindowEvent::EditAction {
                action: EditAction::Redo,
                ..
            } => true,
            WindowEvent::Key {
                code: KeyCode::KeyZ,
                modifiers: m,
                pressed: true,
                ..
            } if m.meta || m.control => m.shift,
            _ => return Ok(false),
        };
        let model = self.field.editor();
        self.vim.history(&mut model.borrow_mut(), redo, 1)?;
        self.tree.refresh_editor(self.id)?;
        Ok(true)
    }
    pub(super) fn draw_vim_cursor(&mut self, scene: &mut PaintedScene, size: Size) -> Result {
        use oxiview::window::{Brush, NodeKind, Primitive};
        use oxiview::{CornerRadii, luminous::with_alpha};
        if self.vim_mode() != VimMode::Normal {
            return Ok(());
        }
        let Some(state) = self.tree.focused_editor_state(size)? else {
            return Ok(());
        };
        if !state.selection.is_empty() {
            return Ok(());
        }
        let at = state.selection.active.offset;
        let cursor = state
            .first_rect(at..next(&state.text, at))
            .map_or(state.caret, |(_, r)| r);
        let [l, t, r, b] = cursor.edges();
        let [x, y, right, bottom] = state.viewport.edges();
        let width = if r - l < 2. {
            0.52 * self.typography.font_size
        } else {
            r - l
        };
        let pad = (b - t - self.typography.font_size * 1.25).max(0.) / 2.;
        let (l, t, r, b) = (
            l.max(x),
            (t + pad).max(y),
            (l + width).min(right),
            (b - pad).min(bottom),
        );
        if l < r && t < b {
            let fill = Primitive::Fill(
                Rect::new(l, t, r, b),
                CornerRadii::uniform(1.5),
                Brush::Solid(with_alpha(self.typography.color, 0.30)),
            );
            let parent = Some(scene.root);
            scene
                .scene
                .insert(
                    parent,
                    scene.scene.children(parent).map_err(error)?.len(),
                    NodeKind::Draw(fill),
                )
                .map_err(error)?;
        }
        Ok(())
    }
    pub fn vim_key(
        &mut self,
        code: KeyCode,
        m: KeyModifiers,
        now: Duration,
        size: Size,
    ) -> Result<bool> {
        if !self.writing() || self.vim.disabled || self.marked() || m.meta || m.alt {
            return Ok(false);
        }
        if code == KeyCode::Escape
            || m.control && matches!(code, KeyCode::BracketLeft | KeyCode::KeyC)
        {
            self.normal()?;
            return Ok(true);
        }
        if self.vim.mode == VimMode::Insert {
            return Ok(false);
        }
        let Some((ch, factor)) = key(code, m) else {
            return Ok(false);
        };
        let page = self.area.map_or(size.height(), |a| a.size().height());
        let step = if factor == 0. {
            1
        } else {
            ((page * factor) / (self.typography.font_size * self.typography.line_height))
                .floor()
                .max(1.) as usize
        };
        let read_only = self.field.is_read_only();
        self.vim.key(
            &mut self.field.editor().borrow_mut(),
            ch,
            step,
            read_only,
            now,
        )?;
        self.tree.refresh_editor(self.id)?;
        self.center(size)?;
        Ok(true)
    }
}

fn key(code: KeyCode, m: KeyModifiers) -> Option<(char, f64)> {
    use KeyCode::*;
    if m.control {
        return match code {
            KeyR => Some(('\u{12}', 0.)),
            KeyD => Some(('j', 0.5)),
            KeyU => Some(('k', 0.5)),
            KeyF => Some(('j', 1.)),
            KeyB => Some(('k', 1.)),
            KeyE => Some(('j', 0.)),
            KeyY => Some(('k', 0.)),
            _ => None,
        };
    }
    let ch = match code {
        ArrowLeft | Backspace => 'h',
        ArrowRight => 'l',
        ArrowUp => 'k',
        ArrowDown => 'j',
        Home => '0',
        End => '$',
        Delete => 'x',
        Enter => '+',
        Insert => 'i',
        Space => ' ',
        PageDown => return Some(('j', 1.)),
        PageUp => return Some(('k', 1.)),
        _ => {
            let LogicalKey::Character(s) = code.us_logical_key() else {
                return None;
            };
            let c = s.chars().next()?;
            if m.shift {
                match c {
                    '4' => '$',
                    '5' => '%',
                    '6' => '^',
                    '7' => '&',
                    '8' => '*',
                    '9' => '(',
                    '0' => ')',
                    '1' => '!',
                    '2' => '@',
                    '3' => '#',
                    '-' => '_',
                    '=' => '+',
                    '[' => '{',
                    ']' => '}',
                    '\\' => '|',
                    '/' => '?',
                    ';' => ':',
                    ',' => '<',
                    '.' => '>',
                    '\'' => '"',
                    '`' => '~',
                    _ => c.to_ascii_uppercase(),
                }
            } else {
                c
            }
        }
    };
    Some((ch, 0.))
}

#[derive(Clone, Copy)]
struct Command {
    op: Option<char>,
    prefix: Option<char>,
    key: char,
    count: usize,
}

fn after_line(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |n| at + n + 1)
}
fn lines(text: &str, at: usize, count: usize) -> Range<usize> {
    let start = beginning(text, at);
    let stop = text[start..]
        .match_indices('\n')
        .nth(count - 1)
        .map_or(text.len(), |(i, _)| start + i + 1);
    start..stop
}
fn without_break(text: &str, r: Range<usize>) -> Range<usize> {
    if text[r.clone()].ends_with('\n') {
        r.start..prev(text, r.end)
    } else {
        r
    }
}
fn nth_column(text: &str, start: usize, col: usize) -> usize {
    let line = &text[start..end(text, start)];
    start
        + line
            .grapheme_indices(true)
            .nth(col)
            .map_or(line.len(), |(i, _)| i)
}
fn column(text: &str, at: usize) -> usize {
    text[beginning(text, at)..at].graphemes(true).count()
}
fn pair(text: &str, pos: usize) -> Option<usize> {
    const PAIRS: &str = "()[]{}";
    let (offset, open) = text[pos..end(text, pos).max(pos)]
        .char_indices()
        .find(|(_, c)| PAIRS.contains(*c))?;
    let at = pos + offset;
    let i = PAIRS.find(open)?;
    let close = PAIRS.as_bytes()[i ^ 1] as char;
    let mut depth = 0;
    let mut target = |(i, c)| {
        if c == open {
            depth += 1
        }
        if c == close {
            depth -= 1
        }
        (depth == 0).then_some(i)
    };
    if i % 2 == 0 {
        text[at..]
            .char_indices()
            .find_map(&mut target)
            .map(|i| at + i)
    } else {
        text[..=at].char_indices().rev().find_map(target)
    }
}

fn word_object(text: &str, at: usize, big: bool, around: bool, count: usize) -> Range<usize> {
    let mut lo = at;
    let mut hi = at;
    let k = class(&text[at..], big);
    while lo > 0 && class(&text[prev(text, lo)..], big) == k {
        lo = prev(text, lo);
    }
    while hi < text.len() && class(&text[hi..], big) == k {
        hi = next(text, hi);
    }
    if count > 1 {
        hi = next(
            text,
            word_motion(text, prev(text, hi), if big { 'E' } else { 'e' }, count - 1),
        )
    }
    if around {
        let old = hi;
        while text[hi..].starts_with([' ', '\t']) {
            hi += 1;
        }
        if old == hi {
            while text[..lo].ends_with([' ', '\t']) {
                lo -= 1;
            }
        }
    }
    lo..hi
}

impl Vim {
    pub(super) fn cursor(&self, editor: &Editor) -> usize {
        self.visual
            .map_or(editor.selection().active.offset, |(_, head)| head)
    }
    pub(super) fn cancel_pending(&mut self) {
        self.pending = Pending::default();
        self.preferred_column = None;
        self.visual = None;
        if self.mode != VimMode::Insert {
            self.mode = VimMode::Normal;
        }
    }
    fn normal(&mut self, editor: &mut Editor) -> Result {
        let mut at = self.cursor(editor);
        if self.mode == VimMode::Insert {
            if let Some((command, start, before)) = self.inserting.take()
                && editor.document_state() != before
            {
                self.undo_start.insert(editor.document_state(), before);
                self.redo_end.clear();
                self.last = Some((
                    command,
                    editor
                        .source()
                        .get(start..at)
                        .unwrap_or_default()
                        .to_owned(),
                ));
            }
            if at > beginning(editor.source(), at) {
                at = prev(editor.source(), at);
            }
            editor.rebase_input().map_err(error)?;
        }
        self.cancel_pending();
        self.mode = VimMode::Normal;
        editor
            .set_selection(Selection::caret(normal_offset(editor.source(), at)))
            .map_err(error)?;
        Ok(())
    }
    fn move_to(&mut self, editor: &mut Editor, pos: usize) -> Result {
        let text = editor.source();
        let pos = normal_offset(text, pos);
        let selection = if let Some((anchor, head)) = &mut self.visual {
            *head = pos;
            let (lo, hi) = (pos.min(*anchor), pos.max(*anchor));
            let range = if self.mode == VimMode::VisualLine {
                beginning(text, lo)..after_line(text, hi)
            } else {
                lo..next(text, hi)
            };
            if pos >= *anchor {
                Selection::new(range.start, range.end)
            } else {
                Selection::new(range.end, range.start)
            }
        } else {
            Selection::caret(pos)
        };
        editor.set_selection(selection).map_err(error)?;
        Ok(())
    }

    // Native text input may create several history entries (deletion,
    // composition, typing). Replay through the original group boundary.
    fn history(&mut self, editor: &mut Editor, redo: bool, count: usize) -> Result {
        self.cancel_pending();
        self.inserting = None;
        for _ in 0..count {
            let before = editor.document_state();
            let target = if redo {
                self.redo_end.remove(&before)
            } else {
                self.undo_start.get(&before).copied()
            };
            loop {
                let changed = if redo { editor.redo() } else { editor.undo() }.map_err(error)?;
                if !changed {
                    return Ok(());
                }
                let state = editor.document_state();
                if !target.is_some_and(|at| if redo { state < at } else { state > at }) {
                    break;
                }
            }
            if !redo {
                self.redo_end.insert(editor.document_state(), before);
            }
        }
        if self.mode != VimMode::Insert {
            self.normal(editor)?
        }
        Ok(())
    }

    pub(super) fn external_edit(&mut self) {
        self.cancel_pending();
        self.redo_end.clear();
    }
    fn key(
        &mut self,
        editor: &mut Editor,
        ch: char,
        step: usize,
        readonly: bool,
        now: Duration,
    ) -> Result {
        if self.pending.prefix != Some('r') {
            if let Some(n) = ch.to_digit(10)
                && (n > 0 || self.pending.count > 0)
            {
                self.pending.count = (self.pending.count * 10 + n as usize).min(99999);
                return Ok(());
            }
            if self.pending.prefix.is_none() {
                if self.pending.op.is_none()
                    && self.visual.is_none()
                    && editor.selection().is_empty()
                    && matches!(ch, 'd' | 'c' | 'y')
                {
                    self.pending.op = Some((ch, std::mem::take(&mut self.pending.count)));
                    return Ok(());
                }
                if ch == 'g'
                    || ch == 'r'
                    || (self.pending.op.is_some() || self.visual.is_some())
                        && matches!(ch, 'i' | 'a')
                {
                    self.pending.prefix = Some(ch);
                    return Ok(());
                }
            }
        }
        let p = std::mem::take(&mut self.pending);
        let mut count = p.count;
        if let Some((_, n)) = p.op
            && n > 0
        {
            count = n.saturating_mul(count.max(1));
        }
        if step > 1 {
            count = count.max(1).saturating_mul(step);
        }
        let cmd = Command {
            op: p.op.map(|(op, _)| op),
            prefix: p.prefix,
            key: ch,
            count,
        };
        if ch == '.' && p.prefix.is_none() && cmd.op.is_none() && !readonly && self.visual.is_none()
        {
            if let Some((mut command, inserted)) = self.last.clone() {
                if count > 0 {
                    command.count = count;
                }
                let before = editor.document_state();
                self.execute(editor, command, false, now)?;
                if self.mode == VimMode::Insert {
                    self.inserting = Some((command, editor.selection().active.offset, before));
                    editor.insert(&inserted, now).map_err(error)?;
                    self.normal(editor)?;
                }
                self.redo_end.clear();
            }
            return Ok(());
        }
        if matches!(ch, 'u' | '\u{12}')
            && cmd.op.is_none()
            && p.prefix.is_none()
            && !readonly
            && self.visual.is_none()
        {
            return self.history(editor, ch != 'u', count.max(1));
        }
        let before = editor.document_state();
        let was_visual = self.visual.is_some();
        self.execute(editor, cmd, readonly, now)?;
        if before != editor.document_state() {
            self.redo_end.clear();
        }
        if !was_visual {
            if self.mode == VimMode::Insert {
                self.inserting = Some((cmd, editor.selection().active.offset, before));
            } else if editor.document_state() != before {
                self.last = Some((cmd, String::new()))
            }
        }
        Ok(())
    }

    fn motion(&mut self, text: &str, at: usize, cmd: Command) -> Option<usize> {
        let count = cmd.count.max(1);
        let start = beginning(text, at);
        let stop = end(text, at);
        let line = line_at(text, at);
        if !matches!(cmd.key, 'j' | 'k') {
            self.preferred_column = None;
        }
        Some(match cmd.key {
            'h' => text[start..at]
                .grapheme_indices(true)
                .rev()
                .nth(count - 1)
                .map_or(start, |(i, _)| start + i),
            'l' | ' ' => text[at..stop]
                .grapheme_indices(true)
                .nth(count)
                .map_or(stop, |(i, _)| at + i),
            '0' => start,
            '^' => first_nonblank(text, start),
            '$' => end(text, line_start(text, line + count - 1)),
            'j' | 'k' | '+' | '-' => {
                let down = matches!(cmd.key, 'j' | '+');
                let line = if down {
                    line + count
                } else {
                    line.saturating_sub(count).max(1)
                };
                let target = line_start(text, line);
                let target = if target == text.len() && target > 0 && text.ends_with('\n') {
                    beginning(text, target - 1)
                } else {
                    target
                };
                if matches!(cmd.key, '+' | '-') {
                    first_nonblank(text, target)
                } else {
                    nth_column(
                        text,
                        target,
                        *self
                            .preferred_column
                            .get_or_insert_with(|| column(text, at)),
                    )
                }
            }
            'g' if cmd.prefix == Some('g') => first_nonblank(text, line_start(text, count)),
            'G' => {
                let target = if cmd.count > 0 {
                    line_start(text, count)
                } else {
                    beginning(
                        text,
                        text.len()
                            .saturating_sub(if text.ends_with('\n') { 1 } else { 0 }),
                    )
                };
                first_nonblank(text, target)
            }
            'w' | 'W' | 'b' | 'B' | 'e' | 'E' => {
                if cmd.op == Some('c')
                    && matches!(cmd.key, 'w' | 'W')
                    && class(&text[at..], false) != 0
                {
                    word_object(text, at, cmd.key == 'W', false, count).end
                } else {
                    word_motion(text, at, cmd.key, count)
                }
            }
            '%' => pair(text, at)?,
            _ => return None,
        })
    }
}

impl Vim {
    fn execute(
        &mut self,
        editor: &mut Editor,
        cmd: Command,
        readonly: bool,
        now: Duration,
    ) -> Result {
        let text = editor.source();
        let at = normal_offset(text, self.cursor(editor));
        let ch = cmd.key;
        let count = cmd.count.max(1);
        let selected = editor.selection().range();
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        if cmd.prefix == Some('r') {
            if !readonly {
                let stop = nth_column(text, at, count);
                let n = text[at..stop].graphemes(true).count();
                if n == count {
                    editor
                        .replace(at..stop, &ch.to_string().repeat(n), now)
                        .map_err(error)?;
                    self.cancel_pending();
                    return self.move_to(editor, at);
                }
            }
            return Ok(());
        }
        if matches!(cmd.prefix, Some('i' | 'a')) {
            if !matches!(ch, 'w' | 'W') {
                return Ok(());
            }
            let region = word_object(text, at, ch == 'W', cmd.prefix == Some('a'), count);
            if let Some(op) = cmd.op {
                return self.operate(editor, op, region, false, readonly, now);
            }
            self.visual = Some((region.start, region.start));
            self.mode = VimMode::Visual;
            return self.move_to(editor, prev(text, region.end).max(region.start));
        }
        if let Some(op) = cmd.op {
            let (range, whole) = if ch == op {
                (lines(text, at, count), true)
            } else if let Some(to) = self.motion(text, at, cmd) {
                let lo = at.min(to);
                let hi = at.max(to);
                match ch {
                    'j' | 'k' | 'g' | 'G' | '+' | '-' => {
                        (beginning(text, lo)..after_line(text, hi), true)
                    }
                    'e' | 'E' | '%' => (lo..next(text, hi), false),
                    'w' | 'W' if count == 1 && text[lo..hi].contains('\n') => {
                        (lo..end(text, lo), false)
                    }
                    _ => (lo..hi, false),
                }
            } else {
                return Ok(());
            };
            return self.operate(editor, op, range, whole, readonly, now);
        }
        if let Some(to) = self.motion(text, at, cmd) {
            let to = if to == text.len() && to != 0 && text.ends_with('\n') {
                prev(text, to)
            } else {
                to
            };
            return self.move_to(editor, to);
        }
        if cmd.prefix.is_some() {
            return Ok(());
        }
        match ch {
            'v' | 'V' => {
                let mode = if ch == 'v' {
                    VimMode::Visual
                } else {
                    VimMode::VisualLine
                };
                if self.mode == mode {
                    return self.normal(editor);
                }
                self.mode = mode;
                self.visual.get_or_insert((at, at));
                self.move_to(editor, at)?;
            }
            'o' if self.visual.is_some() => {
                let (anchor, head) = self.visual.unwrap_or((at, at));
                self.visual = Some((head, anchor));
                self.move_to(editor, anchor)?;
            }
            'y' | 'd' | 'c' | 'x' | 's' if !selected.is_empty() => {
                let op = match ch {
                    'x' => 'd',
                    's' => 'c',
                    _ => ch,
                };
                return self.operate(
                    editor,
                    op,
                    selected,
                    self.mode == VimMode::VisualLine,
                    readonly,
                    now,
                );
            }
            'Y' | 'S' => {
                return self.operate(
                    editor,
                    if ch == 'Y' { 'y' } else { 'c' },
                    lines(text, at, count),
                    true,
                    readonly,
                    now,
                );
            }
            _ if readonly => {}
            'i' | 'I' | 'a' | 'A' | 'o' | 'O' => {
                let pos = match ch {
                    'i' => at,
                    'I' => first_nonblank(text, beginning(text, at)),
                    'a' => next(text, at).min(end(text, at)),
                    'A' => end(text, at),
                    _ => {
                        let i = if ch == 'o' {
                            end(text, at)
                        } else {
                            beginning(text, at)
                        };
                        editor.replace(i..i, newline, now).map_err(error)?;
                        if ch == 'o' { i + newline.len() } else { i }
                    }
                };
                self.insert_at(editor, pos)?;
            }
            'D' | 'C' => {
                let to = end(text, line_start(text, line_at(text, at) + count - 1));
                return self.operate(
                    editor,
                    if ch == 'D' { 'd' } else { 'c' },
                    at..to,
                    false,
                    false,
                    now,
                );
            }
            'x' | 's' | 'X' => {
                let n = if ch == 'X' { 'h' } else { 'l' };
                let to = self
                    .motion(text, at, Command { key: n, ..cmd })
                    .unwrap_or(at);
                return self.operate(
                    editor,
                    if ch == 's' { 'c' } else { 'd' },
                    at.min(to)..at.max(to),
                    false,
                    false,
                    now,
                );
            }
            'p' | 'P' if !self.register.is_empty() => {
                if self.register.len().saturating_mul(count) > 4 * 1024 * 1024 {
                    return Ok(());
                }
                let mut inserted = self.register.repeat(count);
                let mut cursor_offset = 0;
                let replace = if !selected.is_empty() {
                    selected
                } else if self.linewise {
                    let i = if ch == 'p' {
                        after_line(text, at)
                    } else {
                        beginning(text, at)
                    };
                    if i == text.len() && !text.ends_with('\n') {
                        if let Some(shorter) = inserted
                            .strip_suffix("\r\n")
                            .or_else(|| inserted.strip_suffix('\n'))
                        {
                            inserted.truncate(shorter.len());
                        }
                        if i > 0 {
                            inserted.insert_str(0, newline);
                            cursor_offset = newline.len();
                        }
                    }
                    i..i
                } else {
                    let i = if ch == 'p' {
                        next(text, at).min(end(text, at))
                    } else {
                        at
                    };
                    i..i
                };
                let start = replace.start;
                editor.replace(replace, &inserted, now).map_err(error)?;
                self.cancel_pending();
                self.move_to(
                    editor,
                    if self.linewise {
                        start + cursor_offset
                    } else {
                        prev(editor.source(), start + inserted.len())
                    },
                )?;
            }
            'J' => {
                let eol = end(text, at);
                if eol < text.len() {
                    let target = first_nonblank(text, after_line(text, at));
                    editor.replace(eol..target, " ", now).map_err(error)?;
                    self.cancel_pending();
                    self.move_to(editor, eol)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn insert_at(&mut self, editor: &mut Editor, pos: usize) -> Result {
        self.cancel_pending();
        self.mode = VimMode::Insert;
        editor.set_selection(Selection::caret(pos)).map_err(error)?;
        editor.rebase_input().map_err(error)?;
        Ok(())
    }

    fn operate(
        &mut self,
        editor: &mut Editor,
        op: char,
        mut range: Range<usize>,
        whole: bool,
        readonly: bool,
        now: Duration,
    ) -> Result {
        if readonly && op != 'y' {
            return Ok(());
        }
        let text = editor.source();
        if whole || !range.is_empty() {
            self.register = text[range.clone()].to_owned();
            self.linewise = whole;
            self.register_changed = true;
            if whole && !self.register.ends_with('\n') {
                self.register
                    .push_str(if text.contains("\r\n") { "\r\n" } else { "\n" });
            }
            if op == 'y' {
                self.clipboard = Some(self.register.clone());
            }
        }
        self.cancel_pending();
        if op == 'y' {
            return self.move_to(editor, range.start);
        }
        if whole {
            if op == 'c' {
                range = without_break(text, range)
            } else if range.end == text.len() && !text.ends_with('\n') && range.start > 0 {
                range.start = prev(text, range.start);
            }
        }
        let start = range.start;
        editor.replace(range, "", now).map_err(error)?;
        if op == 'c' {
            self.insert_at(editor, start)
        } else {
            let source = editor.source();
            let pos = if whole {
                let line = if start == source.len() && start > 0 {
                    beginning(source, start - 1)
                } else {
                    beginning(source, start)
                };
                first_nonblank(source, line)
            } else {
                start
            };
            self.move_to(editor, pos)
        }
    }
}
