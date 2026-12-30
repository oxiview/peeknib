use super::*;
use std::time::Duration;

const SIZE: Size = Size::new(1024., 680.);
const BODY: Rect = Rect::new(35., 90., 421., 530.);

fn writer(text: &str) -> Field {
    let mut f = Field::new(Mode::Write, text, Palette::new(false), 0).unwrap();
    f.configure(
        SIZE,
        BODY,
        ViewMode::Write,
        Skin::Porcelain,
        Palette::new(false),
        false,
    )
    .unwrap();
    f
}

#[test]
fn switching_geometry_keeps_selection_history_and_draft() {
    let mut f = writer("一\n二\n三\n");
    f.accept(0, "第一卷").unwrap();
    let model = f.field.editor();
    let selection = Selection::new(0, "第一卷".len());
    model.borrow_mut().set_selection(selection).unwrap();
    let old = model.borrow().session().unwrap();
    f.suspend().unwrap();
    assert_eq!(model.borrow().session(), None);
    f.resume().unwrap();
    assert_ne!(model.borrow().session(), Some(old));
    for (skin, mode) in [
        (Skin::Islet, ViewMode::Write),
        (Skin::Islet, ViewMode::Split),
        (Skin::Porcelain, ViewMode::Write),
    ] {
        f.configure(SIZE, BODY, mode, skin, Palette::new(true), false)
            .unwrap();
        f.paint(SIZE, 1.).unwrap();
        assert_eq!(f.field.editor().borrow().selection(), selection);
        assert!(f.dirty());
    }
    assert!(f.field.editor().borrow_mut().undo().unwrap());
    assert_eq!(f.value(), "一\n二\n三\n");
    assert!(!f.dirty());
}

#[test]
fn source_line_scroll_follows_wrapped_text_without_moving_caret() {
    let mut f = writer(
        &"短句\n\n很长很长的句子，它应当在这个很窄的分栏中完整折行而不改变源行数。\n".repeat(40),
    );
    f.configure(
        SIZE,
        BODY,
        ViewMode::Split,
        Skin::Porcelain,
        Palette::new(true),
        false,
    )
    .unwrap();
    f.set_line(24).unwrap();
    assert_eq!(f.caret_line(), 24);
    f.scroll_to_line(SIZE, 40).unwrap();
    assert_eq!(f.first_line(SIZE).unwrap(), 40);
    assert_eq!(f.caret_line(), 24);
    assert!(!f.dirty());
    let mut fonts = oxiview::text::TextSystem::default();
    let mut c = Canvas::new(&mut fonts, 1., Palette::new(true), None).unwrap();
    f.gutter(&mut c, SIZE).unwrap();
    let image = oxiview::headless::render_headless_scene(
        &c.paint,
        oxiview::PixelSize {
            width: 1024,
            height: 680,
        },
    )
    .unwrap();
    let mut only_gutter = image
        .pixels()
        .as_chunks::<4>()
        .0
        .chunks(1024)
        .flat_map(|line| &line[35..85]);
    assert!(only_gutter.any(|px| px[3] != 0));
    f.configure(
        SIZE,
        BODY,
        ViewMode::Write,
        Skin::Islet,
        Palette::new(false),
        false,
    )
    .unwrap();
    assert_eq!(f.first_line(SIZE).unwrap(), 40);
    f.set_line(usize::MAX).unwrap();
    assert_eq!(f.caret_line(), 121);
}

#[test]
fn skin_change_during_preedit_waits_for_native_commit() {
    let mut f = writer("船");
    f.enter_insert().unwrap();
    let s = f.tree.focused_text_input_snapshot(SIZE).unwrap().unwrap();
    let input = |sequence, edit| {
        WindowEvent::TextInput(TextInputEvent {
            session: s.session,
            revision: s.revision,
            sequence,
            timestamp: Duration::from_millis(sequence * 16),
            edit,
        })
    };
    f.event(
        &input(
            1,
            TextInputEdit::SetMarked {
                range: 0..0,
                text: "du".into(),
                selection: 2..2,
            },
        ),
        SIZE,
    )
    .unwrap();
    f.configure(
        SIZE,
        BODY,
        ViewMode::Write,
        Skin::Islet,
        Palette::new(true),
        false,
    )
    .unwrap();
    assert!(f.marked());
    assert_eq!(f.value(), "船");
    f.event(
        &input(
            2,
            TextInputEdit::Commit {
                range: 0..2,
                text: "渡".into(),
                kind: TextCommitKind::Composition,
            },
        ),
        SIZE,
    )
    .unwrap();
    f.configure(
        SIZE,
        BODY,
        ViewMode::Write,
        Skin::Islet,
        Palette::new(true),
        false,
    )
    .unwrap();
    assert_eq!(f.value(), "渡船");
    f.configure(
        SIZE,
        BODY,
        ViewMode::Split,
        Skin::Islet,
        Palette::new(true),
        true,
    )
    .unwrap();
    assert!(
        f.tree
            .focused_text_input_snapshot(SIZE)
            .unwrap()
            .unwrap()
            .read_only
    );
    assert!(f.accept(0, "不会出现").is_err());
}

