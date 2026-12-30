use crate::{app::App, preview::Action, source::Body};
impl App {
    pub fn menu_items(&self) -> Vec<(&'static str, &'static str, Action)> {
        use Action::*;
        let mut items = Vec::new();
        if !self.writing() {
            items.push(("打开文件", "O", Open));
            if self.view.doc.is_some() {
                if !self.view.image() {
                    items.push(("查找或过滤", "/", Find))
                }
                items.push((
                    if self.view.image() {
                        "跳转到页码"
                    } else {
                        "跳转到行"
                    },
                    "⌘L",
                    Jump,
                ));
                if self.view.target().is_some_and(|t| t.local()) {
                    items.push(("在外部编辑器打开", "⌘E", External))
                }
            }
        } else if self.can_write() {
            items.push(("保存草稿", "⌘S", Save));
            if self.mode == crate::appearance::ViewMode::Write {
                items.push(("切换专注模式", "F2", Focus));
            }
            if self.view.target().is_some_and(|t| t.project.is_some()) {
                items.push(("对照其他章节", "F3", Reference))
            }
            if self.desk.command.is_some() {
                items.extend([("续写", "F4", Continue), ("分析选段", "F5", Analyze)]);
            }
        }
        items.extend([
            ("查找文件", "⌘P", FilePicker),
            ("搜索全部缓冲区", "⇧⌘F", Grep),
            ("缓冲区列表", "⇧⌘B", Buffers),
        ]);
        if self.writing() && self.can_write() {
            items.extend([("撤销", "⌘Z", Undo), ("重做", "⇧⌘Z", Redo)]);
        }
        if self.keys.vim {
            items.extend([
                ("跳转后退", "Ctrl O", Back),
                ("跳转前进", "Ctrl I", Forward),
            ]);
        }
        items.push((
            if self.keys.vim {
                "关闭 Vim 模式"
            } else {
                "开启 Vim 模式"
            },
            "⇧⌘V",
            VimToggle,
        ));
        if !self.view.nav.is_empty() {
            items.push(("切换侧栏", "⌘B", Sidebar))
        }
        if self.can_split() {
            items.push(("阅读", "⌘1", Read));
            if self.can_write() {
                items.push(("写作", "⌘2", Write))
            }
            items.push(("源码对照", "⌘3", Split));
        }
        if matches!(self.view.body(), Some(Body::Image(_))) {
            items.push(("切换透明网格", "⌥G", Grid))
        }
        items.push((
            if self.skin == crate::appearance::Skin::Porcelain {
                "切换到浮屿"
            } else {
                "切换到白瓷"
            },
            "⇧⌘S",
            Skin,
        ));
        items.push((
            if self.dark {
                "浅色外观"
            } else {
                "深色外观"
            },
            if self.writing() { "" } else { "T" },
            Theme,
        ));
        if !self.writing() {
            items.push(("快捷键", "?", Help))
        }
        items
    }
}

use super::{Canvas, Result, centered, font, rect, with_alpha};
use oxiview::{CornerRadii, text::TextAlign, window::Primitive};
impl App {
    pub(super) fn overlay(&mut self, c: &mut Canvas, w: f64, h: f64) -> Result {
        let p = c.p;
        let commands = self.menu_items();
        let help = [
            ("阅读 / 写作 / 对照", "⌘1 / ⌘2 / ⌘3"),
            ("Vim 模式 / 皮肤", "⇧⌘V / ⇧⌘S"),
            ("命令面板 / 侧栏", "⌘K / ⌘B"),
            ("文件 / 全局搜索 / 缓冲区", "空格 ff / sg / bb"),
            ("前后缓冲区", "Ctrl ⇧Tab / Ctrl Tab"),
            ("移动窗格焦点", "⌥Tab / Ctrl h j k l"),
            ("后退 / 前进", "Ctrl O / Ctrl I"),
            ("词首、词尾、回退", "w / e / b"),
            ("选字符、选行、复制", "v / V / y"),
            ("进入插入 / 回到普通模式", "i / Esc"),
            ("撤销 / 重做", "u / Ctrl R"),
            ("保存 / 保存退出 / 放弃", ":w / :wq / :q!"),
            ("首尾跳转 / 指定行", "gg / G / ⌘L"),
            ("整页 / 半页 / 微滚", "Ctrl F B / D U / E Y"),
            ("查找与上、下一处", "/   ⇧n / n"),
            ("打开 / 外部编辑 / 重载", "⌘O / ⌘E / r"),
            ("专注 / 参考 / 写作辅助", "F2 / F3 / F4 – F7"),
        ];
        let n = if self.menu {
            commands.len()
        } else {
            help.len()
        };
        let width = (w - 36.).clamp(60., 540.);
        let row_h = ((h - 118.) / n.max(1) as f64).clamp(20., 39.);
        let cap = (((h - 84.) / row_h).floor().max(1.) as usize).min(n);
        let panel_h = cap as f64 * row_h + 66.;
        let top = (h - panel_h) * 0.5;
        let left = (w - width) * 0.5;
        c.fill(
            rect(0., 0., w, h),
            0.,
            with_alpha(super::rgb(0x090e1d), 0.38),
        )?;
        let frame = rect(left, top, width, panel_h);
        c.draw(Primitive::BackdropBlur {
            rect: frame,
            radii: CornerRadii::uniform(18.),
            sigma: 14.,
        })?;
        c.lift(frame, 18.)?;
        c.fill(frame, 18., with_alpha(p.bg, 0.97))?;
        c.outline(frame, 18., p.line)?;
        c.label(
            if self.menu {
                "命令面板"
            } else {
                "键盘快捷键"
            },
            rect(left + 25., top + 4., width - 90., 45.),
            font(16., p.ink, 680),
        )?;
        centered(
            c,
            "ESC",
            rect(left + width - 66., top + 15., 44., 22.),
            11.,
            p.dim,
            520,
        )?;
        c.fill(rect(left + 14., top + 50., width - 28., 1.), 0., p.line)?;
        let active = self.menu_index.min(n.saturating_sub(1));
        let first = if self.menu {
            (active + 1).saturating_sub(cap)
        } else {
            0
        };
        for j in 0..cap {
            let i = j + first;
            let y = top + 56. + j as f64 * row_h;
            let area = rect(left + 9., y, width - 18., row_h - 1.);
            let (label, keys) = if self.menu {
                let (label, keys, a) = commands[i];
                self.view.hits.add(area, a);
                if i == active {
                    c.fill(area, 8., super::optics(self.dark).obsidian_core)?;
                    c.comet(area, 8., self.dark)?
                }
                (label, keys)
            } else {
                help[i]
            };
            let key_width = (keys.chars().count() as f64 * 8. + 18.).min(width * 0.45);
            c.label(
                label,
                rect(left + 25., y, width - key_width - 55., row_h),
                font(13., p.ink, 510),
            )?;
            let mut style = font(12., p.dim, 510);
            style.align = TextAlign::End;
            c.label(
                keys,
                rect(left + width - 26. - key_width, y, key_width, row_h),
                style,
            )?;
        }
        Ok(())
    }
}
