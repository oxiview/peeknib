//! Window-local buffers. Park the actual editor model so switching files keeps
//! unsaved text, selection, composition boundaries and the complete undo stack.
use super::*;
use crate::finder::{Buffer, Choice, Finder, Kind};
use std::{collections::BTreeMap, mem, path::PathBuf, sync::Arc};

struct Parked {
    view: Preview,
    request: Request,
    field: Option<Field>,
    writable: bool,
    mode: ViewMode,
    vim: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Spot {
    id: u64,
    line: usize,
    col: usize,
    source: bool,
    mode: ViewMode,
}
#[derive(Default)]
pub(super) struct Book {
    id: u64,
    serial: u64,
    others: BTreeMap<u64, Parked>,
    past: Vec<Spot>,
    pub(super) origin: Option<Spot>,
    future: Vec<Spot>,
}

fn push(stack: &mut Vec<Spot>, s: Spot) {
    if stack.last() != Some(&s) {
        if stack.len() >= 256 {
            stack.remove(0);
        }
        stack.push(s)
    }
}

impl App {
    pub(super) fn here(&self) -> Spot {
        let (line, col) = if self.source_focused()
            && let Some(f) = &self.field
        {
            f.position()
        } else {
            self.view.read_position()
        };
        Spot {
            id: self.book.id,
            line,
            col,
            source: self.source_focused(),
            mode: self.mode,
        }
    }
    pub(super) fn remember(&mut self) {
        if self.view.doc.is_some() {
            self.record(self.here())
        }
    }
    pub(super) fn record(&mut self, spot: Spot) {
        push(&mut self.book.past, spot);
        self.book.future.clear()
    }
    pub(super) fn history(&mut self, forward: bool) -> Result {
        let here = self.here();
        loop {
            let Some(spot) = (if forward {
                self.book.future.pop()
            } else {
                self.book.past.pop()
            }) else {
                self.notice = if forward {
                    "已到最新跳转位置"
                } else {
                    "已到最早跳转位置"
                }
                .into();
                return Ok(());
            };
            if here == spot || spot.id != self.book.id && !self.book.others.contains_key(&spot.id) {
                continue;
            }
            if forward {
                push(&mut self.book.past, here)
            } else {
                push(&mut self.book.future, here)
            }
            self.activate(spot.id)?;
            self.set_mode(spot.mode)?;
            if spot.source && self.writing() {
                self.focus_pane(Pane::Source)?;
                if let Some(f) = &mut self.field {
                    f.normal()?
                }
            } else if self.mode != ViewMode::Write {
                self.focus_pane(Pane::Preview)?;
            }
            self.notice.clear();
            self.goto(spot.line, spot.col)?;
            return Ok(());
        }
    }
    pub(super) fn goto(&mut self, line: usize, col: usize) -> Result {
        self.motion.cancel();
        self.view.set_read_position(line, col);
        if self.source_focused()
            && let Some(f) = &mut self.field
        {
            f.set_position(line, col)?;
        }
        Ok(())
    }
    pub fn buffer_count(&self) -> usize {
        self.book.others.len() + usize::from(self.view.doc.is_some())
    }
    pub(super) fn any_dirty(&self) -> bool {
        self.dirty()
            || self
                .book
                .others
                .values()
                .any(|p| p.field.as_ref().is_some_and(Field::dirty))
    }
    fn park(&mut self) -> Result {
        self.motion.cancel();
        self.keys.clear_transient();
        self.book.origin = None;
        if self.view.doc.is_none() {
            return Ok(());
        }
        if self.writing() {
            self.refresh_draft();
            if let Some(f) = &mut self.field {
                f.suspend()?
            }
            self.parked = self.field.take();
            self.commands.push(Cmd::TextInput(None));
        }
        self.dismiss();
        self.view.focus_nav = false;
        self.view.hits.0.clear();
        // Layouts are specific to the active viewport, theme and font scale.
        self.view.invalidate();
        let saved = Parked {
            view: mem::replace(&mut self.view, Preview::new()),
            request: mem::take(&mut self.req),
            field: self.parked.take(),
            writable: self.editor_writable,
            mode: self.mode,
            vim: self.keys.vim,
        };
        self.book.others.insert(self.book.id, saved);
        self.mode = ViewMode::Read;
        self.editor_writable = false;
        self.preview_revision = 0;
        Ok(())
    }
    fn activate(&mut self, id: u64) -> Result {
        if id == self.book.id {
            return Ok(());
        }
        if !self.book.others.contains_key(&id) {
            return Ok(());
        }
        self.park()?;
        let Some(mut saved) = self.book.others.remove(&id) else {
            return Ok(());
        };
        self.book.id = id;
        self.req = saved.request;
        self.view = saved.view;
        self.mode = saved.mode;
        self.editor_writable = saved.writable;
        if let Some(mut field) = saved.field.take() {
            if saved.vim != self.keys.vim {
                field.set_vim(self.keys.vim)?
            }
            self.preview_revision = field.revision();
            if self.mode == ViewMode::Read {
                self.parked = Some(field)
            } else {
                field.resume()?;
                self.field = Some(field);
            }
            if saved.writable {
                self.desk.stats =
                    crate::stats::Stats::start(&self.req.target, self.desk.waker.clone())
            }
        }
        self.busy = false;
        self.reset = false;
        self.initial_mode = None;
        self.notice.clear();
        self.layout_regions()?;
        // Reassign the watcher. Old notifications cannot replace a new buffer.
        self.serial += 1;
        if let Some(worker) = &self.worker {
            let _ = worker.send.send((self.serial, self.req.clone()));
        }
        Ok(())
    }

