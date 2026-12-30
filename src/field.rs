//! Shared native text input for find, page jumps, and chapter editing.
mod vim;
use crate::{
    appearance::{Skin, ViewMode},
    canvas::*,
};
use oxiview::{
    NodeId, Point, Rect, Size, UiTree,
    desktop::*,
    editable_text,
    input::{Editable, EditorWindowState},
    style::{Edges, Length::Points, Overflow, Position, Style},
    text::{EditMode, Selection, TextAlign, TextStyle},
    window::PaintedScene,
};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
pub(crate) use vim::{VimMode, word_motion};

const GUTTER: f64 = 50.;

fn line_at(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn line_start(text: &str, line: usize) -> usize {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .take(line.max(1))
        .last()
        .unwrap_or(0)
}

fn first_offset(state: &EditorWindowState) -> usize {
    let origin = state.viewport.origin();
    state.character_index_at_point(Point::new(origin.x(), origin.y() + 0.5))
}

fn typography(write: bool, split: bool, skin: Skin, p: Palette) -> TextStyle {
    if !write {
        return font(14., p.ink, 400);
    }
    if split {
        let mut s = font(14.5, p.ink, 400);
        s.family = Some(
            r#""JetBrains Mono", Menlo, Consolas, monospace, "PingFang SC", "Microsoft YaHei UI""#
                .into(),
        );
        s.line_height = 1.85;
        return s;
    }
    let mut s = font(if skin == Skin::Islet { 20. } else { 19. }, p.ink, 400);
    s.family = Some(r#"Georgia, "Songti SC", "Noto Serif CJK SC", "STSong", serif"#.into());
    s.line_height = 1.9;
    s.tracking = 0.4;
    s
}

#[derive(PartialEq, Clone, Copy)]
pub enum Mode {
    Find,
    Write,
    Jump,
}
pub struct Field {
    pub mode: Mode,
    vim: vim::Vim,
    input_area: Option<Rect>,
    tree: UiTree,
    field: Editable,
    id: NodeId,
    original: String,
    typography: TextStyle,
    area: Option<Rect>,
    split: bool,
    pub panel_width: f64,
    pub focus: bool,
    published: Option<TextInputSnapshot>,
}
impl Field {
    pub fn new(mode: Mode, text: &str, p: Palette, at: usize) -> Result<Self> {
        let write = mode == Mode::Write;
        let mut tree = UiTree::new()?;
        let field = Editable::new(
            text,
            if write {
                EditMode::MultiLine
            } else {
                EditMode::SingleLine
            },
        );
        let style = typography(write, false, Skin::Porcelain, p);
        let id = tree.mount(tree.root(), editable_text(field.clone(), style.clone()))?;
        tree.focus(id)?;
        let selection = if write {
            Selection::caret(at)
        } else {
            Selection::new(0, text.len())
        };
        field
            .editor()
            .borrow_mut()
            .set_selection(selection)
            .map_err(error)?;
        tree.refresh_editor(id)?;
        Ok(Self {
            tree,
            field,
            id,
            mode,
            vim: Default::default(),
            input_area: None,
            original: text.into(),
            typography: style,
            area: None,
            split: false,
            panel_width: 0.,
            focus: false,
            published: None,
        })
    }
    /// Retain one model for the lifetime of a draft. Only a typography change
    /// needs a new native input session, and it must wait for preedit to finish.
    pub fn configure(
        &mut self,
        size: Size,
        area: Rect,
        mode: ViewMode,
        skin: Skin,
        p: Palette,
        readonly: bool,
    ) -> Result {
        let split = self.writing() && mode == ViewMode::Split;
        let style = typography(self.writing(), split, skin, p);
        let rebind = self.typography != style && !self.marked();
        let anchor = if self.area.is_some() && (self.area != Some(area) || rebind) && !self.marked()
        {
            self.tree.focused_editor_state(size)?.map(|s| {
                // Keep the caret at its relative height after reflow. When the
                // reader has scrolled away, anchor the first visible character.
                let [_, top, _, bottom] = s.viewport.edges();
                let y = s.caret.origin().y();
                if y >= top && y < bottom {
                    (s.selection.active.offset, (y - top) / (bottom - top))
                } else {
                    (first_offset(&s), 0.)
                }
            })
        } else {
            None
        };
        if rebind {
            let focused = self.tree.focused_node() == Some(self.id);
            self.tree.remove(self.id)?;
            self.id = self.tree.mount(
                self.tree.root(),
                editable_text(self.field.clone(), style.clone()),
            )?;
            self.typography = style;
            if focused {
                self.resume()?;
            }
        }
        self.tree
            .set_editor_read_only(self.id, self.writing() && readonly)?;
        self.area = self.writing().then_some(area);
        self.split = split;
        self.layout(size)?;
        if let Some((offset, ratio)) = anchor {
            self.scroll_to_offset(size, offset, ratio)?;
        }
        Ok(())
    }

    pub fn suspend(&mut self) -> Result {
        if !self.marked() {
            self.tree.clear_focus()?;
            self.published = None;
        }
        Ok(())
    }
    pub fn resume(&mut self) -> Result {
        self.tree.focus(self.id)?;
        self.published = None;
        Ok(())
    }
    pub fn caret_line(&self) -> usize {
        let model = self.field.editor();
        let editor = model.borrow();
        line_at(editor.source(), self.vim.cursor(&editor))
    }
    pub fn first_line(&mut self, size: Size) -> Result<usize> {
        let Some(state) = self.tree.focused_editor_state(size)? else {
            return Ok(self.caret_line());
        };
        Ok(line_at(&state.text, first_offset(&state)))
    }
    pub fn set_line(&mut self, line: usize) -> Result {
        self.set_position(line, 1)
    }

    pub fn set_input_area(&mut self, area: Rect) {
        self.input_area = Some(area);
    }

    #[cfg(test)]
    pub fn set_query(&mut self, query: &str) -> Result {
        if !self.writing() && !self.marked() {
            let model = self.field.editor();
            let mut editor = model.borrow_mut();
            editor.reset(query).map_err(error)?;
            let len = editor.source().len();
            editor.set_selection(Selection::caret(len)).map_err(error)?;
            drop(editor);
            self.tree.refresh_editor(self.id)?;
        }
        Ok(())
    }
    pub fn scroll_to_line(&mut self, size: Size, line: usize) -> Result {
        if self.marked() {
            return Ok(());
        }
        let offset = line_start(self.field.editor().borrow().source(), line);
        self.scroll_to_offset(size, offset, 0.)
    }
    fn scroll_to_offset(&mut self, size: Size, offset: usize, ratio: f64) -> Result {
        if let Some(state) = self.tree.focused_editor_state(size)?
            && let Some((_, r)) = state.first_rect(offset..offset)
        {
            let h = state.viewport.size().height();
            let inset = (h * ratio).min((h - r.size().height()).max(0.));
            self.tree.scroll_editor(
                self.id,
                Point::new(0., r.origin().y() - state.viewport.origin().y() - inset),
            )?;
        }
        Ok(())
    }

    /// Use the editor's shaped geometry for each logical line, so a wrapped
    /// paragraph receives one number even when it spans several screen lines.
    pub fn gutter(&mut self, c: &mut Canvas, size: Size) -> Result {
        let Some(area) = self.area.filter(|_| self.split) else {
            return Ok(());
        };
        let Some(state) = self.tree.focused_editor_state(size)? else {
            return Ok(());
        };
        let at = first_offset(&state);
        let mut line = line_at(&state.text, at);
        let mut start = state.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let active = if matches!(self.vim_mode(), VimMode::Visual | VimMode::VisualLine) {
            self.caret_line()
        } else {
            line_at(&state.text, state.selection.active.offset)
        };
        let [left, top, _, bottom] = area.edges();
        c.clip(area, |c| {
            let [_, cy, _, cb] = state.caret.edges();
            if cb > top && cy < bottom {
                c.fill(rect(left, cy, area.size().width(), cb - cy), 0., c.p.tint)?;
                c.fill(rect(left, cy, 2., cb - cy), 0., c.p.accent)?;
            }
            let mut style = font(12., c.p.dim, 400);
            style.family = Some("Menlo, Consolas, monospace".into());
            style.tabular_nums = true;
            style.align = TextAlign::End;
            while let Some((_, r)) = state.first_rect(start..start) {
                let y = r.origin().y();
                if y >= bottom {
                    break;
                }
                let h = r.size().height();
                if y + h > top {
                    style.color = if active == line { c.p.accent } else { c.p.dim };
                    c.label(
                        &line.to_string(),
                        rect(left + 2., y, GUTTER - 14., h),
                        style.clone(),
                    )?;
                }
                let Some(end) = state.text[start..].find('\n') else {
                    break;
                };
                start += end + 1;
                line += 1;
            }
            Ok(())
        })
    }

    pub fn counts(&self) -> (i64, i64) {
        let n = crate::stats::count(self.field.editor().borrow().source());
        (n, n - crate::stats::count(&self.original))
    }
    pub fn revision(&self) -> u64 {
        self.field.editor().borrow().committed_revision()
    }
    pub fn context(&self, task: crate::assistant::Task) -> (u64, usize, String) {
        let editor = self.field.editor();
        let editor = editor.borrow();
        let range = editor.selection().range();
        let text = editor.source();
        let excerpt = if !range.is_empty() {
            &text[range.clone()]
        } else if task == crate::assistant::Task::Continue {
            &text[..range.end]
        } else {
            text
        };
        let start = excerpt.ceil_char_boundary(excerpt.len().saturating_sub(32768));
        (
            editor.committed_revision(),
            range.end,
            excerpt[start..].to_owned(),
        )
    }
    pub fn accept(&mut self, at: usize, text: &str) -> Result {
        if self.field.is_read_only() {
            return Err(error("Read-only editor"));
        }
        self.vim.external_edit();
        self.field
            .editor()
            .borrow_mut()
            .replace(at..at, text, std::time::Duration::ZERO)
            .map_err(error)?;
        self.tree.refresh_editor(self.id)?;
        Ok(())
    }
    pub fn toggle_focus(&mut self, size: Size) -> Result {
        self.focus = !self.focus;
        self.center(size)
    }
    fn center(&mut self, size: Size) -> Result {
        if self.focus
            && let Some(state) = self.tree.focused_editor_state(size)?
        {
            self.tree.scroll_editor(
                self.id,
                Point::new(
                    0.,
                    state.caret.origin().y()
                        - (state.viewport.origin().y() + state.viewport.size().height() * 0.57),
                ),
            )?;
        }
        Ok(())
    }
    pub fn insertion(&mut self, size: Size, at: usize) -> Result<Option<oxiview::Rect>> {
        let Some(state) = self.tree.focused_editor_state(size)? else {
            return Ok(None);
        };
        Ok(state.first_rect(at..at).map(|(_, rect)| rect))
    }
    pub fn paragraph(&mut self, size: Size) -> Result<Option<(f64, f64)>> {
        if !self.focus {
            return Ok(None);
        }
        let Some(state) = self.tree.focused_editor_state(size)? else {
            return Ok(None);
        };
        let at = state.selection.active.offset;
        let begin = state.text[..at].rfind('\n').map_or(0, |n| n + 1);
        let end = state.text[at..]
            .find('\n')
            .map_or(state.text.len(), |n| n + at);
        let first = state
            .first_rect(begin..begin)
            .map_or(state.caret, |(_, r)| r);
        let last = state.first_rect(end..end).map_or(state.caret, |(_, r)| r);
        Ok(Some((first.edges()[1], last.edges()[3])))
    }
    pub fn writing(&self) -> bool {
        self.mode == Mode::Write
    }
    pub fn original(&self) -> &str {
        &self.original
    }
    pub fn value(&self) -> String {
        self.field.editor().borrow().source().to_owned()
    }
    pub fn dirty(&self) -> bool {
        self.writing() && self.field.editor().borrow().source() != self.original
    }
    pub fn marked(&self) -> bool {
        self.field.editor().borrow().presentation().marked.is_some()
    }
    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        if self.field.is_read_only() {
            return Err(io::Error::other("Read-only editor"));
        }
        let text = self.value();
        if self.marked() {
            return Err(io::Error::other("Finish composing before saving"));
        }
        if text != self.original {
            save(path, &self.original, &text)?;
            self.original = text;
        }
        Ok(())
    }
    pub fn layout(&mut self, size: Size) -> Result {
        let mut style = Style::default();
        style.layout.position = Position::Absolute;
        style.overflow = Overflow::Clip;
        let area = if self.writing() {
            self.area.unwrap_or_else(|| {
                let width = size.width() - self.panel_width;
                let left = ((width - 780.) * 0.5).max(16.);
                rect(left, 69., width - 2. * left, size.height() - 123.)
            })
        } else {
            self.input_area
                .unwrap_or_else(|| rect(90., 13., size.width() - 186., 24.))
        };
        let inset = if self.split { GUTTER } else { 0. };
        let right = if self.split { 14. } else { 0. };
        style.layout.inset.left = Points(area.origin().x() + inset);
        style.layout.inset.top = Points(area.origin().y());
        style.layout.width = Points((area.size().width() - inset - right).max(1.));
        style.layout.height = Points(area.size().height().max(1.));
        style.layout.padding = Edges::symmetric(Points(2.), Points(1.));
        self.tree.set_style(self.id, style)?;
        self.tree.layout(size)?;
        Ok(())
    }
    pub fn paint(&mut self, size: Size, scale: f64) -> Result<PaintedScene> {
        self.layout(size)?;
        let mut frame = self.tree.paint(size, scale)?;
        self.draw_vim_cursor(&mut frame, size)?;
        Ok(frame)
    }
    pub fn event(&mut self, event: &WindowEvent, size: Size) -> Result<bool> {
        if self.vim_history(event)? {
            self.center(size)?;
            return Ok(false);
        }
        let revision = self.revision();
        match event {
            WindowEvent::PointerButton {
                button: PointerButton::Primary,
                pressed: true,
                position,
                ..
            } if self.split
                && self
                    .area
                    .is_some_and(|a| position.x() < a.origin().x() + GUTTER) =>
            {
                if !self.marked()
                    && let Some(state) = self.tree.focused_editor_state(size)?
                {
                    let at = state.character_index_at_point(*position);
                    self.set_line(line_at(&state.text, at))?;
                }
                return Ok(false);
            }
            WindowEvent::TextInput(_) if self.vim_mode() != VimMode::Insert => return Ok(false),
            WindowEvent::TextInput(e) => {
                let enter = matches!(
                    e.edit,
                    TextInputEdit::Command(TextEditingCommand::InsertNewline)
                ) && !self.marked();
                if self.tree.apply_text_input_event(e.clone(), size).is_ok()
                    && enter
                    && !self.writing()
                {
                    return Ok(true);
                }
            }
            WindowEvent::Scroll {
                delta_x, delta_y, ..
            }
            | WindowEvent::Wheel {
                delta_x, delta_y, ..
            } => {
                self.tree
                    .scroll_editor(self.id, Point::new(*delta_x, *delta_y))?;
            }
            _ => {}
        }
        self.tree.dispatch(event, size, |_, _, _| {})?;
        if self.writing() {
            if revision != self.revision() {
                self.vim.external_edit();
            } else if matches!(
                event,
                WindowEvent::PointerButton { pressed: true, .. } | WindowEvent::EditAction { .. }
            ) {
                self.vim.cancel_pending();
            }
        }
        if self.tree.focused_node().is_none()
            && matches!(event, WindowEvent::PointerButton { pressed: true, .. })
        {
            self.tree.focus(self.id)?;
        }
        if matches!(
            event,
            WindowEvent::TextInput(_) | WindowEvent::Key { pressed: true, .. }
        ) {
            self.center(size)?
        }
        Ok(false)
    }
    pub fn flush(&mut self, commands: &mut Vec<PlatformCommand>, size: Size) -> Result {
        self.tree.drain_text_clipboard_commands(commands);
        if let Some(text) = self.vim.clipboard.take() {
            commands.push(PlatformCommand::Clipboard(ClipboardRequest::Write {
                id: RequestId(4),
                text,
            }));
        }
        let current = if self.vim_mode() == VimMode::Insert {
            self.tree.focused_text_input_snapshot(size)?
        } else {
            None
        };
        if self.published != current {
            self.published = current.clone();
            commands.push(PlatformCommand::TextInput(current));
        }
        Ok(())
    }
}

fn save(path: &Path, original: &str, text: &str) -> io::Result<()> {
    let path = fs::canonicalize(path)?;
    let meta = fs::metadata(&path)?;
    if !meta.is_file() || meta.permissions().readonly() {
        return Err(io::Error::other("File is read-only"));
    }
    let mut tmp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| io::Error::other("No parent directory"))?,
    )?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().set_permissions(meta.permissions())?;
    tmp.as_file().sync_all()?;
    if meta.len() != original.len() as u64 || fs::read(&path)? != original.as_bytes() {
        return Err(io::Error::other(
            "File changed on disk. Copy your draft before leaving.",
        ));
    }
    tmp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
