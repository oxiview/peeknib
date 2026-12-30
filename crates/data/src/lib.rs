//! File-backed rows for the PeekNib viewport. Only a requested page is decoded.
#![forbid(unsafe_code)]

mod flat;
mod sqlite;

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Tsv,
    Sqlite,
    Lines,
}

const MAX_COLUMNS: usize = 256;
const CELL_BYTES: usize = 1024;
const LINE_BYTES: usize = 16 * 1024;

pub struct Dataset(Source);

enum Source {
    File(flat::IndexedFile),
    Database(sqlite::Database),
}

/// Index a regular file, or open an existing SQLite database in read-only mode.
/// Delimited files use the first logical record as the header.
pub fn open(path: &Path, format: Format) -> Result<Dataset, String> {
    if !path.metadata().map_err(message)?.is_file() {
        return Err("Only regular files can be indexed".into());
    }
    let source = match format {
        Format::Sqlite => Source::Database(sqlite::Database::open(path).map_err(message)?),
        Format::Csv | Format::Tsv | Format::Lines => {
            Source::File(flat::IndexedFile::open(path, format).map_err(message)?)
        }
    };
    Ok(Dataset(source))
}

impl Dataset {
    pub fn len(&self) -> usize {
        match &self.0 {
            Source::File(file) => file.len(),
            Source::Database(db) => db.len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn headers(&self) -> &[String] {
        match &self.0 {
            Source::File(file) => &file.headers,
            Source::Database(db) => &db.headers,
        }
    }

    pub fn tables(&self) -> &[String] {
        match &self.0 {
            Source::File(_) => &[],
            Source::Database(db) => &db.tables,
        }
    }

    pub fn select(&mut self, index: usize) -> Result<(), String> {
        match &mut self.0 {
            Source::File(_) => Err("Table selection requires a database".into()),
            Source::Database(db) => db.select(index).map_err(message),
        }
    }

    /// Return a zero-based window. Large requests are capped to a viewport-sized
    /// batch, so even very wide tables cannot allocate the entire file.
    pub fn rows(&mut self, start: usize, count: usize) -> Result<Vec<Vec<String>>, String> {
        let count = count
            .min(self.len().saturating_sub(start))
            .min(512)
            .min(32_768 / self.headers().len().max(1));
        if count == 0 {
            return Ok(Vec::new());
        }
        match &mut self.0 {
            Source::File(file) => file.rows(start, count).map_err(message),
            Source::Database(db) => db.rows(start, count).map_err(message),
        }
    }

    /// Literal substring match, insensitive to ASCII case. An empty string
    /// restores all rows. This can require a full scan; run off the UI thread.
    pub fn filter(&mut self, query: &str) -> Result<(), String> {
        if query.len() > LINE_BYTES {
            return Err("Filter text exceeds 16 KiB".into());
        }
        match &mut self.0 {
            Source::File(file) => file.filter(query).map_err(message),
            Source::Database(db) => db.filter(query).map_err(message),
        }
    }
}

fn message(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn excerpt(bytes: &[u8], limit: usize) -> String {
    if bytes.len() <= limit {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let prefix = match std::str::from_utf8(&bytes[..limit]) {
        Err(err) if err.error_len().is_none() => &bytes[..err.valid_up_to()],
        _ => &bytes[..limit],
    };
    format!("{}…", String::from_utf8_lossy(prefix))
}