#[test]
fn active_caret_stays_visible_during_split_reflow_and_gutter_jump() {
    let mut f =
        writer(&"长行开头，测试连续的中文段落，向下滚动，直到刚好容纳七行文字。\n".repeat(35));
    f.set_line(23).unwrap();
    f.configure(
        SIZE,
        rect(0., 10., 200., 180.),
        ViewMode::Split,
        Skin::Porcelain,
        Palette::new(false),
        false,
    )
    .unwrap();
    let state = f.tree.focused_editor_state(SIZE).unwrap().unwrap();
    assert!(state.caret.edges()[1] >= state.viewport.edges()[1] - 0.01);
    assert!(state.caret.edges()[3] <= state.viewport.edges()[3] + 0.01);
    f.scroll_to_line(SIZE, 4).unwrap();
    f.event(
        &WindowEvent::PointerButton {
            button: PointerButton::Primary,
            pressed: true,
            position: Point::new(24., 19.),
            timestamp: Duration::ZERO,
        },
        SIZE,
    )
    .unwrap();
    assert_eq!(f.caret_line(), 4);
}

fn keys(f: &mut Field, seq: &str) {
    for c in seq.chars() {
        let (code, shift) = match c {
            '$' => (KeyCode::Digit4, true),
            '%' => (KeyCode::Digit5, true),
            '^' => (KeyCode::Digit6, true),
            '.' => (KeyCode::Period, false),
            '\x1b' => (KeyCode::Escape, false),
            '0'..='9' => (KeyCode::from_name(&format!("Digit{c}")).unwrap(), false),
            _ => (
                KeyCode::from_name(&format!("Key{}", c.to_ascii_uppercase())).unwrap(),
                c.is_ascii_uppercase(),
            ),
        };
        assert!(
            f.vim_key(
                code,
                KeyModifiers {
                    shift,
                    ..Default::default()
                },
                Duration::ZERO,
                SIZE
            )
            .unwrap(),
            "{c}"
        );
    }
}
fn selection(f: &Field) -> String {
    let m = f.field.editor();
    let editor = m.borrow();
    editor.source()[editor.selection().range()].to_owned()
}
fn typing(f: &mut Field, text: &str) {
    let mut cmds = Vec::new();
    f.flush(&mut cmds, SIZE).unwrap();
    let snapshot = cmds
        .into_iter()
        .find_map(|cmd| match cmd {
            PlatformCommand::TextInput(state) => state,
            _ => None,
        })
        .unwrap();
    let input = WindowEvent::TextInput(TextInputEvent {
        session: snapshot.session,
        revision: snapshot.revision,
        sequence: snapshot.acknowledged + 1,
        timestamp: Duration::from_millis(50),
        edit: TextInputEdit::Commit {
            range: snapshot.selection,
            text: text.into(),
            kind: TextCommitKind::Typing,
        },
    });
    f.event(&input, SIZE).unwrap();
}

#[test]
fn vim_input_only_in_insert_and_toggle_preserves_selection() {
    let mut f = writer("alpha beta");
    assert_eq!(f.vim_mode(), VimMode::Normal);
    let mut cmds = vec![];
    f.flush(&mut cmds, SIZE).unwrap();
    assert!(cmds.is_empty());
    keys(&mut f, "i");
    typing(&mut f, "新");
    keys(&mut f, "\x1b");
    assert_eq!(f.position(), (1, 1));
    assert_eq!(f.value(), "新alpha beta");
    f.flush(&mut cmds, SIZE).unwrap();
    assert!(matches!(
        cmds.last(),
        Some(PlatformCommand::TextInput(None))
    ));
    keys(&mut f, "wve");
    assert_eq!(selection(&f), "alpha");
    f.set_vim(false).unwrap();
    assert_eq!(f.vim_mode(), VimMode::Insert);
    assert_eq!(selection(&f), "alpha");
    assert!(
        !f.vim_key(KeyCode::KeyX, KeyModifiers::default(), Duration::ZERO, SIZE)
            .unwrap()
    );
    f.set_vim(true).unwrap();
    assert_eq!(f.vim_mode(), VimMode::Normal);
    assert_eq!(selection(&f), "alpha");
}

