mod buffers;
mod keys;
use crate::{
    appearance::{Materials, Regions, Skin, ViewMode},
    canvas::*,
    field::{Field, Mode},
    preview::{Action, Preview, ScrollMotion, TOP},
    reuse,
    source::{Body, Loaded, Request, Target, Worker},
};
use crate::{
    field::VimMode,
    finder::{Finder, Kind},
    preview::ReadMode,
};
use keys::{Keys, Pane};
use oxiview::{
    Point, Rect, Size,
    desktop::{self, KeyCode as Key, KeyModifiers, PlatformCommand as Cmd, WindowEvent as Event},
    text::TextSystem,
    window::{Application, FrameTiming, PaintedScene, Scheduler},
};
use std::{process::Command, sync::mpsc, time::Duration};

fn contains(r: Rect, p: Point) -> bool {
    let [l, t, r, b] = r.edges();
    p.x() >= l && p.y() >= t && p.x() < r && p.y() < b
}

pub struct App {
    pub keys: Keys,
    pub finder: Option<Finder>,
    book: buffers::Book,
    pub view: Preview,
    pub(crate) motion: ScrollMotion,
    pub skin: Skin,
    pub mode: ViewMode,
    pub split_ratio: f64,
    divider_drag: Option<f64>,
    resize_cursor: bool,
    pub materials: Materials,
    pub regions: Regions,
    pub initial_mode: Option<ViewMode>,
    pub menu: bool,
    pub menu_index: usize,
    // Reading or finding in a draft must not lose its selection or undo stack.
    parked: Option<Field>,
    editor_writable: bool,
    preview_revision: u64,
    pub desk: crate::writing::Desk,
    pub size: Size,
    pub dark: bool,
    pub palettes: [Palette; 2],
    pub fixed_theme: bool,
    pub field: Option<Field>,
    pub notice: String,
    pub busy: bool,
    pub watch: bool,
    pub help: bool,
    pub req: Request,
    pub editor: Option<String>,
    pub pointer: Option<Point>,
    pub commands: Vec<Cmd>,
    pub text: Option<TextSystem>,
    pub server: Option<reuse::Server>,
    inbox: Option<mpsc::Receiver<Target>>,
    #[cfg(target_os = "macos")]
    pub documents: Option<mpsc::Receiver<std::path::PathBuf>>,
    worker: Option<Worker>,
    serial: u64,
    reset: bool,
    drag: Option<Point>,
    g: Option<Duration>,
}
impl Default for App {
    fn default() -> Self {
        Self {
            keys: Keys::default(),
            finder: None,
            book: Default::default(),
            view: Preview::new(),
            motion: ScrollMotion::default(),
            skin: Skin::default(),
            mode: ViewMode::Read,
            split_ratio: 0.435,
            divider_drag: None,
            resize_cursor: false,
            materials: Materials::default(),
            regions: Regions::default(),
            initial_mode: None,
            menu: false,
            menu_index: 0,
            parked: None,
            editor_writable: false,
            preview_revision: 0,
            desk: Default::default(),
            size: crate::INITIAL_SIZE,
            dark: false,
            palettes: [Palette::new(false), Palette::new(true)],
            fixed_theme: false,
            field: None,
            notice: String::new(),
            busy: false,
            watch: true,
            help: false,
            req: Request::default(),
            editor: None,
            pointer: None,
            commands: Vec::new(),
            text: None,
            server: None,
            inbox: None,
            #[cfg(target_os = "macos")]
            documents: None,
            worker: None,
            serial: 0,
            reset: true,
            drag: None,
            g: None,
        }
    }
}
impl App {
    pub fn writing(&self) -> bool {
        self.field.as_ref().is_some_and(Field::writing)
    }
    fn draft(&self) -> Option<&Field> {
        self.field
            .as_ref()
            .filter(|f| f.writing())
            .or(self.parked.as_ref())
    }

    pub fn dirty(&self) -> bool {
        self.draft().is_some_and(Field::dirty)
    }

    pub fn can_write(&self) -> bool {
        if self.draft().is_some() {
            self.editor_writable
        } else {
            self.view.can_write()
        }
    }

    pub fn can_split(&self) -> bool {
        self.draft().is_some()
            || matches!(self.view.body(),Some(Body::Rich(_,source,_)) if source.len() <= 512 * 1024)
    }

    fn composing(&self) -> bool {
        self.field.as_ref().is_some_and(Field::marked)
    }

    pub fn set_skin(&mut self, skin: Skin) {
        if skin == self.skin {
            return;
        }
        self.refresh_draft();
        self.divider_drag = None;
        self.motion.cancel();
        self.skin = skin;
        self.view.skin = skin;
        self.view.sidebar = !self.view.nav.is_empty()
            && (skin == Skin::Islet
                || self.view.target().is_some_and(|t| t.project.is_some())
                || matches!(self.view.body(), Some(Body::Grid(_))));
        if self.view.focus_nav
            && self.writing()
            && let Err(e) = self.focus_pane(Pane::Source)
        {
            self.notice = e.to_string()
        }
        self.view.focus_nav = false;
        self.view.invalidate();
        if let Err(e) = self.layout_regions() {
            self.notice = e.to_string()
        }
    }

    fn protect_draft(&mut self) -> bool {
        if self.composing() {
            self.notice = "请先完成输入法组字".into();
            return true;
        }
        if self.dirty() {
            self.notice = "草稿尚未保存 · ⌘S 保存 · ⇧Esc 放弃".into();
            return true;
        }
        false
    }

    // Keep the source and rendered rows on one revision. Never publish IME preedit.
    fn refresh_draft(&mut self) {
        let Some(field) = self.field.as_ref().filter(|f| f.writing()) else {
            return;
        };
        if self.preview_revision == field.revision() {
            return;
        }
        self.preview_revision = field.revision();
        self.render_source(field.value());
    }

    fn render_source(&mut self, source: String) {
        let Some(Loaded {
            body: Body::Rich(_, _, format),
            target,
            label,
        }) = &self.view.doc
        else {
            return;
        };
        let parsed = peeknib_format::parse(*format, &source, &label.to_ascii_lowercase());
        let doc = Loaded {
            target: target.clone(),
            label: label.clone(),
            body: Body::Rich(parsed, source, *format),
        };
        self.view.install(doc, false, 0);
    }

