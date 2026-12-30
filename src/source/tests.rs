use super::*;
use oxiview::desktop::{Error, WindowWake};
use peeknib_format::Kind;

fn fixture() -> tempfile::TempDir {
    tempfile::tempdir_in(scratch().unwrap()).unwrap()
}

fn request(path: &Path) -> Request {
    Request {
        target: Target::file(path.to_owned()),
        ..Request::default()
    }
}

#[test]
fn file_keeps_utf8_split_across_probe_and_honors_override() {
    let dir = fixture();
    let path = dir.path().join("Chapter.MD");
    let text = format!("# Start\n{}雪\n", "a".repeat(8191 - "# Start\n".len()));
    fs::write(&path, &text).unwrap();

    let mut req = request(&path);
    let loaded = load(&req).unwrap();
    assert!(loaded.target.local());
    assert_eq!(loaded.target.name(), "Chapter.MD");
    let Body::Rich(doc, source, Format::Markdown) = loaded.body else {
        panic!("expected Markdown");
    };
    assert_eq!(source, text);
    assert_eq!(doc.rows[0].kind, Kind::Heading(1));
    assert!(doc.rows[1].text().ends_with('雪'));

    req.target.format = Some("txt".into());
    let Body::Rich(doc, _, Format::Text) = load(&req).unwrap().body else {
        panic!("expected text override");
    };
    assert_eq!(doc.rows[0].text(), "# Start");
}

#[test]
fn folder_scans_only_visible_chapters_and_opens_the_first() {
    let dir = fixture();
    let root = dir.path();
    let volume = root.join("01");
    fs::create_dir(&volume).unwrap();
    fs::create_dir(root.join(".drafts")).unwrap();
    for file in [".drafts/secret.md", ".hidden.txt", "notes.json"] {
        fs::write(root.join(file), "").unwrap();
    }
    assert!(load(&request(root)).is_err());
    let first = volume.join("01.md");
    let second = volume.join("02.txt");
    fs::write(&second, "Second").unwrap();
    fs::write(&first, "# First").unwrap();

    let loaded = load(&request(root)).unwrap();
    let project = loaded.target.project.as_ref().unwrap();
    assert_eq!(project.root, root);
    assert_eq!(loaded.target.path, first);
    assert_eq!(project.chapters, [first, second]);
    assert!(matches!(loaded.body, Body::Rich(_, _, Format::Markdown)));
}

#[test]
fn pipe_keeps_backing_file_until_preview_is_dropped() {
    let req = Request {
        target: Target::stdin(&b"diff --git a/x b/x\n@@ -1 +1 @@\n-red\n+blue\n"[..], None)
            .unwrap(),
        ..Request::default()
    };
    let path = req.target.path.clone();
    let loaded = load(&req).unwrap();
    drop(req);
    assert!(path.exists());
    assert!(!loaded.target.local());
    let Body::Rich(doc, _, Format::Diff) = &loaded.body else {
        panic!("expected piped diff");
    };
    assert_eq!(doc.rows[2].kind, Kind::Removed);
    assert_eq!(doc.rows[3].kind, Kind::Added);
    drop(loaded);
    assert!(!path.exists());
}