#[test]
fn vim_counts_lines_and_keyboard_undo() {
    let mut f = writer("one\ntwo\nthree\nfour\nfive\n");
    keys(&mut f, "2dd");
    assert_eq!(f.value(), "three\nfour\nfive\n");
    keys(&mut f, "u");
    assert_eq!(f.value(), "one\ntwo\nthree\nfour\nfive\n");
    f.vim_key(
        KeyCode::KeyR,
        KeyModifiers {
            control: true,
            ..Default::default()
        },
        Duration::ZERO,
        SIZE,
    )
    .unwrap();
    assert_eq!(f.value(), "three\nfour\nfive\n");
    keys(&mut f, "Gdd");
    assert_eq!(f.value(), "three\nfour\n");
    assert_eq!(f.position(), (2, 1));
    keys(&mut f, "ggyyGp");
    assert_eq!(f.value(), "three\nfour\nthree\n");
    keys(&mut f, "2GdG");
    assert_eq!(f.value(), "three\n");
    keys(&mut f, "P");
    assert_eq!(f.value(), "four\nthree\nthree\n");
}

#[test]
fn vim_text_objects_replacement_and_repeat() {
    let mut f = writer("alpha beta gamma");
    keys(&mut f, "llciw");
    assert_eq!(f.vim_mode(), VimMode::Insert);
    typing(&mut f, "字");
    keys(&mut f, "\x1bw.");
    assert_eq!(f.value(), "字 字 gamma");
    keys(&mut f, "wdaw");
    assert_eq!(f.value(), "字 字");
    keys(&mut f, "0a");
    typing(&mut f, "x");
    keys(&mut f, "\x1bw.");
    assert_eq!(f.value(), "字x 字x");
    keys(&mut f, "0dw");
    // Neovim treats a Han character followed by a Latin letter as two words.
    assert_eq!(f.value(), "x 字x");
    keys(&mut f, "u0dW");
    assert_eq!(f.value(), "字x");
}

#[test]
fn vim_utf8_grapheme_movements_visual_and_yank() {
    let mut f = writer("e\u{301}界 👨‍👦 家庭\nchild\n末尾");
    keys(&mut f, "l");
    assert_eq!(f.position(), (1, 3));
    keys(&mut f, "lw");
    assert_eq!(f.position(), (1, 5));
    keys(&mut f, "x");
    assert_eq!(f.value(), "e\u{301}界  家庭\nchild\n末尾");
    keys(&mut f, "u0Vjy");
    let mut cmds = Vec::new();
    f.flush(&mut cmds, SIZE).unwrap();
    assert!(
        matches!(cmds.last(),Some(PlatformCommand::Clipboard(ClipboardRequest::Write{text,..})) if text=="e\u{301}界 👨‍👦 家庭\nchild\n")
    );
    keys(&mut f, "G$vby");
    f.flush(&mut cmds, SIZE).unwrap();
    assert!(
        matches!(cmds.last(),Some(PlatformCommand::Clipboard(ClipboardRequest::Write{text,..})) if text=="末尾")
    );
    f.set_position(1, 2).unwrap();
    assert_eq!(f.position(), (1, 1));
    keys(&mut f, "2x");
    assert_eq!(f.value(), " 👨‍👦 家庭\nchild\n末尾");
}

#[test]
fn vim_readonly_blocks_mutations_but_allows_navigation_and_yank() {
    let mut f = writer("a\nb\nc");
    f.configure(
        SIZE,
        BODY,
        ViewMode::Split,
        Skin::Porcelain,
        Palette::new(false),
        true,
    )
    .unwrap();
    keys(&mut f, "ixddccrAopPuGyy");
    assert_eq!(f.value(), "a\nb\nc");
    assert!(f.field.is_read_only());
    assert_eq!(f.position(), (3, 1));
    assert_eq!(f.vim_mode(), VimMode::Normal);
    assert_eq!(f.vim.clipboard.as_deref(), Some("c\n"));
}

#[test]
fn vim_pair_and_dollar_preserve_crlf() {
    let mut f = writer("  a(b(c)d) e\r\n123\r\n");
    keys(&mut f, "^%");
    assert_eq!(f.position(), (1, 10));
    keys(&mut f, "%d%");
    assert_eq!(f.value(), "  a e\r\n123\r\n");
    keys(&mut f, "0Do");
    typing(&mut f, "下一行");
    keys(&mut f, "\x1b");
    assert_eq!(f.value(), "\r\n下一行\r\n123\r\n");
}

