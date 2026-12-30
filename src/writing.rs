//! Companion panels stay separate from the draft. Only Accept mutates text.
use crate::{
    app::App,
    assistant::{Stream, Task},
    canvas::*,
    preview::{Action, BOTTOM, TOP},
    stats::{self, Stats},
};
use oxiview::desktop::WindowWaker;

pub enum Panel {
    Reference {
        index: usize,
        title: String,
        text: String,
    },
    Suggestion {
        task: Task,
        stream: Stream,
        revision: u64,
        insert_at: usize,
        context: String,
    },
}
#[derive(Default)]
pub struct Desk {
    pub command: Option<String>,
    pub waker: Option<WindowWaker>,
    pub panel: Option<Panel>,
    pub stats: Stats,
    pub scroll: f64,
}
impl Desk {
    pub fn width(&self, w: f64) -> f64 {
        if self.panel.is_some() {
            (w * 0.38).min(440.)
        } else {
            0.
        }
    }
    pub fn poll(&mut self) -> bool {
        let updated = self.stats.poll();
        if let Some(Panel::Suggestion { stream, .. }) = &mut self.panel {
            stream.poll() || updated
        } else {
            updated
        }
    }
}
impl App {
    pub(crate) fn writing_action(&mut self, action: Action) -> Result {
        use Action::*;
        let Some(f) = self.field.as_mut().filter(|f| f.writing()) else {
            return Ok(());
        };
        self.notice.clear();
        if f.marked() {
            self.notice = "Finish composing first".into();
            return Ok(());
        }
        match action {
            Focus => f.toggle_focus(self.size)?,
            Reject => self.desk.panel = None,
            Reference if matches!(self.desk.panel, Some(Panel::Reference { .. })) => {
                self.desk.panel = None
            }
            Reference | RefStep(_) => {
                let Some(target) = self.view.target() else {
                    return Ok(());
                };
                let Some(project) = &target.project else {
                    self.notice = "Open a manuscript folder to compare chapters".into();
                    return Ok(());
                };
                let n = project.chapters.len();
                let current = project
                    .chapters
                    .iter()
                    .position(|p| *p == target.path)
                    .unwrap_or(0);
                let (mut index, step) = match (&self.desk.panel, action) {
                    (Some(Panel::Reference { index, .. }), RefStep(dir)) => (*index, dir),
                    _ => (current, 1),
                };
                for _ in 0..2 {
                    index = (index as i64 + step as i64).rem_euclid(n as i64) as usize;
                    if index != current {
                        break;
                    }
                }
                if index == current {
                    self.notice = "No other chapters".into();
                    return Ok(());
                }
                let path = &project.chapters[index];
                let title = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                match stats::chapter(path) {
                    Ok(text) => self.desk.panel = Some(Panel::Reference { index, title, text }),
                    Err(e) => self.notice = e.to_string(),
                }
            }
            Continue | Analyze | Retry => {
                let Some(cmd) = self.desk.command.as_ref() else {
                    self.notice = "Configure --assistant to enable writing suggestions".into();
                    return Ok(());
                };
                let Some(wake) = self.desk.waker.clone() else {
                    return Ok(());
                };
                let (task, revision, insert_at, context) = if action == Retry {
                    let Some(Panel::Suggestion {
                        task,
                        revision,
                        insert_at,
                        context,
                        ..
                    }) = &self.desk.panel
                    else {
                        return Ok(());
                    };
                    (*task, *revision, *insert_at, context.clone())
                } else {
                    let task = if action == Continue {
                        Task::Continue
                    } else {
                        Task::Analyze
                    };
                    let (revision, at, context) = f.context(task);
                    (task, revision, at, context)
                };
                if context.trim().is_empty() {
                    self.notice = "Select a passage or place the caret after some text".into();
                    return Ok(());
                }
                if revision != f.revision() {
                    self.notice = "Draft changed · request a new suggestion".into();
                    return Ok(());
                }
                match Stream::start(cmd, task, &context, wake) {
                    Ok(stream) => {
                        self.desk.panel = Some(Panel::Suggestion {
                            task,
                            stream,
                            revision,
                            insert_at,
                            context,
                        })
                    }
                    Err(e) => self.notice = e,
                }
            }
            Accept => {
                if let Some(Panel::Suggestion {
                    task: Task::Continue,
                    stream,
                    revision,
                    insert_at,
                    ..
                }) = &self.desk.panel
                    && stream.finished()
                    && stream.error().is_none()
                {
                    if *revision != f.revision() {
                        self.notice = "Draft changed · request a new suggestion".into();
                        return Ok(());
                    }
                    f.accept(*insert_at, stream.text())?;
                    self.desk.panel = None;
                }
            }
            _ => {}
        }
        self.desk.scroll = 0.;
        f.panel_width = self.desk.width(self.size.width());
        f.layout(self.size)?;
        Ok(())
    }
    // A short visual insertion marker lives above the editor scene. The full
    // response remains scrollable in the companion panel until accepted.
    pub(crate) fn inline_hint(&mut self, c: &mut Canvas) -> Result {
        let Some(Panel::Suggestion {
            task: Task::Continue,
            stream,
            insert_at,
            revision,
            ..
        }) = &self.desk.panel
        else {
            return Ok(());
        };
        let Some(f) = &mut self.field else {
            return Ok(());
        };
        if stream.text().is_empty()
            || stream.error().is_some()
            || f.marked()
            || *revision != f.revision()
        {
            return Ok(());
        }
        let Some(caret) = f.insertion(self.size, *insert_at)? else {
            return Ok(());
        };
        let [x, y, _, bottom] = caret.edges();
        let w = self.regions.editor.edges()[2];
        let h = self.size.height() - BOTTOM;
        if y < TOP || bottom > h || w < 180. || h < 150. {
            return Ok(());
        }
        let width = (w - 40.).min(410.);
        let x = (x - 10.).clamp(12., w - width - 12.);
        let y = if bottom + 42. < h {
            bottom + 3.
        } else {
            y - 40.
        };
        let hint = stream
            .text()
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        let hint = &hint[..hint.floor_char_boundary(512)];
        c.foreground()?;
        c.fill(rect(x, y, width, 34.), 6., c.p.tint)?;
        c.label(
            &format!("+  {hint}"),
            rect(x + 10., y, width - 20., 34.),
            font(14., c.p.accent, 490),
        )
    }
    pub(crate) fn companion(&mut self, c: &mut Canvas, w: f64, h: f64) -> Result {
        let width = self.desk.width(w);
        let Some(panel) = &self.desk.panel else {
            return Ok(());
        };
        let p = c.p;
        let x = w - width;
        let (title, text, reference, can_accept) = match &panel {
            Panel::Reference { title, text, .. } => (title.as_str(), text.as_str(), true, false),
            Panel::Suggestion { task, stream, .. } => {
                let title = if !stream.finished() {
                    "生成中…"
                } else if *task == Task::Continue {
                    "续写建议"
                } else {
                    "分析批注"
                };
                (
                    title,
                    stream.error().unwrap_or_else(|| stream.text()),
                    false,
                    *task == Task::Continue && stream.finished() && stream.error().is_none(),
                )
            }
        };
        c.fill(rect(x, TOP, width, h - TOP - BOTTOM), 0., p.panel)?;
        c.fill(rect(x, TOP, 1., h - TOP - BOTTOM), 0., p.line)?;
        c.label(
            title,
            rect(x + 18., TOP + 5., width - 36., 40.),
            font(14., p.accent, 650),
        )?;
        let area = rect(x + 16., TOP + 49., width - 32., h - TOP - BOTTOM - 99.);
        let mut style = font(14., p.ink, 400);
        style.line_height = 1.65;
        let width = area.size().width().max(12.);
        let mut y = area.origin().y() - self.desk.scroll;
        let bottom = area.edges()[3];
        c.clip(area, |c| {
            for line in text.lines() {
                if y >= bottom {
                    break;
                }
                let line = &line[..line.floor_char_boundary(8192)];
                let layout = c.text.layout(line, &style, Some(width)).map_err(error)?;
                let height = layout.size().height().max(22.);
                if y + height >= area.origin().y() {
                    c.put(&layout, x + 16., y)?
                }
                y += height + 4.;
            }
            Ok(())
        })?;
        if y < bottom {
            self.desk.scroll = (self.desk.scroll - (bottom - y)).max(0.)
        }
        let y = h - BOTTOM - 41.;
        if reference {
            self.button(
                c,
                rect(x + 10., y, 50., 29.),
                "上一篇",
                Action::RefStep(-1),
                false,
            )?;
            self.button(
                c,
                rect(x + 62., y, 50., 29.),
                "下一篇",
                Action::RefStep(1),
                false,
            )?;
        } else {
            if can_accept {
                self.button(c, rect(x + 10., y, 68., 29.), "接受", Action::Accept, true)?
            }
            self.button(c, rect(x + 81., y, 58., 29.), "重写", Action::Retry, false)?;
        }
        self.button(
            c,
            rect(w - 70., y, 60., 29.),
            if reference { "关闭" } else { "拒绝" },
            Action::Reject,
            false,
        )
    }
}
