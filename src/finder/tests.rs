use super::*;
use oxiview::desktop::{KeyModifiers, TextCommitKind, TextInputEvent};
use std::{fs, time::Duration};

const SIZE: Size = Size::new(940., 710.);

fn key(code: Key, control: bool) -> Event {
    Event::Key {
        code,
        logical: code.us_logical_key(),
        modifiers: KeyModifiers {
            control,
            ..Default::default()
        },
        pressed: true,
        repeat: false,
        timestamp: Duration::ZERO,
    }
}

fn sample() -> Vec<Buffer> {
    vec![
        Buffer {
            id: 71,
            name: "01.md".into(),
            text: "第一章\n等船的人".into(),
            dirty: false,
        },
        Buffer {
            id: 92,
            name: "02.md".into(),
            text: "第二章\n🌧️ 来信\n\n这里还没保存过".into(),
            dirty: true,
        },
    ]
}

#[test]
fn files_rank_relative_paths_and_skip_ignored_output() {
    let dir = tempfile::tempdir_in(crate::source::scratch().unwrap()).unwrap();
    let d = dir.path();
    for sub in ["target", "src", "lib", "node_modules", ".git"] {
        fs::create_dir(d.join(sub)).unwrap();
        fs::write(d.join(sub).join("lib.rs"), "").unwrap()
    }
    fs::write(d.join(".gitignore"), "*.bak\nlib/\n").unwrap();
    fs::write(d.join("old.bak"), "").unwrap();
    fs::write(d.join("newlib.rs"), "").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.join("src/lib.rs"), d.join("link.rs")).unwrap();
    let mut search = Search::new(Index::new(Kind::Files, d.into(), vec![]), None);
    let all = search.request("").unwrap();
    assert_eq!(all.hits.len(), 2);
    assert_eq!(
        search.request("lib.rs").unwrap().hits[0].choice,
        Choice::File(d.join("src/lib.rs"))
    );
    let hit = search.request("slrs").unwrap().hits.pop().unwrap();
    assert_eq!(hit.detail, "src");
    assert_eq!(hit.title, "lib.rs");
}

#[test]
fn grep_is_buffer_only_and_keeps_unicode_columns() {
    let mut search = Search::new(Index::new(Kind::Grep, PathBuf::new(), sample()), None);
    assert!(search.request("").unwrap().hits.is_empty());
    let hit = search.request("来信").unwrap().hits.pop().unwrap();
    assert_eq!(
        hit.choice,
        Choice::Position {
            id: 92,
            line: 2,
            column: 4
        }
    );
    assert!(hit.dirty);
    let hits = search.request("章").unwrap().hits;
    assert_eq!(hits.len(), 2);
    assert_eq!(
        hits[0].choice,
        Choice::Position {
            id: 71,
            line: 1,
            column: 3
        }
    );
}

#[test]
fn native_commit_updates_filter_then_accepts_a_dirty_buffer() {
    let mut finder = Finder::new(
        Kind::Grep,
        PathBuf::new(),
        sample(),
        None,
        SIZE,
        Palette::new(false),
    )
    .unwrap();
    let mut commands = Vec::new();
    finder.flush(&mut commands, SIZE).unwrap();
    let input = commands
        .into_iter()
        .find_map(|c| {
            if let PlatformCommand::TextInput(Some(s)) = c {
                Some(s)
            } else {
                None
            }
        })
        .unwrap();
    let commit = Event::TextInput(TextInputEvent {
        session: input.session,
        revision: input.revision,
        sequence: input.acknowledged + 1,
        timestamp: Duration::ZERO,
        edit: TextInputEdit::Commit {
            range: 0..0,
            text: "保存".into(),
            kind: TextCommitKind::Composition,
        },
    });
    finder.event(&commit, SIZE).unwrap();
    assert_eq!(finder.query(), "保存");
    finder.paint(SIZE, 1.).unwrap();
    assert_eq!(
        finder.event(&key(Key::Enter, false), SIZE).unwrap(),
        Some(Choice::Position {
            id: 92,
            line: 4,
            column: 5
        })
    );
}

#[test]
fn buffer_chooser_supports_keyboard_and_cancel() {
    let mut finder = Finder::new(
        Kind::Buffers,
        PathBuf::new(),
        sample(),
        None,
        SIZE,
        Palette::new(true),
    )
    .unwrap();
    for (code, index) in [
        (Key::KeyN, 1),
        (Key::KeyK, 0),
        (Key::KeyJ, 1),
        (Key::KeyP, 0),
        (Key::ArrowDown, 1),
    ] {
        assert!(finder.event(&key(code, true), SIZE).unwrap().is_none());
        assert_eq!(finder.selected, index);
    }
    finder.paint(Size::new(385., 360.), 2.).unwrap();
    assert_eq!(
        finder.event(&key(Key::Enter, false), SIZE).unwrap(),
        Some(Choice::Position {
            id: 92,
            line: 1,
            column: 1
        })
    );
    assert_eq!(
        finder.event(&key(Key::Escape, false), SIZE).unwrap(),
        Some(Choice::Cancel)
    );
}

#[test]
fn hidden_scan_respects_gitignore_and_nested_paths() {
    let dir = tempfile::tempdir_in(crate::source::scratch().unwrap()).unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/.misc")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    for path in [
        "src/.misc/plan.md",
        "src/plan.md",
        ".env",
        ".git/config",
        "src/.misc/secret",
    ] {
        fs::write(root.join(path), "").unwrap();
    }
    fs::write(root.join(".gitignore"), "secret\n").unwrap();
    let mut search = Search::new(Index::new(Kind::Files, root.into(), vec![]), None);
    assert_eq!(search.request("plan").unwrap().hits.len(), 1);
    assert_eq!(
        search.request("./src/plan.md").unwrap().hits[0].choice,
        Choice::File(root.join("src/plan.md"))
    );
    assert_eq!(
        search.request("src/.misc/pla").unwrap().hits[0].choice,
        Choice::File(root.join("src/.misc/plan.md"))
    );
    assert_eq!(search.request(".env").unwrap().hits.len(), 1);
    assert!(search.request(".git/config").unwrap().hits.is_empty());
    assert!(search.request("src/.misc/secret").unwrap().hits.is_empty());
    assert_eq!(search.request("plan").unwrap().hits.len(), 1);
}

#[test]
fn worker_drops_stale_queries_and_accepts_pending_navigation() {
    use oxiview::desktop::WindowWake;
    use std::sync::mpsc;
    struct Wake(mpsc::Sender<()>);
    impl WindowWake for Wake {
        fn wake(&self) -> std::result::Result<(), oxiview::desktop::Error> {
            let _ = self.0.send(());
            Ok(())
        }
    }
    let (tx, rx) = mpsc::channel();
    let waker = WindowWaker::new(Arc::new(Wake(tx)));
    let mut f = Finder::new(
        Kind::Grep,
        PathBuf::new(),
        sample(),
        Some(waker),
        SIZE,
        Palette::new(false),
    )
    .unwrap();
    f.field.set_query("来信").unwrap();
    f.update();
    f.field.set_query("章").unwrap();
    f.update();
    f.select(1, 8);
    assert!(f.accept().is_none());
    loop {
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        if let Some(choice) = f.event(&Event::Wake, SIZE).unwrap() {
            assert_eq!(
                choice,
                Choice::Position {
                    id: 92,
                    line: 1,
                    column: 3
                }
            );
            break;
        }
    }
}