#[test]
fn detects_text_and_binary_signatures_without_extensions() {
    for (sample, expected) in [
        ("--- a.txt\n+++ b.txt\n", "diff"),
        ("@@ -1 +1 @@\n-a\n+b", "diff"),
        ("\u{feff}  {\"key\": true}", "json"),
        (r#"["[Markdown](link)"]"#, "json"),
        ("[ 1, 2, 3 ]", "json"),
        ("[1](path)", "md"),
        ("[Read me](doc.md)", "md"),
        ("### Section", "md"),
        ("- [x] task", "md"),
        ("\n# Heading", "md"),
        ("[INFO] done", "txt"),
        ("[ERROR] Failed to load", "txt"),
        ("[2026-02-12 00:07:15] done", "txt"),
        ("12345678WEBP", "txt"),
        ("RIFF1234WEBP", "webp"),
        ("<?xml version=\"1.0\"?><svg/>", "svg"),
        ("SQLite format 3\0", "sqlite"),
        ("%PDF-1.7", "pdf"),
    ] {
        assert_eq!(sniff(sample.as_bytes()), expected, "{sample}");
    }
    assert_eq!(sniff(b"\x89PNG\r\n\x1a\n"), "png");
    let dir = fixture();
    let path = dir.path().join("unknown");
    fs::write(&path, b"bad\0binary").unwrap();
    assert!(load(&request(&path)).is_err());
    fs::write(&path, "a".repeat(9000) + "\0binary").unwrap();
    assert!(load(&request(&path)).is_err());
}

#[test]
fn bounded_read_includes_the_probe_even_when_input_grows() {
    let mut bytes = b"png".to_vec();
    let mut input = &b"abcde..."[..];
    assert!(!finish_read(&mut input, &mut bytes, 3, 6).unwrap());
    assert_eq!(bytes, b"pngabcd");
    assert_eq!(input, b"e...");
    assert!(!finish_read(&mut input, &mut bytes, u64::MAX, 6).unwrap());
    assert_eq!(input, b"e...");
}

#[test]
fn sqlite_watch_tracks_wal_creation_changes_and_removal() {
    let dir = fixture();
    let path = dir.path().join("records.SQLite");
    let wal = dir.path().join("records.SQLite-wal");
    fs::write(&path, b"").unwrap();
    let watch = Watch::new((1, request(&path)));
    fs::write(&wal, b"first").unwrap();
    let created = watch.snapshot();
    assert!(watch.last != created);
    fs::write(&wal, b"another commit").unwrap();
    assert!(watch.snapshot() != created);
    fs::remove_file(wal).unwrap();
    assert!(watch.snapshot() == watch.last);
    let mut req = request(&path);
    req.target.format = Some("txt".into());
    assert!(Watch::new((2, req)).wal.is_none());
}

#[test]
fn pipe_format_override_loads_filtered_csv_as_a_grid() {
    let req = Request {
        target: Target::stdin(
            &b"id,title\n1,One\n2,\"Two, parts\"\n"[..],
            Some("csv".into()),
        )
        .unwrap(),
        filter: "TWO".into(),
        ..Request::default()
    };
    let Body::Grid(mut data) = load(&req).unwrap().body else {
        panic!("expected tabular data");
    };
    assert_eq!(data.headers(), ["id", "title"]);
    assert_eq!(data.len(), 1);
    assert_eq!(data.rows(0, 5).unwrap()[0], ["2", "Two, parts"]);
}

#[test]
fn large_sources_and_logs_switch_to_indexed_lines() {
    let dir = fixture();
    for (name, contents, expected) in [
        ("notes.log", "entry\n".into(), 1),
        ("long.rs", "a".repeat(65_537) + "\n", 1),
        ("book.md", "# Ch\n".repeat(50_001), 50_001),
        (
            "large.txt",
            format!("{}\n", "a".repeat(1024)).repeat(4096),
            4096,
        ),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, contents + "end").unwrap();
        let Body::Grid(mut data) = load(&request(&path)).unwrap().body else {
            panic!("expected indexed lines for {name}");
        };
        assert_eq!(data.len(), expected + 1);
        assert_eq!(data.rows(expected, 1).unwrap()[0], ["end"]);
    }
}

struct TestWake;
impl WindowWake for TestWake {
    fn wake(&self) -> Result<(), Error> {
        Ok(())
    }
}

#[test]
fn worker_reloads_the_active_chapter_after_atomic_replace() {
    let dir = fixture();
    let path = dir.path().join("01.md");
    fs::write(&path, "# Old").unwrap();
    let worker = Worker::new(WindowWaker::new(Arc::new(TestWake)), true);
    worker.send.send((7, request(dir.path()))).unwrap();
    let receive = || {
        let (id, loaded) = worker.results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(id, 7);
        let loaded = loaded.unwrap();
        assert_eq!(loaded.target.path, path);
        assert!(loaded.target.project.is_some());
        let Body::Rich(doc, _, Format::Markdown) = loaded.body else {
            panic!("expected chapter preview");
        };
        doc.rows[0].text()
    };
    assert_eq!(receive(), "Old");
    let replacement = dir.path().join(".save");
    fs::write(&replacement, "# New").unwrap();
    // On Unix the inode detects editor saves even when mtime and file length match.
    #[cfg(unix)]
    fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_modified(path.metadata().unwrap().modified().unwrap())
        .unwrap();
    fs::rename(replacement, &path).unwrap();
    assert_eq!(receive(), "New");
}