#[test]
fn normal_and_insert_use_native_undo_redo_shortcuts() {
    let mut f = writer("abc");
    let shortcut = |shift| WindowEvent::Key {
        code: KeyCode::KeyZ,
        logical: KeyCode::KeyZ.us_logical_key(),
        modifiers: KeyModifiers {
            meta: cfg!(target_os = "macos"),
            control: !cfg!(target_os = "macos"),
            shift,
            ..Default::default()
        },
        pressed: true,
        repeat: false,
        timestamp: Duration::ZERO,
    };
    keys(&mut f, "x");
    f.event(&shortcut(false), SIZE).unwrap();
    assert_eq!(f.value(), "abc");
    f.event(&shortcut(true), SIZE).unwrap();
    assert_eq!(f.value(), "bc");
    keys(&mut f, "i");
    typing(&mut f, "一");
    f.event(
        &WindowEvent::EditAction {
            action: EditAction::Undo,
            timestamp: Duration::ZERO,
        },
        SIZE,
    )
    .unwrap();
    assert_eq!(f.value(), "bc");
    f.event(
        &WindowEvent::EditAction {
            action: EditAction::Redo,
            timestamp: Duration::ZERO,
        },
        SIZE,
    )
    .unwrap();
    assert_eq!(f.value(), "一bc");
}

#[test]
fn vim_change_is_one_undo_step_including_native_typing_and_dot_repeat() {
    let mut f = writer("first second");
    keys(&mut f, "ciw");
    typing(&mut f, "替换");
    keys(&mut f, "\x1bw.");
    assert_eq!(f.value(), "替换 替换");
    keys(&mut f, "u");
    assert_eq!(f.value(), "替换 second");
    f.event(
        &WindowEvent::EditAction {
            action: EditAction::Undo,
            timestamp: Duration::ZERO,
        },
        SIZE,
    )
    .unwrap();
    assert_eq!(f.value(), "first second");
    assert!(!f.dirty());
    for expected in ["替换 second", "替换 替换"] {
        f.event(
            &WindowEvent::EditAction {
                action: EditAction::Redo,
                timestamp: Duration::ZERO,
            },
            SIZE,
        )
        .unwrap();
        assert_eq!(f.value(), expected);
    }
}

#[test]
fn shared_register_round_trip_does_not_consume_clipboard_or_local_register() {
    let mut source = writer("甲\r\n乙\r\n丙");
    keys(&mut source, "Vjy");
    let (text, whole) = source.take_yank().unwrap();
    assert!(whole);
    assert_eq!(text, "甲\r\n乙\r\n");
    assert_eq!(source.take_yank(), None);
    let mut cmds = vec![];
    source.flush(&mut cmds, SIZE).unwrap();
    assert!(
        matches!(cmds.last(),Some(PlatformCommand::Clipboard(ClipboardRequest::Write{text:written,..})) if written==&text)
    );
    keys(&mut source, "P");
    assert_eq!(source.value(), "甲\r\n乙\r\n甲\r\n乙\r\n丙");
    let mut target = writer("one\ntwo");
    target.set_register(text, whole);
    assert_eq!(target.take_yank(), None);
    keys(&mut target, "p");
    assert_eq!(target.value(), "one\n甲\n乙\ntwo");
    target.set_register("new".into(), true);
    keys(&mut target, "Gp");
    assert_eq!(target.value(), "one\n甲\n乙\ntwo\nnew");
    target.set_register("第一\n第二".into(), false);
    keys(&mut target, "P");
    assert!(target.value().ends_with("第一\n第二new"));
}

#[test]
fn deletion_change_and_yank_update_register_without_automatic_clipboard_for_deletions() {
    let mut f = writer("one\r\ntwo");
    keys(&mut f, "dd");
    assert_eq!(f.take_yank(), Some(("one\r\n".into(), true)));
    assert!(f.vim.clipboard.is_none());
    keys(&mut f, "ciw");
    assert_eq!(f.take_yank(), Some(("two".into(), false)));
    assert!(f.vim.clipboard.is_none());
    typing(&mut f, "next");
    keys(&mut f, "\x1b");
    f.set_register("甲\n乙\n".into(), true);
    keys(&mut f, "P");
    assert_eq!(f.value(), "甲\n乙\nnext");
    let mut crlf = writer("one\r\ntwo");
    crlf.set_register("甲\n乙".into(), true);
    keys(&mut crlf, "P");
    assert_eq!(crlf.value(), "甲\r\n乙\r\none\r\ntwo");
}
