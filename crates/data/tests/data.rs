use peeknib_data::{Dataset, Format, open};
use rusqlite::Connection;
use std::io::{BufWriter, Write};
use tempfile::NamedTempFile;

fn scratch() -> std::path::PathBuf {
    let path = std::env::home_dir()
        .unwrap()
        .join(".tmp")
        .join(format!("peeknib-{}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn file(bytes: impl AsRef<[u8]>) -> NamedTempFile {
    let mut source = NamedTempFile::new_in(scratch()).unwrap();
    source.write_all(bytes.as_ref()).unwrap();
    source
}

#[test]
fn quoted_csv_with_crlf_ragged_width_and_no_final_newline() {
    let source =
        file("\u{feff}id,name\r\n1,\"a, b\"\r\n2,\"say \"\"hi\"\"\n你好\"\r\n3\r\n4,x,extra");
    let mut data = open(source.path(), Format::Csv).unwrap();
    assert_eq!(data.headers(), ["id", "name", "Column 3"]);
    assert_eq!(data.len(), 4);
    assert_eq!(data.rows(1, 1).unwrap()[0], ["2", "say \"hi\"\n你好"]);
    assert_eq!(data.rows(0, 1).unwrap()[0], ["1", "a, b"]);
    assert_eq!(data.rows(3, 9).unwrap()[0], ["4", "x", "extra"]);
    data.filter("你好").unwrap();
    assert_eq!(data.len(), 1);
    assert_eq!(data.rows(0, 1).unwrap()[0][0], "2");
    data.filter("").unwrap();
    assert_eq!(data.len(), 4);
}

#[test]
fn tsv_uses_literal_filters_and_can_be_empty() {
    let source = file("x\ty\n1\tAlpha%\n2\tAlpha");
    let mut data = open(source.path(), Format::Tsv).unwrap();
    data.filter("a%").unwrap();
    assert_eq!(data.rows(0, 1).unwrap()[0], ["1", "Alpha%"]);
    data.filter("nothing").unwrap();
    assert!(data.is_empty());
    assert!(data.rows(usize::MAX, usize::MAX).unwrap().is_empty());
    assert!(data.select(0).is_err());
    let empty = file("");
    assert!(open(empty.path(), Format::Tsv).unwrap().is_empty());
}

#[test]
fn lines_have_no_header_and_keep_empty_records_and_lossy_utf8() {
    let source = file(b"first\r\n\n\xfflast");
    let mut data = open(source.path(), Format::Lines).unwrap();
    assert!(data.headers().is_empty());
    assert_eq!(data.len(), 3);
    assert_eq!(data.rows(0, 10).unwrap(), [["first"], [""], ["�last"]]);
    assert!(data.rows(3, 2).unwrap().is_empty());
}

#[test]
fn sparse_search_can_jump_across_huge_records() {
    let source = file(format!(
        "needle 1\n{}\nneedle 2\n",
        "x".repeat(3 * 1024 * 1024)
    ));
    let mut data = open(source.path(), Format::Lines).unwrap();
    assert!(data.rows(1, 2).unwrap()[0][0].ends_with('…'));
    data.filter("NEEDLE").unwrap();
    assert_eq!(data.rows(0, 2).unwrap(), [["needle 1"], ["needle 2"]]);
    assert_eq!(data.rows(1, 1).unwrap(), [["needle 2"]]);
    data.filter("").unwrap();
    assert_eq!(data.len(), 3);
}

#[test]
fn reject_oversize_csv_before_allocating_unbounded_buffers() {
    let wide = file(",".repeat(1024));
    assert!(open(wide.path(), Format::Csv).is_err());
    let long = file("x".repeat(2 * 1024 * 1024));
    assert!(open(long.path(), Format::Csv).is_err());
}

#[test]
fn sqlite_handles_quoted_identifiers_blob_and_without_rowid_tables() {
    let path = file("");
    {
        let db = Connection::open(path.path()).unwrap();
        db.execute_batch(
            r#"
        CREATE TABLE "a""b"("x""y", quantity, data);
        INSERT INTO "a""b" VALUES ('X%Y', 1.25, x'1234'), ('xyz', 2, NULL);
        CREATE TABLE other(id INTEGER PRIMARY KEY) WITHOUT ROWID;
        INSERT INTO other VALUES (7);
        CREATE VIEW not_a_table AS SELECT * FROM other;
        "#,
        )
        .unwrap();
    }
    let original = std::fs::read(path.path()).unwrap();
    let mut data = open(path.path(), Format::Sqlite).unwrap();
    assert_eq!(data.tables(), ["a\"b", "other"]);
    assert_eq!(data.headers(), ["x\"y", "quantity", "data"]);
    assert_eq!(data.rows(1, 7).unwrap()[0], ["xyz", "2", "NULL"]);
    data.filter("x%").unwrap();
    assert_eq!(data.rows(0, 1).unwrap()[0], ["X%Y", "1.25", "[BLOB · 2 B]"]);
    data.filter("' OR 1=1 --").unwrap();
    assert!(data.is_empty());
    data.filter("").unwrap();
    assert_eq!(data.len(), 2);
    assert!(data.select(999).is_err());
    assert_eq!(data.len(), 2);
    data.filter("none").unwrap();
    data.select(1).unwrap();
    assert_eq!(data.rows(0, 2).unwrap()[0], ["7"]);
    drop(data);
    assert_eq!(original, std::fs::read(path.path()).unwrap());
}

#[test]
fn missing_sqlite_is_not_created_and_empty_has_no_tables() {
    let dir = tempfile::tempdir_in(scratch()).unwrap();
    let missing = dir.path().join("missing.db");
    assert!(open(&missing, Format::Sqlite).is_err());
    assert!(!missing.exists());
    let path = file("");
    assert!(
        open(path.path(), Format::Sqlite)
            .unwrap()
            .tables()
            .is_empty()
    );
}

#[test]
fn random_windows_cross_index_and_io_boundaries() {
    fn assert_send<T: Send>() {}
    assert_send::<Dataset>();
    let mut source = file("");
    {
        let mut writer = BufWriter::new(source.as_file_mut());
        writeln!(writer, "id,kind").unwrap();
        for i in 0..25_000 {
            writeln!(writer, "{i},{}", if i % 11 == 0 { "keep" } else { "skip" }).unwrap();
        }
    }
    let mut data = open(source.path(), Format::Csv).unwrap();
    for start in [24992, 127, 256, 8191, 0] {
        let rows = data.rows(start, 8).unwrap();
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row[0], (start + i).to_string());
        }
    }
    data.filter("KEEP").unwrap();
    let rows = data.rows(127, 260).unwrap();
    assert_eq!(rows.len(), 260);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row[0], ((127 + i) * 11).to_string());
    }
}