    pub fn set_mode(&mut self, target: ViewMode) -> Result {
        if self.composing() {
            self.notice = "请先完成输入法组字".into();
            return Ok(());
        }
        if self.busy {
            return Ok(());
        }
        if self.field.is_some() && !self.writing() {
            self.dismiss()
        }
        if target == self.mode {
            return Ok(());
        }
        if target == ViewMode::Write && !self.can_write() {
            self.notice = "写作仅支持不超过 512 KiB 的本地 Markdown 和文本文件".into();
            return Ok(());
        }
        if target == ViewMode::Split && !self.can_split() {
            self.notice = "对照仅支持不超过 512 KiB 的文本类文件".into();
            return Ok(());
        }
        if self.writing()
            && !self.source_focused()
            && let Some(f) = &mut self.field
        {
            f.resume()?;
        }
        self.keys.clear_transient();
        self.view.clear_selection();
        self.notice.clear();
        self.help = false;
        self.view.focus_nav = false;
        self.drag = None;
        self.divider_drag = None;
        let was_writing = self.writing();
        let resuming = self.parked.is_some();
        if was_writing {
            self.refresh_draft()
        }
        if target == ViewMode::Read {
            if let Some(f) = self.field.as_mut() {
                let first = f.first_line(self.size)?;
                f.suspend()?;
                self.commands.push(Cmd::TextInput(None));
                self.parked = self.field.take();
                if self.view.first_line() != first {
                    self.view.jump_line(first);
                }
            }
            self.desk.panel = None;
        } else if let Some(field) = &mut self.parked {
            field.resume()?;
            self.field = self.parked.take();
        } else if !was_writing {
            let Some(Body::Rich(_, text, _)) = self.view.body() else {
                return Ok(());
            };
            let line = self.view.line();
            let pos = if line <= 1 {
                0
            } else {
                text.match_indices('\n')
                    .nth(line - 2)
                    .map_or(text.len(), |(pos, _)| pos + 1)
            };
            let mut field = Field::new(Mode::Write, text, self.palettes[self.dark as usize], pos)?;
            field.set_vim(self.keys.vim)?;
            if self.keys.vim {
                let (line, col) = self.view.read_position();
                if col > 1 {
                    field.set_position(line, col)?
                }
            }
            self.editor_writable = self.view.can_write();
            self.preview_revision = field.revision();
            if self.editor_writable
                && let Some(target) = self.view.target()
            {
                self.desk.stats = crate::stats::Stats::start(target, self.desk.waker.clone());
            }
            self.field = Some(field);
        }
        self.motion.cancel();
        self.mode = target;
        self.view.mode = target;
        self.view.invalidate();
        self.layout_regions()?;
        if let Some(f) = self.field.as_mut() {
            if !was_writing {
                f.scroll_to_line(self.size, self.view.first_line())?;
            }
            if self.mode == ViewMode::Split && !resuming && self.view.line() != f.caret_line() {
                self.view.reveal_line(f.caret_line());
            }
        }
        Ok(())
    }

    fn request(&mut self, reset: bool) {
        self.motion.cancel();
        self.reset = reset;
        self.serial += 1;
        self.req.zoom = if reset { 1. } else { self.view.zoom as f32 };
        if let Some(worker) = &self.worker {
            self.busy = worker.send.send((self.serial, self.req.clone())).is_ok();
            self.notice = if self.busy {
                String::new()
            } else {
                "Loader stopped".into()
            };
        }
    }
    // A background sender cannot displace a draft. Explicit opens within
    // this window may park a draft and resume it later.
    fn open(&mut self, target: Target) {
        if self.protect_draft() || self.finder.is_some() {
            return;
        }
        if let Err(e) = self.open_buffer(target) {
            self.notice = e.to_string()
        }
    }
    #[cfg(target_os = "macos")]
    fn open_documents(&mut self) -> Result<bool> {
        // The loader coalesces pending requests. Wait for each new buffer to
        // finish loading before starting the next file from a Finder selection.
        let mut changed = false;
        while !self.busy && !self.composing() && self.finder.is_none() && self.desk.panel.is_none()
        {
            let Some(path) = self.documents.as_ref().and_then(|rx| rx.try_recv().ok()) else {
                break;
            };
            self.open_buffer(Target::file(path))?;
            changed = true;
        }
        Ok(changed)
    }

