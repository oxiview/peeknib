use super::*;
use crate::source::{load, scratch};
use desktop::{TextCommitKind, TextInputEdit, TextInputEvent, TextInputSnapshot};
use std::fs;

fn sample(text: &str) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir_in(scratch().unwrap()).unwrap();
    let path = dir.path().join("chapter.md");
    fs::write(&path, text).unwrap();
    let mut app = App::default();
    app.req.target = Target::file(path);
    app.view.install(load(&app.req).unwrap(), true, 0);
    (dir, app)
}
fn input(app: &mut App) -> TextInputSnapshot {
    // IME tests explicitly enter Insert. The normal-mode editor never asks
    // AppKit to turn keystrokes into native text.
    if app.source_focused() && app.field.as_ref().unwrap().vim_mode() == VimMode::Normal {
        press_key(app, Key::KeyI, false);
    }
    let mut cmds = Vec::new();
    app.flush_platform(&mut cmds).unwrap();
    cmds.into_iter()
        .find_map(|cmd| {
            if let Cmd::TextInput(Some(state)) = cmd {
                Some(state)
            } else {
                None
            }
        })
        .expect("active text input")
}
fn edit(app: &mut App, s: &TextInputSnapshot, edit: TextInputEdit) {
    let event = TextInputEvent {
        session: s.session,
        revision: s.revision,
        sequence: s.acknowledged + 1,
        timestamp: Duration::from_millis(16),
        edit,
    };
    app.handle(&Event::TextInput(event)).unwrap();
}
fn type_text(app: &mut App, s: &TextInputSnapshot, text: &str) {
    edit(
        app,
        s,
        TextInputEdit::Commit {
            range: s.marked.clone().unwrap_or_else(|| s.selection.clone()),
            text: text.into(),
            kind: TextCommitKind::Composition,
        },
    )
}