#[test]
fn million_row_csv_can_seek_from_the_end_back_to_the_beginning() {
    let mut source = file("id,name\n");
    let chunk: String = (0..1000).map(|i| format!("{i},test\n")).collect();
    for _ in 0..1000 {
        source.write_all(chunk.as_bytes()).unwrap();
    }
    let mut data = open(source.path(), Format::Csv).unwrap();
    assert_eq!(data.len(), 1_000_000);
    assert_eq!(data.rows(999_999, 10).unwrap(), [["999", "test"]]);
    assert_eq!(
        data.rows(500_998, 3).unwrap(),
        [["998", "test"], ["999", "test"], ["0", "test"]]
    );
    assert_eq!(data.rows(0, 1).unwrap(), [["0", "test"]]);
}

#[test]
fn filter_finds_a_match_split_across_chunks_of_one_long_line() {
    let source = file(format!("{}中文Test\nnext line", "x".repeat(16 * 1024 + 2)));
    let mut data = open(source.path(), Format::Lines).unwrap();
    data.filter("中文test").unwrap();
    assert_eq!(data.len(), 1);
    assert!(data.rows(0, 1).unwrap()[0][0].ends_with("中文Test"));
}

#[test]
fn sqlite_cached_windows_move_both_ways_and_reset_on_filter() {
    let path = file("");
    let db = Connection::open(path.path()).unwrap();
    db.execute_batch(
        "CREATE TABLE events(id INTEGER PRIMARY KEY, tag TEXT);
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<1000)
         INSERT INTO events SELECT n, CASE n%2 WHEN 1 THEN 'odd' ELSE 'even' END FROM ids;",
    )
    .unwrap();
    drop(db);
    let mut data = open(path.path(), Format::Sqlite).unwrap();
    for start in [100, 101, 400, 399, 999, 0] {
        let rows = data.rows(start, 32).unwrap();
        assert_eq!(rows[0][0], (start + 1).to_string());
        assert_eq!(rows.len(), 32.min(1000 - start));
    }
    data.filter("even").unwrap();
    assert_eq!(data.rows(0, 1).unwrap()[0], ["2", "even"]);
    assert_eq!(data.rows(499, 9).unwrap()[0], ["1000", "even"]);
}