    fn poll(&mut self) -> bool {
        let mut changed = self.desk.poll();
        while let Some(target) = self.inbox.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.open(target);
            changed = true;
        }
        while let Some((id, result)) = self.worker.as_ref().and_then(|w| w.results.try_recv().ok())
        {
            if id != self.serial {
                continue;
            }
            self.busy = false;
            changed = true;
            // Reattaching a watcher to an unchanged buffer must not reset
            // the cursor or an in-progress visual selection.
            if !self.reset
                && self.draft().is_none()
                && let (
                    Some(Body::Rich(_, old, _)),
                    Ok(Loaded {
                        body: Body::Rich(_, new, _),
                        ..
                    }),
                ) = (self.view.body(), &result)
                && old == new
            {
                continue;
            }
            if let Some(f) = self.draft() {
                let unchanged =
                    matches!(&result,Ok(Loaded{body:Body::Rich(_,s,_),..}) if s==f.original());
                if unchanged {
                    if !self.dirty() {
                        self.notice.clear()
                    }
                    continue;
                }
                if self.dirty() || self.composing() || self.writing() && self.editor_writable {
                    self.notice = "磁盘文件有变动 · 已保留当前草稿".into();
                    continue;
                }
                if result.is_ok() {
                    if self.writing() {
                        self.initial_mode = Some(self.mode);
                        self.dismiss();
                        self.mode = ViewMode::Read;
                    }
                    self.parked = None;
                }
            }
            match result {
                Err(e) => {
                    // Keep the last usable buffer when an explicit open fails.
                    if self.reset {
                        self.view = Preview::new();
                        if let Err(restore_error) = self.restore_failed_open() {
                            self.notice = format!("{e} · {restore_error}");
                            continue;
                        }
                    }
                    self.notice = e;
                }
                Ok(doc) => {
                    self.req.target = doc.target.clone();
                    if let Body::Image(page) = &doc.body {
                        self.req.page = page.index
                    }
                    self.notice = match &doc.body {
                        Body::Rich(d, ..) => d.warning.clone().unwrap_or_default(),
                        _ => String::new(),
                    };
                    self.view.skin = self.skin;
                    self.view.mode = self.mode;
                    self.motion.cancel();
                    self.view.install(doc, self.reset, self.req.table);
                    self.reset = false;
                    if let Some(mode) = self.initial_mode.take()
                        && let Err(e) = self.set_mode(mode)
                    {
                        self.notice = e.to_string()
                    }
                }
            }
        }
        changed
    }
    fn dismiss(&mut self) {
        if self.field.take().is_some() {
            self.commands.push(Cmd::TextInput(None))
        }
        self.help = false;
        self.menu = false;
        self.divider_drag = None;
        self.desk.panel = None;
    }
    pub fn start_field(&mut self, mode: Mode) -> Result {
        if mode == Mode::Write {
            return self.set_mode(ViewMode::Write);
        }
        if self.busy || self.view.doc.is_none() || self.composing() {
            return Ok(());
        }
        self.motion.cancel();
        let origin = self.here();
        self.set_mode(ViewMode::Read)?;
        self.book.origin = Some(origin);
        self.view.focus_nav = false;
        let mode = if self.view.image() { Mode::Jump } else { mode };
        let text = if mode == Mode::Jump {
            ""
        } else if matches!(self.view.body(), Some(Body::Grid(_))) {
            self.req.filter.as_str()
        } else {
            &self.view.query
        };
        let mut field = Field::new(mode, text, self.palettes[self.dark as usize], 0)?;
        field.layout(self.size)?;
        self.field = Some(field);
        self.notice.clear();
        Ok(())
    }

    fn finish(&mut self, discard: bool) -> Result {
        if self.field.is_some() && !self.writing() {
            self.dismiss();
            self.book.origin = None;
            self.notice.clear();
            return Ok(());
        }
        if !discard && self.protect_draft() {
            return Ok(());
        }
        if self.writing() {
            self.set_mode(ViewMode::Read)?;
        }
        if discard && let Some(f) = self.parked.take() {
            self.render_source(f.original().to_owned());
        }
        self.request(false);
        Ok(())
    }
    fn submit(&mut self) {
        let Some(field) = self.field.take() else {
            return;
        };
        self.commands.push(Cmd::TextInput(None));
        let value = field.value();
        let origin = self.book.origin.take();
        if field.mode == Mode::Jump {
            if let Ok(n) = value.trim().parse::<usize>()
                && n > 0
            {
                if let Some(origin) = origin {
                    self.record(origin)
                }
                match self.view.body() {
                    Some(Body::Image(page)) => {
                        self.req.page = (n - 1).min(page.pages - 1);
                        self.request(false)
                    }
                    _ => self.motion.navigate(&mut self.view, |v| v.jump_line(n)),
                }
            } else {
                self.notice = "Enter a positive number".into()
            }
        } else if matches!(self.view.body(), Some(Body::Grid(_))) {
            self.req.filter = value;
            self.view.y = 0.;
            self.request(false);
        } else {
            self.motion
                .navigate(&mut self.view, |v| v.find(value, true));
            if self.view.matches.is_empty() && !self.view.query.is_empty() {
                self.notice = "No matching rows".into()
            } else if !self.view.query.is_empty()
                && let Some(origin) = origin
            {
                self.record(origin)
            }
        }
    }
    fn navigate(&mut self, i: usize) -> Result {
        let Some(entry) = self.view.nav.get(i) else {
            return Ok(());
        };
        let index = entry.index;
        self.focus_pane(if self.writing() {
            Pane::Source
        } else {
            Pane::Preview
        })?;
        if let Some(project) = self.req.target.project.clone() {
            let Some(path) = project.chapters.get(i) else {
                return Ok(());
            };
            self.open_buffer(Target {
                path: path.clone(),
                project: Some(project),
                ..Default::default()
            })?
        } else if matches!(self.view.body(), Some(Body::Grid(_))) {
            self.view.nav_cursor = i;
            self.req.table = i;
            self.req.filter.clear();
            self.view.x = 0.;
            self.view.y = 0.;
            self.request(false)
        } else {
            self.remember();
            self.view.nav_cursor = i;
            if let Some(field) = self.field.as_mut().filter(|f| f.writing()) {
                self.view.jump(index);
                field.set_line(self.view.line())?;
            } else {
                self.motion.navigate(&mut self.view, |v| v.jump(index));
            }
        }
        Ok(())
    }
    fn external(&mut self) {
        let Some(target) = self.view.target().filter(|t| t.local()) else {
            self.notice = "No file on disk".into();
            return;
        };
        let command = self
            .editor
            .clone()
            .or_else(|| std::env::var("VISUAL").ok())
            .or_else(|| std::env::var("EDITOR").ok());
        let default_editor = if cfg!(target_os = "macos") {
            "open -t"
        } else if cfg!(windows) {
            "notepad"
        } else {
            "xdg-open"
        };
        let Some(mut parts) =
            shlex::split(command.as_deref().unwrap_or(default_editor)).filter(|v| !v.is_empty())
        else {
            self.notice = "Invalid editor command".into();
            return;
        };
        let mut cmd = Command::new(parts.remove(0));
        let mut supplied = false;
        let line = self
            .field
            .as_ref()
            .filter(|f| f.writing())
            .map_or_else(|| self.view.line(), Field::caret_line)
            .to_string();
        for part in parts {
            supplied |= part.contains("{file}");
            cmd.arg(
                part.replace("{line}", &line)
                    .replace("{file}", &target.path.to_string_lossy()),
            );
        }
        if !supplied {
            cmd.arg(&target.path);
        }
        match cmd.spawn() {
            Err(e) => self.notice = format!("Could not launch editor · {e}"),
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                self.notice = "Opened external editor".into()
            }
        }
    }
    fn toggle_menu(&mut self) -> Result {
        if self.composing() {
            return Ok(());
        }
        let has_input = !self.writing() || self.source_focused();
        if let Some(field) = &mut self.field {
            if self.menu && has_input {
                field.resume()?
            } else {
                field.suspend()?;
                self.commands.push(Cmd::TextInput(None));
            }
        }
        if !self.menu {
            self.refresh_draft();
        }
        self.divider_drag = None;
        self.motion.cancel();
        self.menu = !self.menu;
        self.menu_index = 0;
        self.help = false;
        self.drag = None;
        Ok(())
    }

    fn act(&mut self, action: Action) -> Result {
        use Action::*;
        if self.composing() {
            return Ok(());
        }
        if !matches!(action, Page(_) | Nav(_)) {
            self.motion.cancel();
        }
        if action == Reject && self.keys.notes_focus {
            self.focus_pane(Pane::Source)?;
        }
        match action {
            VimToggle => self.set_vim(!self.keys.vim)?,
            FilePicker => self.show_picker(Kind::Files)?,
            Grep => self.show_picker(Kind::Grep)?,
            Buffers => self.show_picker(Kind::Buffers)?,
            Back | Forward => self.history(action == Forward)?,
            BufferNext | BufferPrev => self.cycle_buffer(action == BufferPrev)?,
            Undo | Redo => self.history_edit(action == Redo)?,
            Menu => self.toggle_menu()?,
            Read => self.set_mode(ViewMode::Read)?,
            Split => self.set_mode(ViewMode::Split)?,
            Skin => {
                let skin = match self.skin {
                    crate::appearance::Skin::Porcelain => crate::appearance::Skin::Islet,
                    crate::appearance::Skin::Islet => crate::appearance::Skin::Porcelain,
                };
                self.set_skin(skin);
                if let Err(e) = crate::appearance::save_skin(skin) {
                    self.notice = format!("无法保存皮肤偏好 · {e}")
                }
            }
            Focus | Reference | Continue | Analyze | Accept | Retry | Reject | RefStep(_) => {
                if self.can_write() {
                    self.writing_action(action)?;
                    if self.keys.notes_focus && self.desk.panel.is_none() {
                        self.focus_pane(Pane::Source)?;
                    }
                    self.layout_regions()?;
                    if action == Accept {
                        self.refresh_draft();
                        if let Some(field) = &self.field {
                            self.view.reveal_line(field.caret_line())
                        }
                    }
                }
            }
            Open => self
                .commands
                .push(Cmd::FilePanel(desktop::FilePanelRequest {
                    id: desktop::RequestId(1),
                    kind: desktop::FilePanelKind::Open,
                })),
            Find => self.start_field(Mode::Find)?,
            Jump => self.start_field(Mode::Jump)?,
            Write => self.start_field(Mode::Write)?,
            Save => {
                if self.editor_writable
                    && let Some(f) = self
                        .field
                        .as_mut()
                        .filter(|f| f.writing())
                        .or(self.parked.as_mut())
                    && let Some(target) = self.view.target()
                {
                    let delta = f.counts().1;
                    self.notice = match f.save(&target.path) {
                        Ok(_) => {
                            self.desk.stats.saved(delta);
                            "Saved".into()
                        }
                        Err(e) => e.to_string(),
                    };
                }
            }
            Cancel => self.finish(false)?,
            Theme => {
                self.dark = !self.dark;
                self.fixed_theme = true;
                self.view.invalidate();
                self.layout_regions()?;
            }
            Sidebar => {
                if self.view.focus_nav {
                    self.focus_pane(if self.writing() {
                        Pane::Source
                    } else {
                        Pane::Preview
                    })?;
                }
                self.refresh_draft();
                self.view.sidebar = !self.view.sidebar;
                self.view.focus_nav = false;
                self.layout_regions()?;
            }
            Nav(i) => self.navigate(i)?,
            Row(i) => {
                self.view.active = i;
                self.view.focus_nav = false;
                if self.mode == ViewMode::Split
                    && let Some(f) = &mut self.field
                {
                    f.set_line(self.view.line())?;
                }
            }
            Fold(i) => self.view.fold(i),
            External => self.external(),
            Help => {
                self.help = !self.help;
                if let Some(field) = &mut self.field {
                    field.suspend()?;
                    self.commands.push(Cmd::TextInput(None));
                }
            }
            Zoom(dir) => {
                let image = self.view.image();
                self.view.zoom = if dir == 0 {
                    1.
                } else {
                    (self.view.zoom * 1.2f64.powi(dir)).clamp(
                        if image { 0.1 } else { 0.65 },
                        if image { 16. } else { 2.5 },
                    )
                };
                if dir == 0 {
                    self.view.x = 0.;
                    if image {
                        self.view.y = 0.
                    }
                }
                self.view.invalidate();
                if image
                    && self
                        .view
                        .doc
                        .as_ref()
                        .is_some_and(|d| matches!(d.label.as_str(), "PDF" | "SVG"))
                {
                    self.request(false)
                }
            }
            Page(dir) => {
                if let Some(Body::Image(p)) = self.view.body() {
                    let current = p.index;
                    self.req.page = self
                        .req
                        .page
                        .saturating_add_signed(dir as isize)
                        .min(p.pages - 1);
                    self.view.x = 0.;
                    self.view.y = 0.;
                    if self.req.page != current || self.busy {
                        self.request(false)
                    }
                } else {
                    let dy = (self.view.view_height - 32.).max(30.) * dir as f64;
                    self.motion.by(&mut self.view, 0., dy, false);
                }
            }
            Grid => self.view.grid = !self.view.grid,
        }
        Ok(())
    }
    fn key(&mut self, key: Key, m: KeyModifiers, now: Duration) -> Result {
        use Action::*;
        use Key::*;
        if self.help {
            self.help = false;
            return Ok(());
        }
        let cmd = m.meta || m.control;
        let double_g = key == KeyG
            && !m.shift
            && self
                .g
                .take()
                .is_some_and(|t| now.saturating_sub(t) < Duration::from_millis(700));
        self.g = None;
        // Only preview events reach this point. Keep Ctrl navigation out of
        // native text input, including the search box and the source pane.
        if m.control && !m.meta && !m.alt && !m.shift {
            match key {
                KeyF => return self.act(Page(1)),
                KeyB => return self.act(Page(-1)),
                KeyD | KeyU => {
                    let half = self.view.view_height * 0.5;
                    self.motion.by(
                        &mut self.view,
                        0.,
                        if key == KeyD { half } else { -half },
                        false,
                    );
                    return Ok(());
                }
                KeyE | KeyY => {
                    self.motion.by(
                        &mut self.view,
                        0.,
                        if key == KeyE { 32. } else { -32. },
                        false,
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
        if self.reading_focus()
            && self.keys.vim
            && !m.control
            && !m.meta
            && !m.alt
            && !self.view.image()
        {
            let visual = self.view.read_mode() != ReadMode::Normal;
            if visual && key == Escape {
                self.view.clear_selection();
                self.notice.clear();
                return Ok(());
            }
            if visual && matches!(key, KeyY | KeyC) {
                self.copy_read_selection();
                return Ok(());
            }
            if m.shift
                && matches!(key, Digit8 | Digit3)
                && let Some(word) = self.view.read_word()
            {
                self.remember();
                self.view.find(word, false);
                self.motion
                    .navigate(&mut self.view, |v| v.next(key == Digit3));
                return Ok(());
            }
            if (!matches!(key, KeyG | Home | End) || visual && (double_g || m.shift))
                && self.view.read_key(key, m.shift)
            {
                self.notice.clear();
                self.motion.cancel();
                return Ok(());
            }
        }
        if (key == KeyG && (double_g || m.shift)
            || matches!(key, Home | End)
            || (key == KeyN && !self.view.matches.is_empty()))
            && !self.view.focus_nav
        {
            self.remember();
        }
        let dirty = key == Key::Escape && self.dirty();
        let v = &mut self.view;
        if v.focus_nav
            && !v.nav.is_empty()
            && matches!(key, KeyJ | KeyK | ArrowDown | ArrowUp | Enter)
        {
            let i = v.nav_cursor;
            if key == Enter {
                return self.act(Nav(i));
            }
            v.nav_cursor = if matches!(key, KeyJ | ArrowDown) {
                (i + 1).min(v.nav.len() - 1)
            } else {
                i.saturating_sub(1)
            };
            let cap = ((self.regions.sidebar.size().height() - 48.) / 30.).max(1.) as usize;
            v.nav_top = v
                .nav_top
                .min(v.nav_cursor)
                .max((v.nav_cursor + 1).saturating_sub(cap));
            return Ok(());
        }
        match key {
            Escape if !v.query.is_empty() || !self.req.filter.is_empty() => {
                v.find(String::new(), false);
                self.notice.clear();
                if !self.req.filter.is_empty() {
                    self.req.filter.clear();
                    self.request(false)
                }
            }
            Escape if m.shift && dirty => self.finish(true)?,
            Escape if dirty => self.set_mode(ViewMode::Write)?,
            Escape | KeyQ => self.quit(),
            KeyS if !cmd => self.act(Action::Skin)?,
            KeyV if !cmd => self.act(Split)?,
            KeyO => self.act(Open)?,
            KeyI if !cmd => {
                self.act(Write)?;
                if self.keys.vim
                    && let Some(f) = &mut self.field
                {
                    f.enter_insert()?
                }
            }
            KeyE => self.act(External)?,
            KeyR if !self.req.target.path.as_os_str().is_empty() => {
                if !self.protect_draft() {
                    self.request(self.view.doc.is_none())
                }
            }
            KeyT => self.act(Theme)?,
            KeyB => self.act(Sidebar)?,
            Tab if !cmd => {
                if !v.nav.is_empty() {
                    v.sidebar = true;
                    v.focus_nav = !v.focus_nav;
                    self.layout_regions()?;
                    if self.regions.sidebar.size().width() == 0. {
                        self.view.focus_nav = false;
                    }
                }
            }
            Slash if m.shift => self.act(Action::Help)?,
            Slash | KeyF => self.act(Find)?,
            KeyL if cmd => self.act(Jump)?,
            KeyN => self.motion.navigate(v, |v| v.next(m.shift)),
            KeyJ | ArrowDown => self.motion.by(v, 0., 32., false),
            KeyK | ArrowUp => self.motion.by(v, 0., -32., false),
            KeyH | ArrowLeft => self.motion.by(v, -64., 0., false),
            KeyL | ArrowRight => self.motion.by(v, 64., 0., false),
            Space => self.act(Page(if m.shift { -1 } else { 1 }))?,
            PageDown | BracketRight => self.act(Page(1))?,
            PageUp | BracketLeft => self.act(Page(-1))?,
            KeyG if m.shift => self.motion.edge(v, true),
            End => self.motion.edge(v, true),
            KeyG if double_g => self.motion.edge(v, false),
            KeyG => self.g = Some(now),
            Home => self.motion.edge(v, false),
            KeyZ | Enter => {
                if let Some(Body::Rich(d, ..)) = v.body()
                    && d.rows.get(v.active).is_some_and(|r| r.fold_end.is_some())
                {
                    self.motion.cancel();
                    v.fold(v.active)
                }
            }
            KeyY | KeyC => {
                if let Some(Body::Rich(d, ..)) = v.body()
                    && let Some(row) = d.rows.get(v.active)
                {
                    let text = row.path.clone().unwrap_or_else(|| row.text());
                    self.keys.register = Some((text.clone(), row.path.is_none()));
                    self.commands
                        .push(Cmd::Clipboard(desktop::ClipboardRequest::Write {
                            id: desktop::RequestId(2),
                            text,
                        }));
                    self.notice = if row.path.is_some() {
                        "Copied path"
                    } else {
                        "Copied row"
                    }
                    .into();
                }
            }
            Equal | NumpadAdd => self.act(Zoom(1))?,
            Minus | NumpadSubtract => self.act(Zoom(-1))?,
            Digit0 => self.act(Zoom(0))?,
            KeyA if v.image() => self.act(Grid)?,
            _ => {}
        }
        Ok(())
    }
    fn menu_event(&mut self, e: &Event) -> Result<bool> {
        match e {
            Event::Key {
                code,
                modifiers,
                pressed: true,
                ..
            } => {
                let items = self.menu_items();
                if let Some(action) = crate::bindings::action(*code, *modifiers)
                    && items.iter().any(|i| i.2 == action)
                {
                    self.toggle_menu()?;
                    self.act(action)?;
                    return Ok(true);
                }
                let n = items.len().max(1);
                match code {
                    Key::KeyN | Key::KeyJ if modifiers.control => {
                        self.menu_index = (self.menu_index + 1) % n
                    }
                    Key::KeyP | Key::KeyK if modifiers.control => {
                        self.menu_index = (self.menu_index + n - 1) % n
                    }
                    Key::ArrowDown => self.menu_index = (self.menu_index + 1) % n,
                    Key::ArrowUp => self.menu_index = (self.menu_index + n - 1) % n,
                    Key::Enter => {
                        let action = items.get(self.menu_index).map(|item| item.2);
                        self.toggle_menu()?;
                        if let Some(a) = action {
                            self.act(a)?
                        }
                    }
                    Key::Escape => self.toggle_menu()?,
                    Key::KeyK if modifiers.control || modifiers.meta => self.toggle_menu()?,
                    _ => return Ok(false),
                }
            }
            Event::PointerButton {
                position,
                pressed: true,
                button: desktop::PointerButton::Primary,
                ..
            } => {
                let action = self.view.hits.hit(position.x(), position.y());
                self.toggle_menu()?;
                if let Some(a) = action
                    && self.menu_items().iter().any(|item| item.2 == a)
                {
                    self.act(a)?
                }
            }
            Event::PointerMoved { position, .. } => {
                self.pointer = Some(*position);
                let hit = self.view.hits.hit(position.x(), position.y());
                if let Some(i) = self
                    .menu_items()
                    .iter()
                    .position(|item| Some(item.2) == hit)
                {
                    self.menu_index = i
                }
            }
            Event::Resized { .. } | Event::PreferencesChanged { .. } => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn shortcut(&mut self, key: Key, m: KeyModifiers) -> Result<bool> {
        if self.composing() {
            return Ok(false);
        }
        if m.control && !m.meta && !m.alt && !self.keys.vim {
            match key {
                Key::KeyK => {
                    self.act(Action::Menu)?;
                    return Ok(true);
                }
                Key::KeyL => {
                    self.act(Action::Jump)?;
                    return Ok(true);
                }
                Key::KeyO => {
                    self.act(Action::Open)?;
                    return Ok(true);
                }
                _ => {}
            }
        }
        let Some(a) = crate::bindings::action(key, m) else {
            return Ok(false);
        };
        if let Action::Nav(index) = a {
            if self.regions.sidebar.size().width() > 0. {
                self.act(Action::Nav(self.view.nav_top + index))?;
            }
            return Ok(true);
        }
        if m.control && matches!(a, Action::Page(_)) && !self.reading_focus() {
            return Ok(false);
        }
        if matches!(
            a,
            Action::RefStep(_) | Action::Accept | Action::Retry | Action::Reject
        ) && self.desk.panel.is_none()
        {
            return Ok(false);
        }
        if matches!(a, Action::Back | Action::Forward)
            && self
                .field
                .as_ref()
                .is_some_and(|f| f.vim_mode() == VimMode::Insert)
        {
            return Ok(false);
        }
        if matches!(a, Action::Undo | Action::Redo) && self.field.is_some() {
            return Ok(false);
        }
        if matches!(a, Action::Page(_) | Action::Zoom(_) | Action::Grid)
            && self.writing()
            && self.mode != ViewMode::Split
        {
            return Ok(false);
        }
        if matches!(a, Action::Cancel) && !self.field.as_ref().is_some_and(|f| !f.writing()) {
            return Ok(false);
        }
        if matches!(a, Action::RefStep(_))
            && !matches!(
                self.desk.panel,
                Some(crate::writing::Panel::Reference { .. })
            )
        {
            return Ok(false);
        }
        self.act(a)?;
        Ok(true)
    }

    fn copy_read_selection(&mut self) {
        if let Some(text) = self.view.read_selection() {
            self.keys.register =
                Some((text.clone(), self.view.read_mode() == ReadMode::VisualLine));
            self.commands
                .push(Cmd::Clipboard(desktop::ClipboardRequest::Write {
                    id: desktop::RequestId(2),
                    text,
                }));
            self.view.clear_selection();
            self.notice = "已复制选区".into()
        } else {
            self.notice = "选区过大，无法复制".into()
        }
    }
    fn wheel(&mut self, position: Point, dx: f64, dy: f64, discrete: bool) -> Result<bool> {
        if contains(self.regions.sidebar, position) {
            let n = (dy.abs() / 28.).ceil() as usize;
            let v = &mut self.view;
            v.nav_top = if dy > 0. {
                v.nav_top
                    .saturating_add(n)
                    .min(v.nav.len().saturating_sub(1))
            } else {
                v.nav_top.saturating_sub(n)
            };
        } else if self.writing()
            && position.x() >= self.size.width() - self.desk.width(self.size.width())
        {
            self.desk.scroll = (self.desk.scroll + dy).max(0.);
        } else if self.mode == ViewMode::Read
            || (self.mode == ViewMode::Split && contains(self.regions.preview, position))
        {
            if discrete && self.mode == ViewMode::Read {
                self.motion.by(&mut self.view, dx, dy, true);
                return Ok(true);
            }
            self.view.scroll(dx, dy);
            if self.mode == ViewMode::Split
                && dy != 0.
                && let Some(f) = &mut self.field
            {
                f.scroll_to_line(self.size, self.view.line())?;
            }
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn over_divider(&self, point: Point) -> bool {
        let seam = self.regions.preview.origin().x() - 1.;
        self.mode == ViewMode::Split
            && contains(self.regions.sheet, point)
            && (point.x() - seam).abs() <= 5.
    }

    fn divider_event(&mut self, event: &Event) -> Result<bool> {
        if self.mode != ViewMode::Split {
            return Ok(false);
        }
        let position = match event {
            Event::PointerButton {
                button: desktop::PointerButton::Primary,
                pressed: true,
                position,
                ..
            } if self.over_divider(*position) => {
                self.divider_drag = Some(position.x() - (self.regions.preview.origin().x() - 1.));
                self.pointer = Some(*position);
                return Ok(true);
            }
            Event::PointerMoved { position, .. }
            | Event::PointerButton {
                button: desktop::PointerButton::Primary,
                pressed: false,
                position,
                ..
            } => *position,
            Event::PointerInterrupted { .. } | Event::ActivationChanged { active: false, .. } => {
                self.divider_drag = None;
                self.pointer = None;
                return Ok(false);
            }
            _ => return Ok(false),
        };
        let Some(offset) = self.divider_drag else {
            return Ok(false);
        };
        self.pointer = Some(position);
        let sheet = self.regions.sheet;
        let value = (position.x() - sheet.origin().x() - offset) / sheet.size().width().max(1.);
        self.split_ratio = value.clamp(0.28, 0.72);
        self.layout_regions()?;
        if matches!(event, Event::PointerButton { pressed: false, .. }) {
            self.divider_drag = None;
        }
        Ok(true)
    }

    fn handle(&mut self, e: &Event) -> Result<bool> {
        match e {
            Event::Frame {
                predicted_presentation_timestamp,
                refresh_interval,
            } => {
                return Ok(self.motion.frame(
                    &mut self.view,
                    *predicted_presentation_timestamp,
                    *refresh_interval,
                ));
            }
            // Precision scrolling already includes OS momentum. Physical input
            // takes over at the displayed position, never at a queued target.
            Event::Scroll { .. }
            | Event::PointerButton { pressed: true, .. }
            | Event::Resized { .. }
            | Event::ActivationChanged { active: false, .. }
            | Event::VisibilityChanged { visible: false, .. }
            | Event::Destroyed => self.motion.cancel(),
            _ => {}
        }
        if let Event::Resized {
            physical_size,
            scale_factor,
            ..
        } = e
        {
            self.size = Size::new(
                physical_size.width as f64 / scale_factor,
                physical_size.height as f64 / scale_factor,
            );
            self.layout_regions()?;
        }
        if let Event::PreferencesChanged { preferences } = e {
            self.initialize_preferences(*preferences)?
        }
        if let Some(finder) = &mut self.finder {
            if let Some(choice) = finder.event(e, self.size)? {
                self.picker_choice(choice)?
            }
            return Ok(true);
        }
        if self.menu {
            return self.menu_event(e);
        }
        if self.help
            && matches!(
                e,
                Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. }
            )
        {
            self.help = false;
            if let Some(field) = &mut self.field {
                field.resume()?
            }
            return Ok(true);
        }
        if self.help
            && !matches!(
                e,
                Event::PreferencesChanged { .. } | Event::Resized { .. } | Event::FilePanel { .. }
            )
        {
            return Ok(false);
        }
        if let Event::Key {
            code,
            modifiers,
            pressed: true,
            timestamp,
            ..
        } = e
            && (self.keyboard(*code, *modifiers, *timestamp)?
                || self.shortcut(*code, *modifiers)?)
        {
            return Ok(true);
        }
        if self.reading_focus()
            && self.view.read_mode() != ReadMode::Normal
            && matches!(
                e,
                Event::EditAction {
                    action: desktop::EditAction::Copy,
                    ..
                } | Event::Key {
                    code: Key::KeyC,
                    pressed: true,
                    modifiers: KeyModifiers { meta: true, .. },
                    ..
                }
            )
        {
            self.copy_read_selection();
            return Ok(true);
        }
        if let Event::Desktop(desktop::DesktopEvent::Dropped { payload, .. }) = e
            && let Some(path) = payload.files.first()
        {
            self.open_buffer(Target::file(path.clone()))?;
            return Ok(true);
        }
        if let Event::FilePanel { result, .. } = e {
            match result {
                Ok(Some(path)) => self.open_buffer(Target::file(path.clone()))?,
                Err(e) => self.notice = e.clone(),
                _ => {}
            }
            return Ok(true);
        }
        if self.divider_event(e)? {
            return Ok(true);
        }
        if let Event::PointerButton {
            position,
            button: desktop::PointerButton::Primary,
            pressed: true,
            ..
        } = e
            && let Some(action) = self.view.hits.hit(position.x(), position.y())
        {
            self.drag = None;
            if self.field.is_some() && !self.writing() && position.y() >= TOP {
                self.finish(false)?
            } else {
                self.act(action)?;
                if matches!(action, Action::Row(_)) {
                    self.focus_pane(Pane::Preview)?;
                    self.view.place_cursor(*position);
                }
            }
            return Ok(true);
        }
        if let Event::PointerButton {
            position,
            pressed: true,
            ..
        } = e
            && self.writing()
            && contains(self.regions.editor, *position)
            && !self.source_focused()
        {
            self.focus_pane(Pane::Source)?;
        }
        if let Event::Wheel {
            position,
            delta_x,
            delta_y,
            ..
        }
        | Event::Scroll {
            position,
            delta_x,
            delta_y,
            ..
        } = e
            && self.wheel(
                *position,
                *delta_x,
                *delta_y,
                matches!(e, Event::Wheel { .. }),
            )?
        {
            return Ok(true);
        }
        if self.writing()
            && !self.source_focused()
            && matches!(
                e,
                Event::TextInput(_) | Event::EditAction { .. } | Event::Key { .. }
            )
        {
            return Ok(false);
        }
        let jump_from = if self.source_focused()
            && matches!(
                e,
                Event::Key {
                    code: Key::KeyG | Key::Home | Key::End,
                    pressed: true,
                    ..
                }
            ) {
            Some(self.here())
        } else {
            None
        };
        if let Some(f) = &mut self.field {
            match e {
                Event::Key {
                    pressed: true,
                    code,
                    modifiers,
                    ..
                } if !f.marked() => {
                    if f.writing() {
                        let action = match *code {
                            Key::F2 => Some(Action::Focus),
                            Key::F3 => Some(Action::Reference),
                            Key::F4 => Some(Action::Continue),
                            Key::F5 => Some(Action::Analyze),
                            Key::F6 => Some(Action::Accept),
                            Key::F7 => Some(Action::Retry),
                            Key::Escape
                                if self.desk.panel.is_some() && f.vim_mode() != VimMode::Insert =>
                            {
                                Some(Action::Reject)
                            }
                            _ => None,
                        };
                        if let Some(a) = action {
                            self.act(a)?;
                            return Ok(true);
                        }
                    }
                    if *code == Key::Escape && (!self.keys.vim || !f.writing() || modifiers.shift) {
                        self.finish(modifiers.shift)?;
                        return Ok(true);
                    }
                    if *code == Key::Enter && !f.writing() {
                        self.submit();
                        return Ok(true);
                    }
                }
                Event::PointerButton {
                    position,
                    pressed: true,
                    ..
                } if f.writing() && !contains(self.regions.editor, *position) => return Ok(false),
                Event::PointerMoved { position, .. } => self.pointer = Some(*position),
                Event::PointerLeft { .. } | Event::PointerInterrupted { .. } => self.pointer = None,
                Event::Wake => return Ok(false),
                Event::PointerButton {
                    position,
                    pressed: true,
                    ..
                } if !f.writing() && position.y() >= TOP => {
                    self.finish(false)?;
                    return Ok(true);
                }
                _ => {}
            }
            let revision = f.revision();
            let caret = f.caret_line();
            let consumed = if let Event::Key {
                code,
                pressed: true,
                modifiers,
                timestamp,
                ..
            } = e
            {
                if self.keys.vim
                    && *code == Key::KeyP
                    && f.vim_mode() != VimMode::Insert
                    && let Some((s, line)) = &self.keys.register
                {
                    f.set_register(s.clone(), *line)
                }
                self.keys.vim && f.vim_key(*code, *modifiers, *timestamp, self.size)?
            } else {
                false
            };
            if !consumed && f.event(e, self.size)? {
                self.submit();
                return Ok(true);
            }
            if let Some(reg) = f.take_yank() {
                self.keys.register = Some(reg)
            }
            let changed = revision != f.revision();
            let next = f.caret_line();
            if changed {
                self.notice.clear()
            }
            let split = self.mode == ViewMode::Split;
            let outline = self.mode == ViewMode::Write
                && self.view.sidebar
                && self.req.target.project.is_none();
            if split && matches!(e, Event::Wheel { .. } | Event::Scroll { .. }) {
                let line = f.first_line(self.size)?;
                if self.view.first_line() != line {
                    self.view.jump_line(line)
                }
            } else if (split || outline) && (changed || next != caret) {
                if changed {
                    self.refresh_draft()
                }
                self.view.reveal_line(next);
            }
            if consumed
                && !changed
                && let Some(origin) = jump_from
                && origin != self.here()
            {
                self.record(origin);
            }
            return Ok(true);
        }
        match e {
            Event::Key {
                code,
                pressed: true,
                modifiers,
                timestamp,
                ..
            } => self.key(*code, *modifiers, *timestamp)?,
            Event::PointerButton {
                position,
                pressed,
                button: desktop::PointerButton::Primary,
                ..
            } => {
                self.drag = None;
                if *pressed && self.view.image() {
                    self.drag = Some(*position)
                }
            }
            Event::PointerMoved { position, .. } => {
                if let Some(old) = self.drag.replace(*position) {
                    self.view
                        .scroll(old.x() - position.x(), old.y() - position.y())
                } else {
                    self.drag = None;
                    let prev = self.pointer.replace(*position);
                    let hit = |p: Point| self.view.hits.hit(p.x(), p.y());
                    return Ok(prev.and_then(hit) != hit(*position));
                }
            }
            Event::PointerLeft { .. } | Event::PointerInterrupted { .. } => {
                self.pointer = None;
                self.drag = None
            }
            Event::Resized { .. } | Event::PreferencesChanged { .. } => {}
            _ => return Ok(false),
        }
        Ok(true)
    }
}
impl Application for App {
    fn initialize_preferences(&mut self, p: desktop::SystemPreferences) -> Result {
        self.motion.cancel();
        self.motion.reduced = p.reduced_motion.unwrap_or(false);
        self.materials.pulse.reduced = self.motion.reduced;
        if !self.fixed_theme {
            self.dark = p.appearance == Some(desktop::SystemAppearance::Dark);
            self.view.invalidate()
        }
        Ok(())
    }
    fn event(
        &mut self,
        e: &Event,
        scheduler: &mut Scheduler,
        waker: &desktop::WindowWaker,
    ) -> Result {
        if matches!(e, Event::Destroyed) {
            self.field = None;
            self.desk.panel = None;
            return Ok(());
        }
        if self.worker.is_none() {
            #[cfg(target_os = "macos")]
            let _ = self.keys.wake.set(waker.clone());
            self.desk.waker = Some(waker.clone());
            self.worker = Some(Worker::new(waker.clone(), self.watch));
            self.inbox = self.server.take().map(|srv| srv.listen(waker.clone()));
            if !self.req.target.path.as_os_str().is_empty() {
                self.request(true)
            }
        }
        let changed = self.poll() | self.modifier_event(e);
        let (skin, mode) = (self.skin, self.mode);
        let handled = self.handle(e)?;
        #[cfg(target_os = "macos")]
        let handled = self.open_documents()? || handled;
        self.materials
            .pulse
            .update(e, skin != self.skin, mode != self.mode, scheduler);
        let blink = self.cursor_clock(e, scheduler)?;
        scheduler.set_scroll_animation_active(self.motion.active());
        if handled || blink || changed || matches!(e, Event::CloseRequested) {
            scheduler.invalidate()
        }
        Ok(())
    }
    fn should_close(&mut self) -> bool {
        if self.protect_draft() {
            return false;
        }
        if self.any_dirty() {
            self.notice = "其他缓冲区尚未保存 · Space b b 查看".into();
            return false;
        }
        true
    }
    fn paint(
        &mut self,
        _: FrameTiming,
        size: desktop::PhysicalSize,
        scale: f64,
    ) -> Result<PaintedScene> {
        self.size = Size::new(size.width as f64 / scale, size.height as f64 / scale);
        self.scene(scale)
    }
    fn flush_platform(&mut self, commands: &mut Vec<Cmd>) -> Result {
        commands.append(&mut self.commands);
        if let Some(finder) = &mut self.finder {
            return finder.flush(commands, self.size);
        }
        let resize = !self.menu
            && !self.help
            && (self.divider_drag.is_some() || self.pointer.is_some_and(|p| self.over_divider(p)));
        if resize != self.resize_cursor {
            self.resize_cursor = resize;
            commands.push(Cmd::SetPointerCursor(if resize {
                oxiview::PointerCursor::ColResize
            } else {
                oxiview::PointerCursor::Default
            }));
        }
        if !self.menu
            && !self.help
            && (!self.writing() || self.source_focused())
            && let Some(f) = &mut self.field
        {
            f.flush(commands, self.size)?
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