#[test]
fn composition_save_and_external_conflict() {
    let (_dir, mut app) = sample("第一章\n");
    app.start_field(Mode::Write).unwrap();
    let s = input(&mut app);
    assert!(s.is_valid());
    assert!(s.caret.origin().x() >= 150.);
    edit(
        &mut app,
        &s,
        TextInputEdit::SetMarked {
            range: 0..0,
            text: "yu".into(),
            selection: 2..2,
        },
    );
    let s = input(&mut app);
    assert_eq!(s.marked, Some(0..2));
    assert!(!app.should_close());
    type_text(&mut app, &s, "雨");
    assert_eq!(app.field.as_ref().unwrap().value(), "雨第一章\n");
    app.scene(2.).unwrap();
    app.finish(false).unwrap();
    assert!(app.writing());
    app.act(Action::Save).unwrap();
    assert_eq!(
        fs::read_to_string(&app.req.target.path).unwrap(),
        "雨第一章\n"
    );
    let s = input(&mut app);
    type_text(&mut app, &s, "声");
    fs::write(&app.req.target.path, "外部修改").unwrap();
    app.act(Action::Save).unwrap();
    assert!(app.notice.contains("changed on disk"));
    assert_eq!(
        fs::read_to_string(&app.req.target.path).unwrap(),
        "外部修改"
    );
    assert!(!app.should_close());
    app.finish(true).unwrap();
    assert!(app.should_close());
}
#[test]
fn find_unfolds_and_navigation_does_not_consume_draft_keys() {
    let (_dir, mut app) = sample("# Title\n\n雨声\n\n## Second\n\n雨伞");
    app.scene(1.).unwrap();
    app.act(Action::Fold(0)).unwrap();
    app.start_field(Mode::Find).unwrap();
    let s = input(&mut app);
    type_text(&mut app, &s, "雨");
    app.scene(1.).unwrap();
    let s = input(&mut app);
    edit(
        &mut app,
        &s,
        TextInputEdit::Command(desktop::TextEditingCommand::InsertNewline),
    );
    assert_eq!(app.view.matches, vec![1, 3]);
    assert!(app.view.folded.is_empty());
    app.key(Key::KeyN, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert_eq!(app.view.line(), 7);
    app.scene(1.).unwrap();
    app.key(Key::Escape, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert!(app.view.query.is_empty());
    app.key(Key::KeyQ, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert!(app.commands.iter().any(|c| matches!(c, Cmd::Close)));
}

#[test]
fn stale_background_result_cannot_replace_the_document() {
    let (_dir, mut app) = sample("# Kept");
    let (tx, results) = mpsc::channel();
    let (send, _) = mpsc::channel();
    app.worker = Some(Worker { send, results });
    app.serial = 2;
    tx.send((1, Err("stale failure".into()))).unwrap();
    assert!(!app.poll());
    assert!(app.notice.is_empty());
}
#[test]
fn key_sequence_and_reload_preserve_anchor() {
    let text = (0..200).map(|i| format!("Row {i}\n")).collect::<String>();
    let (_dir, mut app) = sample(&text);
    app.scene(1.).unwrap();
    app.key(Key::End, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    settle(&mut app);
    app.scene(1.).unwrap();
    let first = app.view.first;
    assert!(first > 100);
    fs::write(&app.req.target.path, format!("Inserted\n{text}")).unwrap();
    app.view.install(load(&app.req).unwrap(), false, 0);
    app.scene(1.).unwrap();
    assert_eq!(app.view.first, first + 1);
    for _ in 0..2 {
        app.key(Key::KeyG, KeyModifiers::default(), Duration::ZERO)
            .unwrap();
    }
    settle(&mut app);
    assert_eq!(app.view.y, 0.);
}

#[test]
fn manuscript_reference_is_read_only_and_focus_is_rendered() {
    let dir = tempfile::tempdir_in(scratch().unwrap()).unwrap();
    let one = dir.path().join("01.md");
    let two = dir.path().join("02.txt");
    fs::write(&one, "# 车站\n\n天亮前，列车抵达了山谷。\n\n他摘下了手套。").unwrap();
    fs::write(&two, "设定集\n\n列车在冬天停运。").unwrap();
    let mut app = App::default();
    app.req.target = Target::file(dir.path().into());
    let doc = load(&app.req).unwrap();
    app.req.target = doc.target.clone();
    app.view.install(doc, true, 0);
    app.act(Action::Write).unwrap();
    app.act(Action::Reference).unwrap();
    app.act(Action::Focus).unwrap();
    assert!(
        matches!(&app.desk.panel,Some(crate::writing::Panel::Reference{text,..}) if text.contains("冬天"))
    );
    let scene = app.scene(1.).unwrap();
    let output = oxiview::headless::render_headless_scene(
        &scene,
        oxiview::PixelSize {
            width: app.size.width() as u32,
            height: app.size.height() as u32,
        },
    )
    .unwrap();
    assert!(
        output
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .skip(71 * app.size.width() as usize)
            .take(100 * app.size.width() as usize)
            .filter(|p| p[0] < 150)
            .count()
            > 100
    );
    assert!(!app.field.as_ref().unwrap().dirty());
    assert_eq!(
        fs::read_to_string(two).unwrap(),
        "设定集\n\n列车在冬天停运。"
    );
    app.act(Action::Reject).unwrap();
    app.scene(1.).unwrap();
}

#[cfg(unix)]
#[test]
fn suggestions_are_opt_in_and_never_replace_newer_edits() {
    struct Wake;
    impl desktop::WindowWake for Wake {
        fn wake(&self) -> std::result::Result<(), desktop::Error> {
            Ok(())
        }
    }
    fn wait(app: &mut App) {
        for _ in 0..200 {
            app.poll();
            if matches!(&app.desk.panel,Some(crate::writing::Panel::Suggestion{stream,..}) if stream.finished() && stream.error().is_none())
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(10))
        }
        panic!("no suggestion")
    }
    let (_dir, mut app) = sample("Before");
    app.act(Action::Write).unwrap();
    app.act(Action::Analyze).unwrap();
    assert!(app.desk.panel.is_none());
    app.desk.command = Some("/bin/cat".into());
    app.desk.waker = Some(desktop::WindowWaker::new(std::sync::Arc::new(Wake)));
    let s = input(&mut app);
    type_text(&mut app, &s, "故事");
    app.act(Action::Analyze).unwrap();
    wait(&mut app);
    app.act(Action::Accept).unwrap();
    assert_eq!(app.field.as_ref().unwrap().value(), "故事Before");
    app.act(Action::Continue).unwrap();
    wait(&mut app);
    app.scene(1.).unwrap();
    let s = input(&mut app);
    type_text(&mut app, &s, "新");
    app.act(Action::Accept).unwrap();
    assert_eq!(app.field.as_ref().unwrap().value(), "故事新Before");
    app.act(Action::Continue).unwrap();
    wait(&mut app);
    app.act(Action::Accept).unwrap();
    let draft = app.field.as_ref().unwrap().value();
    assert!(draft.starts_with("故事新Continue") && draft.ends_with("故事新Before"));
    assert_eq!(fs::read_to_string(&app.req.target.path).unwrap(), "Before");
}

#[test]
fn window_loop_loads_edits_and_quits() {
    use oxiview::{
        WindowAttributes,
        headless::{HeadlessPlatform, run_headless},
    };
    use oxiview_platform_headless::KeyAction;
    let interval = Duration::from_millis(16);
    let (_dir, sample) = sample("# A window\n\nUse the keyboard.");
    let target = sample.req.target;
    let (tx, rx) = mpsc::channel();
    let (done, closed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let (platform, driver) = HeadlessPlatform::new(interval).unwrap();
        let result = run_headless(
            platform,
            WindowAttributes {
                title: "PeekNib test".into(),
                logical_size: Size::new(800., 480.),
                resize_timeout: Duration::from_secs(2),
            },
            move || {
                let mut app = App::default();
                app.req.target = target;
                Ok(app)
            },
            |_, id, output| {
                tx.send((driver, id, output)).unwrap();
                Ok(())
            },
        );
        done.send(result.map_err(|e| e.to_string())).unwrap();
    });
    let timeout = Duration::from_secs(6);
    let (driver, id, output) = rx.recv_timeout(timeout).unwrap();
    let frame = |after: u64| {
        for _ in 0..200 {
            driver.advance_by(interval).unwrap();
            if let Some(out) = output
                .wait_frame_timeout(after, Duration::from_millis(20))
                .unwrap()
            {
                return out;
            }
        }
        panic!("expected a new frame after {after}");
    };
    let press = |key| {
        driver.key(id, key, KeyAction::Press, None).unwrap();
        driver.key(id, key, KeyAction::Release, None).unwrap();
    };
    let mut out = frame(0);
    for _ in 0..4 {
        press(Key::KeyI);
        out = frame(out.presents);
        if let Some(snapshot) = driver.text_input_snapshot(id).unwrap() {
            assert!(snapshot.text.starts_with("# A window"));
            break;
        }
    }
    assert!(driver.text_input_snapshot(id).unwrap().is_some());
    press(Key::Escape);
    frame(out.presents);
    // Esc exits Insert, :q closes a clean buffer from Normal.
    driver
        .key_transition(
            id,
            oxiview_platform_headless::KeyTransition {
                code: Key::Semicolon,
                logical: Key::Semicolon.us_logical_key(),
                modifiers: KeyModifiers {
                    shift: true,
                    ..Default::default()
                },
                pressed: true,
                repeat: false,
                timestamp: None,
            },
        )
        .unwrap();
    press(Key::KeyQ);
    press(Key::Enter);
    closed.recv_timeout(timeout).unwrap().unwrap();
    worker.join().unwrap();
}

#[test]
fn markdown_grid_has_continuous_rules_and_searchable_cells() {
    let (_dir, mut app) =
        sample("| 输入 | 行为 |\n|---|---|\n| Markdown | 第一行<br>第二行 |\n| `gg` | 顶部 |");
    app.view.find("gg".into(), false);
    assert_eq!(app.view.matches, [2]);
    app.size = Size::new(480., 360.);
    let scene = app.scene(1.).unwrap();
    let image = oxiview::headless::render_headless_scene(
        &scene,
        oxiview::PixelSize {
            width: 480,
            height: 360,
        },
    )
    .unwrap();
    let pixels = image.pixels().as_chunks::<4>().0;
    let color = |x: usize, y: usize| pixels[y * 480 + x];
    // The two outer borders and one shared interior divider must extend
    // from the header through both rows, including the wrapped cell.
    let first = TOP as usize + 24;
    let border = color(32, first);
    assert_ne!(border, color(31, first));
    let rules = (0..480)
        .filter(|&x| (first..first + 125).all(|y| color(x, y) == border))
        .count();
    assert_eq!(rules, 3);
    assert!(pixels.iter().any(|pixel| pixel[..3] == [0xff, 0xda, 0x71]));
    app.view.active = 2;
    app.key(Key::KeyY, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert!(
        matches!(app.commands.last(),Some(Cmd::Clipboard(desktop::ClipboardRequest::Write{text,..})) if text=="gg\t顶部")
    );
}

fn command(app: &mut App, code: Key) {
    app.handle(&Event::Key {
        code,
        logical: code.us_logical_key(),
        modifiers: KeyModifiers {
            meta: true,
            ..Default::default()
        },
        pressed: true,
        repeat: false,
        timestamp: Duration::from_millis(1),
    })
    .unwrap();
}

#[test]
fn split_follows_committed_source_and_survives_skin_and_read_switches() {
    let (_dir, mut app) = sample("# 标题\n\n正文");
    assert_eq!(app.mode, ViewMode::Read);
    assert_eq!(app.skin, Skin::Porcelain);
    command(&mut app, Key::Digit3);
    assert_eq!(app.mode, ViewMode::Split);
    let s = input(&mut app);
    edit(
        &mut app,
        &s,
        TextInputEdit::SetMarked {
            range: 0..0,
            text: "yu".into(),
            selection: 2..2,
        },
    );
    let s = input(&mut app);
    let Some(Body::Rich(_, source, _)) = app.view.body() else {
        panic!()
    };
    assert_eq!(source, "# 标题\n\n正文");
    app.set_mode(ViewMode::Read).unwrap();
    assert!(app.writing());
    type_text(&mut app, &s, "# 雨\n");
    let Some(Body::Rich(doc, source, _)) = app.view.body() else {
        panic!()
    };
    assert_eq!(doc.rows[0].text(), "雨");
    assert_eq!(source, "# 雨\n# 标题\n\n正文");
    assert_eq!(app.view.nav.len(), 2);
    let edited = input(&mut app);
    app.set_skin(Skin::Islet);
    assert_eq!(app.mode, ViewMode::Split);
    assert!(app.regions.editor.edges()[2] < app.regions.preview.edges()[0]);
    command(&mut app, Key::Digit1);
    assert!(!app.writing());
    assert!(app.dirty());
    assert!(!app.should_close());
    command(&mut app, Key::Digit2);
    assert_eq!(app.mode, ViewMode::Write);
    let resumed = input(&mut app);
    assert_eq!(resumed.text, edited.text);
    assert_eq!(resumed.selection, edited.selection);
    assert!(resumed.can_undo);
    edit(
        &mut app,
        &edited,
        TextInputEdit::Commit {
            range: 0..0,
            text: "Stale".into(),
            kind: TextCommitKind::Typing,
        },
    );
    assert_eq!(app.field.as_ref().unwrap().value(), edited.text);
    command(&mut app, Key::Digit3);
    app.handle(&Event::EditAction {
        action: desktop::EditAction::Undo,
        timestamp: Duration::from_secs(3),
    })
    .unwrap();
    assert_eq!(app.field.as_ref().unwrap().value(), "# 标题\n\n正文");
    assert_eq!(app.view.nav.len(), 1);
    assert!(!app.dirty());
}

#[test]
fn parked_draft_survives_watch_open_close_find_and_disk_conflict() {
    let (dir, mut app) = sample("Original");
    let path = app.req.target.path.clone();
    app.act(Action::Write).unwrap();
    let s = input(&mut app);
    type_text(&mut app, &s, "Draft ");
    app.act(Action::Read).unwrap();
    let (send, _) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    app.worker = Some(Worker { send, results });
    fs::write(&path, "External").unwrap();
    tx.send((app.serial, Ok(load(&app.req).unwrap()))).unwrap();
    app.poll();
    let Some(Body::Rich(_, source, _)) = app.view.body() else {
        panic!()
    };
    assert_eq!(source, "Draft Original");
    app.open(Target::file(dir.path().join("other.md")));
    assert_eq!(app.req.target.path, path);
    app.act(Action::Find).unwrap();
    assert!(!app.should_close());
    app.finish(false).unwrap();
    app.key(Key::KeyQ, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert!(!app.commands.iter().any(|c| matches!(c, Cmd::Close)));
    command(&mut app, Key::KeyS);
    assert!(app.notice.contains("changed on disk"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "External");
    app.key(Key::Escape, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert_eq!(app.mode, ViewMode::Write);
    assert_eq!(app.field.as_ref().unwrap().value(), "Draft Original");
    app.finish(true).unwrap();
    assert!(!app.dirty());
    assert!(app.should_close());
}

#[test]
fn readonly_source_in_split_is_not_promoted_to_writable() {
    let (_dir, mut app) = sample("fn main() {}");
    app.req.target.format = Some("rs".into());
    app.view.install(load(&app.req).unwrap(), true, 0);
    assert!(!app.can_write());
    app.keys.vim = false;
    app.key(Key::KeyV, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert_eq!(app.mode, ViewMode::Split);
    let s = input(&mut app);
    assert!(s.read_only);
    type_text(&mut app, &s, "do not insert");
    app.set_mode(ViewMode::Write).unwrap();
    assert_eq!(app.mode, ViewMode::Split);
    assert!(!app.dirty());
    assert_eq!(app.field.as_ref().unwrap().value(), "fn main() {}");
    app.set_mode(ViewMode::Read).unwrap();
    assert!(!app.can_write());
}

#[test]
fn command_menu_suspends_the_editor_and_supports_keyboard_navigation() {
    let (_dir, mut app) = sample("Text");
    command(&mut app, Key::Digit2);
    let s = input(&mut app);
    command(&mut app, Key::KeyK);
    assert!(app.menu);
    type_text(&mut app, &s, "Stale");
    let press = |app: &mut App, code: Key| {
        app.handle(&Event::Key {
            code,
            logical: code.us_logical_key(),
            modifiers: KeyModifiers::default(),
            pressed: true,
            repeat: false,
            timestamp: Duration::ZERO,
        })
        .unwrap();
    };
    let idx = app
        .menu_items()
        .iter()
        .position(|i| i.2 == Action::Split)
        .unwrap();
    for _ in 0..idx {
        press(&mut app, Key::ArrowDown);
    }
    assert_eq!(app.menu_index, idx);
    press(&mut app, Key::Enter);
    assert!(!app.menu);
    assert_eq!(app.mode, ViewMode::Split);
    let now = input(&mut app);
    assert_ne!(s.session, now.session);
    assert_eq!(s.text, now.text);
}

#[test]
fn split_scroll_tracks_source_lines_in_both_directions() {
    let sample_text = (1..151).map(|i| format!("Line {i}\n")).collect::<String>();
    let (_dir, mut app) = sample(&sample_text);
    app.set_mode(ViewMode::Split).unwrap();
    let paint = |app: &mut App| {
        let mut fonts = TextSystem::new();
        let mut c = Canvas::new(&mut fonts, 1., Palette::new(false), None).unwrap();
        app.view.render(&mut c, app.regions.preview).unwrap();
    };
    let scroll = |app: &mut App, area: Rect| {
        let origin = area.origin();
        app.handle(&Event::Wheel {
            position: Point::new(origin.x() + 65., origin.y() + 20.),
            delta_x: 0.,
            delta_y: 340.,
            timestamp: Duration::from_secs(3),
        })
        .unwrap();
    };
    paint(&mut app);
    let regions = app.regions;
    scroll(&mut app, regions.editor);
    paint(&mut app);
    let first = app.view.first_line();
    assert!(first > 5);
    assert_eq!(
        first,
        app.field.as_mut().unwrap().first_line(app.size).unwrap()
    );
    scroll(&mut app, regions.preview);
    paint(&mut app);
    let next = app.view.first_line();
    assert!(next > first);
    assert_eq!(
        next,
        app.field.as_mut().unwrap().first_line(app.size).unwrap()
    );
    app.act(Action::Row(50)).unwrap();
    assert_eq!(app.field.as_ref().unwrap().caret_line(), 51);
}

#[test]
fn skin_shortcut_persists_choice_without_changing_document_mode() {
    use crate::appearance::preferred_skin;
    let (_dir, mut app) = sample("# 第一章\n\n雨停了。");
    command(&mut app, Key::Digit3);
    let s = input(&mut app);
    type_text(&mut app, &s, "序\n");
    app.handle(&Event::Key {
        code: Key::KeyS,
        logical: Key::KeyS.us_logical_key(),
        modifiers: KeyModifiers {
            meta: true,
            shift: true,
            ..Default::default()
        },
        pressed: true,
        repeat: false,
        timestamp: Duration::ZERO,
    })
    .unwrap();
    assert_eq!(app.mode, ViewMode::Split);
    assert_eq!(app.skin, Skin::Islet);
    assert_eq!(preferred_skin(), Skin::Islet);
    assert_eq!(
        fs::read_to_string(scratch().unwrap().join("skin"))
            .unwrap()
            .trim(),
        "islet"
    );
    assert_eq!(
        fs::read_to_string(&app.req.target.path).unwrap(),
        "# 第一章\n\n雨停了。"
    );
    assert!(app.dirty());
    command(&mut app, Key::Digit1);
    assert_eq!(app.mode, ViewMode::Read);
    assert_eq!(app.skin, Skin::Islet);
    command(&mut app, Key::Digit2);
    assert_eq!(app.mode, ViewMode::Write);
    assert_eq!(app.skin, Skin::Islet);
    assert_eq!(
        app.field.as_ref().unwrap().value(),
        "序\n# 第一章\n\n雨停了。"
    );
    command(&mut app, Key::Digit1);
    app.key(Key::KeyS, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert_eq!(preferred_skin(), Skin::Porcelain);
    assert_eq!(app.mode, ViewMode::Read);
    assert!(app.dirty());
    click_control(&mut app, Action::Split);
    click_control(&mut app, Action::Skin);
    assert_eq!(app.skin, Skin::Islet);
    assert_eq!(preferred_skin(), Skin::Islet);
    assert_eq!(app.mode, ViewMode::Split);
    click_control(&mut app, Action::Skin);
    assert_eq!(preferred_skin(), Skin::Porcelain);
}

#[test]
fn requested_mode_is_applied_only_after_file_load() {
    let (_dir, mut app) = sample("# Alpha\n\n# Beta");
    let (send, _) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    app.worker = Some(Worker { send, results });
    app.view = Preview::new();
    app.skin = Skin::Islet;
    app.initial_mode = Some(ViewMode::Split);
    app.busy = true;
    tx.send((app.serial, Ok(load(&app.req).unwrap()))).unwrap();
    assert!(app.poll());
    assert_eq!(app.mode, ViewMode::Split);
    assert_eq!(app.view.mode, ViewMode::Split);
    assert_eq!(app.view.skin, Skin::Islet);
    assert_eq!(app.initial_mode, None);
    assert!(app.writing());
    app.set_mode(ViewMode::Read).unwrap();
    tx.send((app.serial, Ok(load(&app.req).unwrap()))).unwrap();
    assert!(app.poll());
    assert_eq!(app.mode, ViewMode::Read);
    assert_eq!(app.skin, Skin::Islet);
}

fn click_control(app: &mut App, action: Action) {
    app.scene(1.).unwrap();
    let (rect, _) = app
        .view
        .hits
        .0
        .iter()
        .rev()
        .find(|(_, a)| *a == action)
        .expect("control mounted");
    let [left, top, right, bottom] = rect.edges();
    let position = Point::new((left + right) * 0.5, (top + bottom) * 0.5);
    app.handle(&Event::PointerMoved {
        position,
        timestamp: Duration::ZERO,
    })
    .unwrap();
    assert_eq!(app.pointer, Some(position));
    for pressed in [true, false] {
        app.handle(&Event::PointerButton {
            position,
            button: desktop::PointerButton::Primary,
            pressed,
            timestamp: Duration::ZERO,
        })
        .unwrap();
    }
}

#[test]
fn segmented_controls_and_floating_dock_keep_edit_focus() {
    let (_dir, mut app) = sample("# Chapter 1\n\nContent");
    app.set_skin(Skin::Islet);
    click_control(&mut app, Action::Write);
    let s = input(&mut app);
    type_text(&mut app, &s, "新");
    click_control(&mut app, Action::Focus);
    assert!(app.field.as_ref().unwrap().focus);
    click_control(&mut app, Action::Split);
    assert_eq!(app.mode, ViewMode::Split);
    click_control(&mut app, Action::Read);
    assert_eq!(app.mode, ViewMode::Read);
    assert!(app.dirty());
    click_control(&mut app, Action::Save);
    assert_eq!(
        fs::read_to_string(&app.req.target.path).unwrap(),
        "新# Chapter 1\n\nContent"
    );
    assert!(!app.dirty());
}

#[test]
fn command_overlay_clicks_win_over_source_and_preview_hits() {
    let (_dir, mut app) = sample("# Test\n\nBody");
    click_control(&mut app, Action::Menu);
    assert!(app.menu);
    click_control(&mut app, Action::Split);
    assert_eq!(app.mode, ViewMode::Split);
    assert!(!app.menu);
    click_control(&mut app, Action::Menu);
    app.scene(1.).unwrap();
    let p = app.regions.editor.origin();
    app.handle(&Event::PointerButton {
        button: desktop::PointerButton::Primary,
        pressed: true,
        position: Point::new(p.x() + 1., p.y() + 1.),
        timestamp: Duration::ZERO,
    })
    .unwrap();
    assert!(!app.menu);
    assert_eq!(app.mode, ViewMode::Split);
    assert_eq!(app.field.as_ref().unwrap().value(), "# Test\n\nBody");
    let s = input(&mut app);
    type_text(&mut app, &s, "a");
    assert!(app.dirty());
}

#[test]
fn write_outline_and_find_use_draft_lines() {
    let (_dir, mut app) = sample("# One\n\n# Two");
    app.set_skin(Skin::Islet);
    app.set_mode(ViewMode::Write).unwrap();
    let s = input(&mut app);
    type_text(&mut app, &s, "# New\n");
    assert_eq!(app.view.nav[0].label, "New");
    app.act(Action::Nav(2)).unwrap();
    assert_eq!(app.field.as_ref().unwrap().caret_line(), 4);
    for (mode, key, query) in [
        (ViewMode::Write, Key::KeyF, "New"),
        (ViewMode::Split, Key::KeyL, "2"),
    ] {
        app.set_mode(mode).unwrap();
        command(&mut app, key);
        let s = input(&mut app);
        type_text(&mut app, &s, query);
        app.submit();
        assert!(app.dirty());
        if key == Key::KeyF {
            assert_eq!(app.view.matches, [0]);
        } else {
            assert_eq!(app.view.line(), 2);
        }
        app.set_mode(mode).unwrap();
        assert_eq!(app.field.as_ref().unwrap().value(), "# New\n# One\n\n# Two");
    }
    assert_eq!(
        fs::read_to_string(app.req.target.path).unwrap(),
        "# One\n\n# Two"
    );
}

#[test]
fn keyboard_navigation_scrolls_within_shorter_floating_sidebar() {
    let text = (0..40)
        .map(|i| format!("# Chapter {i}\n"))
        .collect::<String>();
    let (_dir, mut app) = sample(&text);
    app.set_skin(Skin::Islet);
    app.key(Key::Tab, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    for _ in 0..30 {
        app.key(Key::KeyJ, KeyModifiers::default(), Duration::ZERO)
            .unwrap()
    }
    let capacity = ((app.regions.sidebar.size().height() - 48.) / 30.) as usize;
    assert_eq!(app.view.nav_cursor, 30);
    assert_eq!(app.view.nav_top, 31 - capacity);
    app.key(Key::Enter, KeyModifiers::default(), Duration::ZERO)
        .unwrap();
    assert_eq!(app.view.line(), 31);
}

#[test]
fn split_divider_captures_pointer_clamps_and_releases_without_editing() {
    let (_dir, mut app) = sample("# One\n\n# Two");
    app.set_mode(ViewMode::Split).unwrap();
    let seam = app.regions.preview.origin().x() - 1.;
    let button = |x, pressed| Event::PointerButton {
        position: Point::new(x, 211.),
        button: desktop::PointerButton::Primary,
        pressed,
        timestamp: Duration::ZERO,
    };
    let movement = |x| Event::PointerMoved {
        position: Point::new(x, 211.),
        timestamp: Duration::ZERO,
    };
    app.handle(&button(seam + 3., true)).unwrap();
    app.handle(&movement(604.)).unwrap();
    assert_eq!(app.regions.preview.origin().x(), 602.);
    let mut commands = vec![];
    app.flush_platform(&mut commands).unwrap();
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Cmd::SetPointerCursor(oxiview::PointerCursor::ColResize)))
    );
    app.handle(&button(1500., false)).unwrap();
    assert_eq!(app.split_ratio, 0.72);
    app.handle(&movement(230.)).unwrap();
    assert_eq!(app.split_ratio, 0.72);
    let seam = app.regions.preview.origin().x() - 1.;
    app.handle(&button(seam, true)).unwrap();
    app.handle(&movement(2.)).unwrap();
    assert_eq!(app.split_ratio, 0.28);
    app.handle(&Event::ActivationChanged {
        active: false,
        timestamp: Duration::ZERO,
    })
    .unwrap();
    app.handle(&movement(520.)).unwrap();
    assert_eq!(app.split_ratio, 0.28);
    assert!(!app.dirty());
    assert_eq!(app.field.as_ref().unwrap().caret_line(), 1);
}

fn ctrl_event(code: Key) -> Event {
    Event::Key {
        code,
        logical: code.us_logical_key(),
        modifiers: KeyModifiers {
            control: true,
            ..Default::default()
        },
        pressed: true,
        repeat: false,
        timestamp: Duration::from_millis(10),
    }
}

#[test]
fn vim_scroll_shortcuts_use_preview_height_without_triggering_letter_actions() {
    let (_dir, mut app) = sample(&"一行文字\n".repeat(240));
    app.editor = Some(String::new());
    for skin in [Skin::Porcelain, Skin::Islet] {
        app.set_skin(skin);
        app.scene(1.).unwrap();
        let height = app.regions.preview.size().height();
        let sidebar = app.view.sidebar;
        let page = height - 32.;
        for (code, expected) in [
            (Key::KeyF, page),
            (Key::KeyB, 0.),
            (Key::KeyD, height / 2.),
            (Key::KeyU, 0.),
            (Key::KeyE, 32.),
            (Key::KeyY, 0.),
            (Key::KeyB, 0.),
        ] {
            assert!(app.handle(&ctrl_event(code)).unwrap());
            settle(&mut app);
            assert!(
                (app.view.y - expected).abs() < 1e-6,
                "{skin:?} {code:?}: {}",
                app.view.y
            );
            assert_eq!(app.view.sidebar, sidebar);
            assert!(app.field.is_none());
            assert!(app.commands.is_empty());
            assert!(app.notice.is_empty());
        }
        let mut event = ctrl_event(Key::KeyD);
        if let Event::Key { repeat, .. } = &mut event {
            *repeat = true
        }
        app.handle(&event).unwrap();
        settle(&mut app);
        assert!((app.view.y - height / 2.).abs() < 1e-6);
        if let Event::Key { pressed, .. } = &mut event {
            *pressed = false
        }
        app.handle(&event).unwrap();
        settle(&mut app);
        assert!((app.view.y - height / 2.).abs() < 1e-6);
        app.view.scroll(0., -height);
    }
}

#[test]
fn ctrl_scrolling_does_not_take_over_text_fields() {
    let (_dir, mut app) = sample(&"One line\n".repeat(100));
    app.scene(1.).unwrap();
    command(&mut app, Key::KeyF);
    assert!(app.field.as_ref().unwrap().mode == Mode::Find);
    for mode in [ViewMode::Read, ViewMode::Write, ViewMode::Split] {
        if mode != ViewMode::Read {
            app.set_mode(mode).unwrap()
        }
        let snapshot = input(&mut app);
        let y = app.view.y;
        for key in [
            Key::KeyF,
            Key::KeyB,
            Key::KeyD,
            Key::KeyU,
            Key::KeyE,
            Key::KeyY,
        ] {
            app.handle(&ctrl_event(key)).unwrap();
            assert_eq!(app.mode, mode);
            assert_eq!(app.view.y, y);
            assert_eq!(app.field.as_ref().unwrap().value(), snapshot.text);
        }
        assert!(app.field.is_some());
    }
}

fn tick(ms: u64) -> Event {
    Event::Frame {
        predicted_presentation_timestamp: Duration::from_millis(ms),
        refresh_interval: Duration::from_millis(10),
    }
}

fn settle(app: &mut App) {
    for n in 1..=35 {
        if !app.motion.active() {
            return;
        }
        app.handle(&tick(n * 10)).unwrap();
    }
    assert!(!app.motion.active());
}

#[test]
fn scrolling_retargets_without_backlog_and_gestures_take_over() {
    let (_dir, mut app) = sample(&"A line\n".repeat(500));
    app.scene(1.).unwrap();
    let half = app.view.view_height / 2.;
    app.handle(&ctrl_event(Key::KeyD)).unwrap();
    assert_eq!(app.view.y, 0.);
    app.handle(&tick(10)).unwrap();
    let first = app.view.y;
    assert!(first > 0. && first < half / 4.);
    app.handle(&ctrl_event(Key::KeyD)).unwrap();
    assert_eq!(app.view.y, first);
    app.handle(&tick(20)).unwrap();
    assert!(app.view.y > first);
    app.handle(&tick(300)).unwrap();
    assert!((app.view.y - 2. * half).abs() < 1e-6);

    app.handle(&ctrl_event(Key::KeyF)).unwrap();
    app.handle(&tick(320)).unwrap();
    let before = app.view.y;
    app.handle(&ctrl_event(Key::KeyU)).unwrap();
    app.handle(&tick(330)).unwrap();
    assert!(app.view.y < before);
    let y = app.view.y;
    app.handle(&Event::Scroll {
        position: Point::new(500., 320.),
        delta_x: 0.,
        delta_y: 3.5,
        phase: desktop::ScrollPhase::Update,
        timestamp: Duration::from_millis(332),
    })
    .unwrap();
    assert!(!app.motion.active());
    assert_eq!(app.view.y, y + 3.5);
    assert!(!app.handle(&tick(360)).unwrap());
    assert_eq!(app.view.y, y + 3.5);
}

#[test]
fn frame_demand_ends_on_the_final_presented_step() {
    use oxiview::window::FrameKind;
    struct Wake;
    impl desktop::WindowWake for Wake {
        fn wake(&self) -> std::result::Result<(), desktop::Error> {
            Ok(())
        }
    }
    let waker = desktop::WindowWaker::new(std::sync::Arc::new(Wake));
    let (_dir, mut app) = sample(&"平滑翻页，保留阅读位置。\n".repeat(200));
    app.scene(1.).unwrap();
    let distance = app.view.view_height - 32.;
    let mut scheduler = Scheduler::default();
    // Fixture is already installed, so don't request another open on this turn.
    app.worker = Some(Worker::new(waker.clone(), false));
    app.event(&ctrl_event(Key::KeyF), &mut scheduler, &waker)
        .unwrap();
    let mut count = 0;
    while scheduler.schedule().request_frame {
        count += 1;
        assert!(count <= 24);
        let at = Duration::from_millis(count * 10);
        let before = app.view.y;
        app.event(&tick(count * 10), &mut scheduler, &waker)
            .unwrap();
        assert!(scheduler.frame());
        app.scene(1.).unwrap();
        assert!(app.view.y > before && app.view.y <= distance + 1e-6);
        scheduler.produced(
            FrameTiming {
                predicted_presentation_timestamp: at,
                refresh_interval: Duration::from_millis(10),
                kind: FrameKind::Vsync,
            },
            at,
        );
    }
    assert!(count > 10);
    assert!((app.view.y - distance).abs() < 1e-6);
    assert!(!app.motion.active());
}

#[test]
fn reduce_motion_and_precise_wheel_input() {
    let (_dir, mut app) = sample(&"row\n".repeat(200));
    app.scene(1.).unwrap();
    let wheel = Event::Wheel {
        position: Point::new(520., 200.),
        delta_x: 0.,
        delta_y: 90.,
        timestamp: Duration::ZERO,
    };
    app.handle(&wheel).unwrap();
    assert!(app.motion.active());
    app.handle(&tick(10)).unwrap();
    assert!((0.0..90.).contains(&app.view.y));
    settle(&mut app);
    assert!((app.view.y - 90.).abs() < 1e-6);
    let prefs = desktop::SystemPreferences {
        reduced_motion: Some(true),
        ..Default::default()
    };
    app.initialize_preferences(prefs).unwrap();
    app.handle(&ctrl_event(Key::KeyD)).unwrap();
    assert!(!app.motion.active());
    assert!((app.view.y - 90. - app.view.view_height * 0.5).abs() < 1e-6);
}

#[test]
fn repeated_match_jump_tracks_target_during_animation() {
    let text = (0..240)
        .map(|i| format!("{} {i}\n", if i % 50 == 0 { "needle" } else { "line" }))
        .collect::<String>();
    let (_dir, mut app) = sample(&text);
    app.scene(1.).unwrap();
    app.view.find("needle".into(), false);
    for n in 1..=2 {
        app.key(
            Key::KeyN,
            KeyModifiers::default(),
            Duration::from_millis(10 * n),
        )
        .unwrap();
        app.handle(&tick(10 * n)).unwrap();
        app.scene(1.).unwrap();
        assert!(app.view.first < 50);
    }
    app.handle(&tick(350)).unwrap();
    app.scene(1.).unwrap();
    assert_eq!(app.view.first_line(), 101);
    assert!(!app.motion.active());
}

#[test]
fn far_jumps_slide_endpoint_pages_and_land_exactly() {
    let (_dir, mut app) = sample(&"row\n".repeat(5000));
    app.scene(1.).unwrap();
    for key in [Key::End, Key::Home] {
        app.key(key, KeyModifiers::default(), Duration::ZERO)
            .unwrap();
        for ms in [10, 110] {
            app.handle(&tick(ms)).unwrap();
            app.scene(1.).unwrap();
        }
        let rows: Vec<usize> = app
            .view
            .hits
            .0
            .iter()
            .filter_map(|(rect, a)| {
                if let Action::Row(i) = a {
                    assert!(rect.edges()[1] >= app.regions.preview.edges()[1]);
                    assert!(rect.edges()[3] <= app.regions.preview.edges()[3]);
                    Some(*i)
                } else {
                    None
                }
            })
            .collect();
        assert!(rows.iter().any(|&i| i < 40));
        assert!(rows.iter().any(|&i| i > 4960));
        assert!(rows.iter().all(|&i| !(40..=4960).contains(&i)));
        app.handle(&tick(340)).unwrap();
        app.scene(1.).unwrap();
        assert!(!app.motion.active());
        assert_eq!(
            app.view.y,
            if key == Key::End { app.view.max_y } else { 0. }
        );
    }
}

fn press_key(app: &mut App, code: Key, shift: bool) {
    app.handle(&Event::Key {
        code,
        logical: code.us_logical_key(),
        modifiers: KeyModifiers {
            shift,
            ..Default::default()
        },
        pressed: true,
        repeat: false,
        timestamp: Duration::from_millis(10),
    })
    .unwrap();
}

fn modified(app: &mut App, code: Key, modifiers: KeyModifiers) {
    app.handle(&Event::Key {
        code,
        logical: code.us_logical_key(),
        modifiers,
        pressed: true,
        repeat: false,
        timestamp: Duration::from_millis(50),
    })
    .unwrap();
}
fn keys(app: &mut App, s: &str) {
    for ch in s.chars() {
        let key = match ch {
            ':' => Key::Semicolon,
            '/' => Key::Slash,
            '!' => Key::Digit1,
            ' ' => Key::Space,
            '\n' => Key::Enter,
            _ => Key::from_name(&format!("Key{}", ch.to_ascii_uppercase())).unwrap(),
        };
        press_key(app, key, ch.is_uppercase() || matches!(ch, ':' | '!'));
    }
}
fn load_pending(app: &mut App) {
    let (send, _) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    tx.send((app.serial, load(&app.req))).unwrap();
    app.worker = Some(Worker { send, results });
    assert!(app.poll());
    app.worker = None;
    app.scene(1.).unwrap();
}

#[test]
fn default_normal_and_ex_save_quit_require_successful_write() {
    let (_dir, mut app) = sample("alpha beta");
    let path = app.req.target.path.clone();
    command(&mut app, Key::Digit2);
    assert_eq!(app.field.as_ref().unwrap().vim_mode(), VimMode::Normal);
    keys(&mut app, "dw");
    assert_eq!(app.field.as_ref().unwrap().value(), "beta");
    keys(&mut app, "u");
    assert!(!app.dirty());
    app.handle(&ctrl_event(Key::KeyR)).unwrap();
    assert_eq!(app.field.as_ref().unwrap().value(), "beta");
    keys(&mut app, ":q\n");
    assert!(app.dirty());
    assert!(!app.commands.iter().any(|c| matches!(c, Cmd::Close)));
    fs::write(&path, "external").unwrap();
    keys(&mut app, ":wq\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), "external");
    assert!(app.notice.contains("changed on disk"));
    assert!(!app.commands.iter().any(|c| matches!(c, Cmd::Close)));
    fs::write(&path, "alpha beta").unwrap();
    keys(&mut app, ":wq\n");
    assert_eq!(fs::read_to_string(path).unwrap(), "beta");
    assert!(app.commands.iter().any(|c| matches!(c, Cmd::Close)));
}

#[test]
fn leader_search_and_file_picker_restore_drafts_and_history() {
    let (dir, mut app) = sample("初稿");
    let second = dir.path().join("second.md");
    fs::write(&second, "Second").unwrap();
    command(&mut app, Key::Digit2);
    keys(&mut app, "i");
    let s = input(&mut app);
    type_text(&mut app, &s, "藏在草稿的词 ");
    press_key(&mut app, Key::Escape, false);
    assert!(app.dirty());
    keys(&mut app, " ff");
    assert!(matches!(
        app.finder.as_ref().map(|p| p.kind),
        Some(Kind::Files)
    ));
    let s = input(&mut app);
    type_text(&mut app, &s, "second");
    press_key(&mut app, Key::Enter, false);
    assert!(app.finder.is_none());
    assert_eq!(app.req.target.path, second);
    load_pending(&mut app);
    assert_eq!(app.buffer_count(), 2);
    assert!(!app.should_close());
    keys(&mut app, " sg");
    assert!(matches!(
        app.finder.as_ref().map(|p| p.kind),
        Some(Kind::Grep)
    ));
    let s = input(&mut app);
    type_text(&mut app, &s, "草稿");
    press_key(&mut app, Key::Enter, false);
    assert!(app.dirty());
    assert_eq!(app.field.as_ref().unwrap().position(), (1, 3));
    assert_eq!(fs::read_to_string(&app.req.target.path).unwrap(), "初稿");
    app.handle(&ctrl_event(Key::KeyO)).unwrap();
    assert_eq!(app.req.target.path, second);
    app.handle(&ctrl_event(Key::KeyI)).unwrap();
    assert_eq!(app.field.as_ref().unwrap().position(), (1, 3));
    assert!(app.dirty());
    app.handle(&ctrl_event(Key::Tab)).unwrap();
    assert_eq!(app.req.target.path, second);
    modified(
        &mut app,
        Key::Tab,
        KeyModifiers {
            control: true,
            shift: true,
            ..Default::default()
        },
    );
    assert!(app.dirty());
    keys(&mut app, "u");
    assert!(!app.dirty());
    assert_eq!(app.field.as_ref().unwrap().value(), "初稿");
    keys(&mut app, " bb");
    assert!(matches!(
        app.finder.as_ref().map(|p| p.kind),
        Some(Kind::Buffers)
    ));
}

#[test]
fn option_tab_cycles_panes_and_back_without_changing_content() {
    let (_dir, mut app) = sample("# 主题\n\n标题\n\n# 第二段");
    app.set_skin(Skin::Islet);
    command(&mut app, Key::Digit3);
    let tab = |app: &mut App, shift| {
        modified(
            app,
            Key::Tab,
            KeyModifiers {
                alt: true,
                shift,
                ..Default::default()
            },
        )
    };
    assert!(app.source_focused());
    tab(&mut app, false);
    assert!(app.reading_focus());
    keys(&mut app, "ve");
    assert!(app.view.read_selection().is_some());
    tab(&mut app, false);
    assert!(app.view.focus_nav);
    tab(&mut app, true);
    assert!(app.reading_focus());
    app.handle(&ctrl_event(Key::KeyH)).unwrap();
    assert!(app.source_focused());
    app.handle(&ctrl_event(Key::KeyL)).unwrap();
    assert!(app.reading_focus());
    assert!(!app.dirty());
}

#[test]
fn visual_yank_pastes_into_another_buffer_and_undo_stays_local() {
    let (dir, mut app) = sample("alpha beta\nnext");
    app.scene(1.).unwrap();
    keys(&mut app, "ve");
    assert_eq!(app.view.read_selection().as_deref(), Some("alpha"));
    keys(&mut app, "y");
    assert!(app.commands.iter().any(|cmd|matches!(cmd,Cmd::Clipboard(desktop::ClipboardRequest::Write{text,..}) if text=="alpha")));
    let second = dir.path().join("test.txt");
    fs::write(&second, "other").unwrap();
    app.open_buffer(Target::file(second)).unwrap();
    load_pending(&mut app);
    command(&mut app, Key::Digit2);
    keys(&mut app, "P");
    assert_eq!(app.field.as_ref().unwrap().value(), "alphaother");
    keys(&mut app, ":q!\n");
    assert_eq!(app.buffer_count(), 1);
    assert_eq!(app.req.target.name(), "chapter.md");
    assert!(!app.dirty());
    assert_eq!(
        fs::read_to_string(dir.path().join("test.txt")).unwrap(),
        "other"
    );
    keys(&mut app, "Vj");
    assert_eq!(
        app.view.read_selection().as_deref(),
        Some("alpha beta\nnext")
    );
}

#[test]
fn editor_search_and_gg_record_exact_jump_origins() {
    let (_dir, mut app) = sample("abcde\nsecond line\nthird line\nlast");
    command(&mut app, Key::Digit3);
    keys(&mut app, "jll");
    let start = app.field.as_ref().unwrap().position();
    assert_eq!(start, (2, 3));
    keys(&mut app, "/");
    let s = input(&mut app);
    type_text(&mut app, &s, "last");
    press_key(&mut app, Key::Enter, false);
    app.handle(&ctrl_event(Key::KeyO)).unwrap();
    assert!(app.source_focused());
    assert_eq!(app.mode, ViewMode::Split);
    assert_eq!(app.field.as_ref().unwrap().position(), start);
    keys(&mut app, "Ggg");
    assert_eq!(app.field.as_ref().unwrap().caret_line(), 1);
    app.handle(&ctrl_event(Key::KeyO)).unwrap();
    assert_eq!(app.field.as_ref().unwrap().caret_line(), 4);
    app.handle(&ctrl_event(Key::KeyI)).unwrap();
    assert_eq!(app.field.as_ref().unwrap().caret_line(), 1);
}

#[test]
fn vim_toggle_restores_native_typing_and_keeps_the_draft() {
    let (_dir, mut app) = sample("hello");
    command(&mut app, Key::Digit2);
    keys(&mut app, ":set novim\n");
    assert!(!app.keys.vim);
    assert!(!crate::appearance::preferred_vim());
    let s = input(&mut app);
    type_text(&mut app, &s, "测试");
    assert!(app.dirty());
    modified(
        &mut app,
        Key::KeyV,
        KeyModifiers {
            meta: true,
            shift: true,
            ..Default::default()
        },
    );
    assert!(app.keys.vim);
    assert!(crate::appearance::preferred_vim());
    assert_eq!(app.field.as_ref().unwrap().vim_mode(), VimMode::Normal);
    assert_eq!(app.field.as_ref().unwrap().value(), "测试hello");
}

#[test]
fn blink_and_modifiers_follow_window_activation() {
    let (_dir, mut app) = sample("one two");
    let mut scheduler = Scheduler::default();
    let k = ctrl_event(Key::KeyF);
    app.modifier_event(&k);
    assert!(app.modifier_held());
    app.cursor_clock(&tick(1), &mut scheduler).unwrap();
    assert!(app.reader_visible() && app.keys.blink);
    app.cursor_clock(&tick(548), &mut scheduler).unwrap();
    assert!(!app.keys.blink);
    app.modifier_event(&Event::ActivationChanged {
        active: false,
        timestamp: Duration::from_millis(555),
    });
    assert!(!app.modifier_held());
    assert!(!app.reader_visible());
}

#[test]
fn all_writes_and_keyboard_window_commands() {
    let (dir, mut app) = sample("alpha beta");
    let first = app.req.target.path.clone();
    command(&mut app, Key::Digit2);
    keys(&mut app, "dw");
    let second = dir.path().join("second.md");
    fs::write(&second, "gamma delta").unwrap();
    app.open_buffer(Target::file(second.clone())).unwrap();
    load_pending(&mut app);
    keys(&mut app, "dw:wa\n");
    assert_eq!(fs::read_to_string(&first).unwrap(), "beta");
    assert_eq!(fs::read_to_string(&second).unwrap(), "delta");
    assert!(app.should_close());
    app.handle(&ctrl_event(Key::KeyW)).unwrap();
    keys(&mut app, "v");
    assert_eq!(app.mode, ViewMode::Split);
    app.handle(&ctrl_event(Key::KeyW)).unwrap();
    press_key(&mut app, Key::Equal, false);
    assert_eq!(app.split_ratio, 0.5);
    app.handle(&ctrl_event(Key::KeyW)).unwrap();
    press_key(&mut app, Key::Period, true);
    assert!(app.split_ratio > 0.5);
    app.handle(&ctrl_event(Key::KeyW)).unwrap();
    keys(&mut app, "o");
    assert_eq!(app.mode, ViewMode::Write);
    assert!(app.source_focused());
}

#[test]
fn failed_open_restores_dirty_buffer_and_does_not_destroy_history() {
    let (dir, mut app) = sample("alpha bravo");
    command(&mut app, Key::Digit2);
    keys(&mut app, "dw");
    let before = app.req.target.path.clone();
    app.open_buffer(Target::file(dir.path().join("missing.md")))
        .unwrap();
    load_pending(&mut app);
    assert_eq!(app.req.target.path, before);
    assert!(app.source_focused());
    assert!(app.dirty());
    keys(&mut app, "u");
    assert_eq!(app.field.as_ref().unwrap().value(), "alpha bravo");
}

#[test]
fn sidebar_badges_follow_visible_entries_and_hidden_focus_is_released() {
    let text = (1..=45)
        .map(|i| format!("# Chapter {i}\n"))
        .collect::<String>();
    let (_dir, mut app) = sample(&text);
    app.set_skin(Skin::Islet);
    app.scene(1.).unwrap();
    app.view.nav_top = 10;
    modified(
        &mut app,
        Key::Digit2,
        KeyModifiers {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(app.view.line(), 12);
    command(&mut app, Key::Digit3);
    app.handle(&ctrl_event(Key::KeyH)).unwrap();
    assert!(app.view.focus_nav);
    app.set_skin(Skin::Porcelain);
    assert!(app.source_focused());
    keys(&mut app, "i");
    let s = input(&mut app);
    assert!(s.is_valid());
}

#[cfg(target_os = "macos")]
#[test]
fn finder_opens_wait_for_each_load_and_revisit_the_unsaved_draft() {
    let (dir, mut app) = sample("alpha beta");
    let original = app.req.target.path.clone();
    command(&mut app, Key::Digit2);
    keys(&mut app, "dw");
    assert!(app.dirty());

    let (send, jobs) = mpsc::channel();
    let (done, results) = mpsc::channel();
    app.worker = Some(Worker { send, results });
    let (paths, documents) = mpsc::channel();
    app.documents = Some(documents);
    let first = dir.path().join("第一章 #1.md");
    let second = dir.path().join("next.txt");
    for path in [&first, &second] {
        fs::write(path, "notes").unwrap();
        paths.send(path.clone()).unwrap();
    }
    for expected in [&first, &second] {
        assert!(app.open_documents().unwrap());
        assert!(app.busy);
        assert!(!app.open_documents().unwrap());
        let (serial, req) = jobs.try_recv().unwrap();
        assert_eq!(&req.target.path, expected);
        assert!(jobs.try_recv().is_err());
        done.send((serial, load(&req))).unwrap();
        assert!(app.poll());
    }
    assert_eq!(app.buffer_count(), 3);
    paths.send(original.clone()).unwrap();
    assert!(app.open_documents().unwrap());
    assert_eq!(app.buffer_count(), 3);
    assert_eq!(app.req.target.path, original);
    assert_eq!(app.field.as_ref().unwrap().value(), "beta");
    assert!(app.dirty());
    assert_eq!(fs::read_to_string(original).unwrap(), "alpha beta");
}