    pub(super) fn open_buffer(&mut self, target: Target) -> Result {
        if self.composing() || target.path.as_os_str().is_empty() {
            return Ok(());
        }
        if self
            .view
            .target()
            .is_some_and(|current| current.path == target.path && current.format == target.format)
        {
            return Ok(());
        }
        if let Some((&id, _)) = self.book.others.iter().find(|(_, p)| {
            p.request.target.path == target.path && p.request.target.format == target.format
        }) {
            self.remember();
            return self.activate(id);
        }
        if self.buffer_count() >= 32 {
            self.notice = "已打开 32 个缓冲区，请先用 :bd 关闭一个".into();
            return Ok(());
        }
        if self.view.doc.is_some() {
            self.remember();
            self.initial_mode = Some(self.mode);
            self.park()?;
            self.book.serial += 1;
            self.book.id = self.book.serial;
        }
        self.req = Request {
            target,
            ..Default::default()
        };
        self.request(true);
        Ok(())
    }
    pub(super) fn restore_failed_open(&mut self) -> Result {
        if let Some(id) = self.book.past.last().map(|s| s.id)
            && self.book.others.contains_key(&id)
        {
            self.activate(id)?;
            self.book.past.pop();
        }
        Ok(())
    }
    pub(super) fn cycle_buffer(&mut self, back: bool) -> Result {
        if self.book.others.is_empty() {
            return self.cycle_focus(back);
        }
        let mut ids = self.book.others.keys().copied();
        let id = self.book.id;
        let next = if back {
            ids.rfind(|i| *i < id)
                .or_else(|| self.book.others.keys().next_back().copied())
        } else {
            ids.find(|i| *i > id)
                .or_else(|| self.book.others.keys().next().copied())
        };
        if let Some(id) = next {
            self.remember();
            self.activate(id)?;
        }
        Ok(())
    }
    pub(super) fn save_all(&mut self) -> Result {
        if self.composing() {
            return Ok(());
        }
        if self.dirty() {
            self.act(Action::Save)?;
            if self.dirty() {
                return Ok(());
            }
        }
        for item in self.book.others.values_mut() {
            if let Some(f) = item.field.as_mut().filter(|f| f.dirty()) {
                let delta = f.counts().1;
                if let Err(err) = f.save(&item.request.target.path) {
                    self.notice = format!("{} 保存失败 · {err}", item.request.target.name());
                    return Ok(());
                }
                self.desk.stats.saved(delta);
            }
        }
        self.notice = "所有草稿已保存".into();
        Ok(())
    }
    pub(super) fn close_buffer(&mut self, force: bool) -> Result {
        if self.composing() || (!force && self.protect_draft()) {
            return Ok(());
        }
        let closed = self.book.id;
        let next = self
            .book
            .past
            .iter()
            .rev()
            .find(|s| self.book.others.contains_key(&s.id))
            .map(|s| s.id)
            .or_else(|| self.book.others.keys().next().copied());
        if let Some(next) = next {
            self.activate(next)?;
            self.book.others.remove(&closed);
            self.book.past.retain(|p| p.id != closed);
            self.book.future.retain(|p| p.id != closed);
        } else {
            if force {
                self.dismiss();
                self.parked = None;
            }
            self.commands.push(Cmd::Close)
        }
        Ok(())
    }
    pub(super) fn snapshots(&self, kind: Kind) -> Vec<Buffer> {
        let mut list = Vec::new();
        let mut add = |id: u64, v: &Preview, f: Option<&Field>| {
            let Some(doc) = &v.doc else { return };
            let text = if kind == Kind::Grep {
                if let Some(f) = f {
                    Arc::from(f.value())
                } else if let Body::Rich(_, text, _) = &doc.body {
                    Arc::from(text.as_str())
                } else {
                    return;
                }
            } else {
                Arc::from("")
            };
            let name = if doc.target.local() {
                doc.target.path.to_string_lossy().into_owned()
            } else {
                format!("标准输入 #{id}")
            };
            list.push(Buffer {
                id,
                name,
                text,
                dirty: f.is_some_and(Field::dirty),
            });
        };
        add(self.book.id, &self.view, self.draft());
        for (&id, item) in &self.book.others {
            add(id, &item.view, item.field.as_ref());
        }
        list
    }
    pub(super) fn show_picker(&mut self, kind: Kind) -> Result {
        if self.composing() {
            return Ok(());
        }
        self.motion.cancel();
        let target = self.view.target().filter(|t| t.local());
        let root = target
            .and_then(|t| t.path.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let buffers = if kind == Kind::Files {
            vec![]
        } else {
            self.snapshots(kind)
        };
        let picker = Finder::new(
            kind,
            root,
            buffers,
            self.desk.waker.clone(),
            self.size,
            self.palettes[self.dark as usize],
        )?;
        if let Some(f) = &mut self.field {
            f.suspend()?;
        }
        self.commands.push(Cmd::TextInput(None));
        self.finder = Some(picker);
        Ok(())
    }
    pub(super) fn picker_choice(&mut self, choice: Choice) -> Result {
        let Some(picker) = self.finder.take() else {
            return Ok(());
        };
        self.commands.push(Cmd::TextInput(None));
        if (self.source_focused() || !self.writing())
            && let Some(f) = &mut self.field
        {
            f.resume()?;
        }
        match choice {
            Choice::Cancel => Ok(()),
            Choice::File(path) => self.open_buffer(Target::file(path)),
            Choice::Position { id, line, column } => {
                self.remember();
                self.activate(id)?;
                if picker.kind == Kind::Grep {
                    self.focus_pane(if self.writing() {
                        super::keys::Pane::Source
                    } else {
                        super::keys::Pane::Preview
                    })?;
                    self.view.set_search_position(line, column, picker.query());
                    if let Some(f) = self.field.as_mut().filter(|f| f.writing()) {
                        f.set_position(line, column)?;
                    }
                }
                Ok(())
            }
        }
    }
}
