//! Window-level routing. Prefixes and pane navigation precede Vim's local
//! operators. Native composition always owns the keyboard while marked.
use super::*;
use crate::{field::VimMode, finder::Kind, preview::ReadMode};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Pane {
    Nav,
    Source,
    Preview,
    Notes,
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prefix {
    #[default]
    None,
    Leader,
    Files,
    Search,
    Buffers,
    Window,
}

pub struct Keys {
    pub vim: bool,
    pub modifiers: KeyModifiers,
    pub preview_focus: bool,
    pub notes_focus: bool,
    pub prefix: Prefix,
    pub ex: Option<String>,
    pub register: Option<(String, bool)>,
    pub blink: bool,
    active: bool,
    visible: bool,
    deadline: Option<Duration>,
    prefix_until: Option<Duration>,
    #[cfg(target_os = "macos")]
    pub flags: Option<mpsc::Receiver<KeyModifiers>>,
    #[cfg(target_os = "macos")]
    pub wake: std::sync::Arc<std::sync::OnceLock<desktop::WindowWaker>>,
}
impl Default for Keys {
    fn default() -> Self {
        Self {
            vim: true,
            modifiers: Default::default(),
            preview_focus: false,
            notes_focus: false,
            prefix: Prefix::None,
            ex: None,
            register: None,
            blink: true,
            active: true,
            visible: true,
            deadline: None,
            prefix_until: None,
            #[cfg(target_os = "macos")]
            flags: None,
            #[cfg(target_os = "macos")]
            wake: Default::default(),
        }
    }
}
impl Keys {
    pub(super) fn clear_transient(&mut self) {
        self.preview_focus = false;
        self.notes_focus = false;
        self.ex = None;
        self.set_prefix(Prefix::None, Duration::ZERO);
    }
    fn set_prefix(&mut self, p: Prefix, now: Duration) {
        self.prefix = p;
        self.prefix_until = (p != Prefix::None).then_some(now + Duration::from_millis(850));
    }
}

impl App {
    pub fn source_focused(&self) -> bool {
        self.writing() && !self.view.focus_nav && !self.keys.preview_focus && !self.keys.notes_focus
    }
    pub fn reading_focus(&self) -> bool {
        (self.mode == ViewMode::Read && self.field.is_none()
            || self.mode == ViewMode::Split && self.keys.preview_focus)
            && !self.view.focus_nav
            && !self.keys.notes_focus
    }
    pub fn reader_visible(&self) -> bool {
        self.keys.vim
            && self.keys.active
            && self.keys.visible
            && self.reading_focus()
            && !self.menu
            && !self.help
            && self.finder.is_none()
            && self.keys.ex.is_none()
            && self.view.doc.is_some()
            && !self.view.image()
    }
    pub fn vim_label(&self) -> &'static str {
        if self.view.focus_nav {
            return "目录";
        }
        if self.keys.notes_focus {
            return "批注";
        }
        if self.source_focused()
            && let Some(f) = &self.field
        {
            return match f.vim_mode() {
                VimMode::Normal => "NORMAL",
                VimMode::Insert => "INSERT",
                VimMode::Visual => "VISUAL",
                VimMode::VisualLine => "V-LINE",
            };
        }
        match self.view.read_mode() {
            ReadMode::Normal => "阅读",
            ReadMode::Visual => "VISUAL",
            ReadMode::VisualLine => "V-LINE",
        }
    }

    pub(super) fn modifier_event(&mut self, e: &Event) -> bool {
        let before = self.keys.modifiers;
        #[cfg(target_os = "macos")]
        if let Some(rx) = &self.keys.flags
            && let Some(flags) = rx.try_iter().last()
        {
            self.keys.modifiers = flags;
        }
        match e {
            Event::Key { modifiers, .. } => self.keys.modifiers = *modifiers,
            Event::ActivationChanged { active, .. } => self.keys.active = *active,
            Event::VisibilityChanged { visible, .. } => self.keys.visible = *visible,
            _ => {}
        }
        if !self.keys.active || !self.keys.visible {
            self.keys.modifiers = Default::default();
            self.keys.set_prefix(Prefix::None, Duration::ZERO);
        }
        before != self.keys.modifiers
    }
    pub(super) fn cursor_clock(&mut self, e: &Event, scheduler: &mut Scheduler) -> Result<bool> {
        let mut repaint = false;
        let now = match e {
            Event::Key {
                timestamp,
                pressed: true,
                ..
            }
            | Event::PointerButton {
                timestamp,
                pressed: true,
                ..
            }
            | Event::Wheel { timestamp, .. }
            | Event::Scroll { timestamp, .. } => {
                self.keys.blink = true;
                self.keys.deadline = None;
                Some(*timestamp)
            }
            Event::Frame {
                predicted_presentation_timestamp,
                ..
            }
            | Event::Resized {
                predicted_presentation_timestamp,
                ..
            } => Some(*predicted_presentation_timestamp),
            Event::ActivationChanged { timestamp, .. }
            | Event::VisibilityChanged { timestamp, .. } => Some(*timestamp),
            _ => None,
        };
        if let Some(at) = now {
            if self.keys.prefix_until.is_some_and(|d| at >= d) {
                let page = self.keys.prefix == Prefix::Leader && self.reading_focus();
                self.keys.set_prefix(Prefix::None, at);
                if page {
                    self.act(Action::Page(1))?;
                }
                repaint = true;
            }
            if self.reader_visible() && !self.motion.reduced {
                let due = self
                    .keys
                    .deadline
                    .get_or_insert(at + Duration::from_millis(530));
                if at >= *due {
                    self.keys.blink = !self.keys.blink;
                    *due = at + Duration::from_millis(530);
                    repaint = true;
                }
            } else {
                self.keys.blink = true;
                self.keys.deadline = None;
            }
        }
        if let Some(t) = self.keys.prefix_until {
            scheduler.request_at(t)
        }
        if let Some(t) = self.keys.deadline {
            scheduler.request_at(t)
        }
        Ok(repaint)
    }

    pub(super) fn set_vim(&mut self, enabled: bool) -> Result {
        if self.composing() {
            return Ok(());
        }
        self.keys.vim = enabled;
        self.keys.set_prefix(Prefix::None, Duration::ZERO);
        self.view.clear_selection();
        if let Some(f) = self
            .field
            .as_mut()
            .filter(|f| f.writing())
            .or(self.parked.as_mut())
        {
            f.set_vim(enabled)?
        }
        self.notice = match crate::appearance::save_vim(enabled) {
            Ok(()) => if enabled {
                "Vim 已开启"
            } else {
                "Vim 已关闭"
            }
            .into(),
            Err(e) => format!("无法保存 Vim 设置 · {e}"),
        };
        Ok(())
    }
    fn panes(&self) -> Vec<Pane> {
        let mut panes = Vec::new();
        if self.regions.sidebar.size().width() > 0. {
            panes.push(Pane::Nav)
        }
        if self.writing() {
            panes.push(Pane::Source)
        }
        if self.mode != ViewMode::Write {
            panes.push(Pane::Preview)
        }
        if self.desk.panel.is_some() {
            panes.push(Pane::Notes)
        }
        panes
    }
    pub(super) fn focus_pane(&mut self, pane: Pane) -> Result {
        if self.composing() {
            return Ok(());
        }
        self.motion.cancel();
        if pane == Pane::Nav && self.regions.sidebar.size().width() == 0. {
            self.view.sidebar = true;
            self.layout_regions()?;
            if self.regions.sidebar.size().width() == 0. {
                return Ok(());
            }
        }
        self.view.focus_nav = pane == Pane::Nav;
        self.keys.notes_focus = pane == Pane::Notes;
        self.keys.preview_focus = pane == Pane::Preview && self.mode == ViewMode::Split;
        if pane != Pane::Preview {
            self.view.clear_selection();
        }
        if let Some(f) = self.field.as_mut().filter(|f| f.writing()) {
            if pane == Pane::Source {
                f.resume()?;
            } else {
                f.suspend()?;
                self.commands.push(Cmd::TextInput(None));
            }
        }
        Ok(())
    }
    fn move_focus(&mut self, back: bool, wrap: bool) -> Result {
        if self.field.is_some() && !self.writing() {
            return Ok(());
        }
        self.layout_regions()?;
        let panes = self.panes();
        let current = if self.view.focus_nav {
            Pane::Nav
        } else if self.keys.notes_focus {
            Pane::Notes
        } else if self.source_focused() {
            Pane::Source
        } else {
            Pane::Preview
        };
        let at = panes.iter().position(|p| *p == current).unwrap_or(0);
        if back && at == 0 && !self.view.nav.is_empty() && !panes.contains(&Pane::Nav) {
            return self.focus_pane(Pane::Nav);
        }
        if panes.len() < 2 && !self.view.nav.is_empty() {
            return self.focus_pane(Pane::Nav);
        }
        if !wrap && (back && at == 0 || !back && at + 1 == panes.len()) {
            return Ok(());
        }
        let i = if back { at + panes.len() - 1 } else { at + 1 };
        self.focus_pane(panes[i % panes.len()])
    }
    pub(super) fn cycle_focus(&mut self, back: bool) -> Result {
        self.move_focus(back, true)
    }

    pub(super) fn history_edit(&mut self, redo: bool) -> Result {
        if !self.can_write() {
            return Ok(());
        }
        if self.mode == ViewMode::Read && self.parked.is_some() {
            self.set_mode(ViewMode::Write)?;
        }
        if !self.writing() {
            return Ok(());
        }
        self.focus_pane(Pane::Source)?;
        if let Some(f) = &mut self.field {
            let action = if redo {
                desktop::EditAction::Redo
            } else {
                desktop::EditAction::Undo
            };
            f.event(
                &Event::EditAction {
                    action,
                    timestamp: Duration::ZERO,
                },
                self.size,
            )?;
            let line = f.caret_line();
            self.refresh_draft();
            self.view.reveal_line(line);
            self.notice.clear();
        }
        Ok(())
    }
    fn execute_ex(&mut self, command: &str) -> Result {
        match command.trim().trim_start_matches(':') {
            "w" | "write" => {
                if self.can_write() {
                    self.act(Action::Save)?
                } else {
                    self.notice = "只读缓冲区".into()
                }
            }
            "q" | "quit" | "bd" | "bdelete" => self.close_buffer(false)?,
            "q!" | "quit!" | "bd!" => self.close_buffer(true)?,
            "wq" | "x" | "xit" => {
                if self.dirty() {
                    self.act(Action::Save)?
                }
                if !self.dirty() {
                    self.close_buffer(false)?
                }
            }
            "qa" | "qall" => self.quit(),
            "wa" | "wall" | "wqa" | "wqall" => {
                self.save_all()?;
                if command.trim().starts_with("wq") && !self.any_dirty() {
                    self.quit()
                }
            }
            "bn" | "bnext" => self.cycle_buffer(false)?,
            "bp" | "bprevious" => self.cycle_buffer(true)?,
            "ls" | "buffers" => self.show_picker(Kind::Buffers)?,
            "e" | "edit" => self.show_picker(Kind::Files)?,
            "noh" | "nohlsearch" => self.view.find(String::new(), false),
            "set vim" => self.set_vim(true)?,
            "set novim" => self.set_vim(false)?,
            "set vim!" => self.set_vim(!self.keys.vim)?,
            "split" | "vs" | "vsplit" => self.set_mode(ViewMode::Split)?,
            "only" | "read" => self.set_mode(ViewMode::Read)?,
            "u" | "undo" => self.history_edit(false)?,
            "red" | "redo" => self.history_edit(true)?,
            "" => {}
            s => {
                if let Ok(n) = s.parse::<usize>()
                    && n > 0
                {
                    self.remember();
                    self.goto(n, 1)?
                } else {
                    self.notice = format!("未知命令 :{s}")
                }
            }
        }
        Ok(())
    }
    fn ex_key(&mut self, code: Key, m: KeyModifiers) -> Result {
        let Some(s) = &mut self.keys.ex else {
            return Ok(());
        };
        match code {
            Key::Escape => self.keys.ex = None,
            Key::Enter => {
                let cmd = self.keys.ex.take().unwrap_or_default();
                self.execute_ex(&cmd)?;
            }
            Key::Backspace => {
                if s.pop().is_none() {
                    self.keys.ex = None
                }
            }
            Key::KeyU if m.control => s.clear(),
            Key::Space if s.len() < 120 => s.push(' '),
            Key::Digit1 if m.shift && s.len() < 120 => s.push('!'),
            _ if s.len() < 120 && !m.meta && !m.control && !m.alt => {
                if let desktop::LogicalKey::Character(c) = code.us_logical_key() {
                    s.push_str(&c)
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn keyboard(&mut self, key: Key, m: KeyModifiers, at: Duration) -> Result<bool> {
        use Key::*;
        if self.composing() {
            return Ok(false);
        }
        if self.keys.ex.is_some() {
            self.ex_key(key, m)?;
            return Ok(true);
        }
        if key == Shift {
            return Ok(false);
        }
        let prompt = self.field.is_some() && !self.writing();
        let insert = self.source_focused()
            && self
                .field
                .as_ref()
                .is_some_and(|f| f.vim_mode() == VimMode::Insert);
        let normal = self.keys.vim && !insert && !prompt;
        if !prompt && key == Tab && !m.meta && (m.control || m.alt || !insert) {
            self.keys.set_prefix(Prefix::None, at);
            if m.control {
                self.cycle_buffer(m.shift)?
            } else {
                self.cycle_focus(m.shift)?
            }
            return Ok(true);
        }
        if self.keys.prefix == Prefix::Window && !m.meta && !m.alt {
            self.keys.set_prefix(Prefix::None, at);
            match key {
                KeyH | KeyK => self.move_focus(true, false)?,
                KeyJ | KeyL => self.move_focus(false, false)?,
                KeyW => self.cycle_focus(m.shift)?,
                KeyQ => self.close_buffer(false)?,
                KeyV | KeyS => self.set_mode(ViewMode::Split)?,
                KeyO => self.set_mode(if self.can_write() {
                    ViewMode::Write
                } else {
                    ViewMode::Read
                })?,
                Equal | Comma | Period if self.mode == ViewMode::Split => {
                    let direction = if self.source_focused() { 1. } else { -1. };
                    self.split_ratio = match key {
                        Equal => 0.5,
                        Comma => (self.split_ratio - direction * 0.05).clamp(0.28, 0.72),
                        _ => (self.split_ratio + direction * 0.05).clamp(0.28, 0.72),
                    };
                    self.layout_regions()?;
                }
                _ => {}
            }
            return Ok(true);
        }
        if m.control && !m.meta && !m.alt && !prompt {
            match key {
                KeyF | KeyB | KeyD | KeyU | KeyE | KeyY
                    if self.mode == ViewMode::Split && self.reading_focus() =>
                {
                    self.key(key, m, at)?
                }
                KeyO if normal => self.history(false)?,
                KeyI if normal => self.history(true)?,
                KeyW if normal => self.keys.set_prefix(Prefix::Window, at),
                KeyH | KeyK if normal => self.move_focus(true, false)?,
                KeyL | KeyJ if normal => self.move_focus(false, false)?,
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if m.alt || m.control || m.meta {
            return Ok(false);
        }
        if self.keys.prefix != Prefix::None {
            let prefix = self.keys.prefix;
            self.keys.set_prefix(Prefix::None, at);
            match (prefix, key) {
                (Prefix::Leader, KeyF) => self.keys.set_prefix(Prefix::Files, at),
                (Prefix::Leader, KeyS) => self.keys.set_prefix(Prefix::Search, at),
                (Prefix::Leader, KeyB) => self.keys.set_prefix(Prefix::Buffers, at),
                (Prefix::Leader, Space) | (Prefix::Files, KeyF) => self.show_picker(Kind::Files)?,
                (Prefix::Search, KeyG) => self.show_picker(Kind::Grep)?,
                (Prefix::Buffers, KeyB) => self.show_picker(Kind::Buffers)?,
                (Prefix::Buffers, KeyD) => self.close_buffer(false)?,
                (Prefix::Leader, KeyE) => self.act(Action::Sidebar)?,
                (Prefix::Leader, KeyW) => self.act(Action::Save)?,
                _ => {}
            }
            return Ok(true);
        }
        if normal {
            match key {
                Space if !m.shift => {
                    self.keys.set_prefix(Prefix::Leader, at);
                    return Ok(true);
                }
                Semicolon if m.shift => {
                    self.keys.ex = Some(String::new());
                    self.notice.clear();
                    return Ok(true);
                }
                KeyH | KeyL if m.shift => {
                    self.cycle_buffer(key == KeyH)?;
                    return Ok(true);
                }
                _ => {}
            }
        }
        if self.view.focus_nav && !prompt {
            if matches!(key, KeyG | Home | End) && !self.view.nav.is_empty() {
                let last = key == End || (key == KeyG && m.shift);
                self.view.nav_cursor = if last { self.view.nav.len() - 1 } else { 0 };
                self.view.nav_top = self.view.nav_cursor;
            } else if matches!(key, Escape | KeyL | ArrowRight) {
                self.focus_pane(if self.writing() {
                    Pane::Source
                } else {
                    Pane::Preview
                })?;
            } else {
                self.key(key, m, at)?;
            }
            return Ok(true);
        }
        if self.keys.notes_focus {
            match key {
                Escape => self.focus_pane(Pane::Source)?,
                KeyJ | ArrowDown => self.desk.scroll += 36.,
                KeyK | ArrowUp => self.desk.scroll = (self.desk.scroll - 36.).max(0.),
                KeyH | ArrowLeft
                    if matches!(
                        self.desk.panel,
                        Some(crate::writing::Panel::Reference { .. })
                    ) =>
                {
                    self.act(Action::RefStep(-1))?
                }
                KeyL | ArrowRight
                    if matches!(
                        self.desk.panel,
                        Some(crate::writing::Panel::Reference { .. })
                    ) =>
                {
                    self.act(Action::RefStep(1))?
                }
                Enter => self.act(Action::Accept)?,
                _ => {}
            }
            return Ok(true);
        }
        if self.reading_focus() && self.mode == ViewMode::Split {
            if key == Escape && self.view.read_mode() == ReadMode::Normal {
                self.focus_pane(Pane::Source)?
            } else if key == KeyI {
                let (line, col) = self.view.read_position();
                self.focus_pane(Pane::Source)?;
                if let Some(f) = &mut self.field {
                    f.set_position(line, col)?;
                    f.enter_insert()?
                }
            } else {
                self.key(key, m, at)?
            }
            return Ok(true);
        }
        if normal && self.source_focused() && key == Slash {
            self.act(Action::Find)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn quit(&mut self) {
        if !self.protect_draft() {
            if self.any_dirty() {
                self.notice = "其他缓冲区尚未保存 · Space b b 查看".into()
            } else {
                self.commands.push(Cmd::Close)
            }
        }
    }
}

impl App {
    pub fn prefix_help(&self) -> Option<&'static str> {
        Some(match self.keys.prefix {
            Prefix::None => return None,
            Prefix::Leader => {
                "空格     f  文件      s  搜索      b  缓冲区      e  目录      w  保存"
            }
            Prefix::Files => "空格 f     f  查找文件",
            Prefix::Search => "空格 s     g  搜索缓冲区",
            Prefix::Buffers => "空格 b     b  列出缓冲区      d  关闭当前",
            Prefix::Window => "Ctrl W     h j k l 移动    v 分栏    o 单栏    < > 调宽    = 均分",
        })
    }
}
