use crate::{CELL_BYTES, MAX_COLUMNS, excerpt};
use rusqlite::{Connection, Error, OpenFlags, Result, limits::Limit, params, types::ValueRef};
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) struct Database {
    connection: Connection,
    pub tables: Vec<String>,
    pub headers: Vec<String>,
    pub len: usize,
    from: String,
    condition: String,
    query: String,
    page: Page,
}

#[derive(Default)]
struct Page {
    start: usize,
    rows: Vec<Vec<String>>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        // No CREATE, WRITE or URI flags: even a path that starts with "file:"
        // cannot override the open mode or attach to another database.
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_millis(100))?;
        connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, 16 * 1024 * 1024)?;
        connection.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 1024 * 1024)?;
        connection.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        connection.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
        deadline(&connection)?;
        // Avoid executing views and virtual tables from untrusted files.
        let tables = connection
            .prepare(
                "SELECT name FROM pragma_table_list
                 WHERE schema='main' AND type='table' AND name NOT GLOB 'sqlite_*'
                 ORDER BY name COLLATE NOCASE LIMIT 4096",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>>>()?;
        let mut db = Self {
            connection,
            tables,
            headers: Vec::new(),
            len: 0,
            from: String::new(),
            condition: String::new(),
            query: String::new(),
            page: Page::default(),
        };
        if !db.tables.is_empty() {
            db.select(0)?;
        }
        Ok(db)
    }

    pub fn select(&mut self, index: usize) -> Result<()> {
        let table = self.tables.get(index).ok_or(Error::QueryReturnedNoRows)?;
        deadline(&self.connection)?;
        let headers = self
            .connection
            .prepare(
                "SELECT name FROM pragma_table_xinfo(?1, 'main') WHERE hidden != 1 ORDER BY cid",
            )?
            .query_map([table], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>>>()?;
        if headers.len() > MAX_COLUMNS {
            return Err(Error::InvalidColumnIndex(MAX_COLUMNS));
        }
        let from = format!("FROM main.{}", identifier(table));
        let len = self
            .connection
            .query_row(&format!("SELECT count(*) {from}"), [], |row| row.get(0))?;
        self.len = len;
        self.from = from;
        self.headers = headers;
        self.condition.clear();
        self.query.clear();
        self.page = Page::default();
        Ok(())
    }

    pub fn filter(&mut self, query: &str) -> Result<()> {
        if self.tables.is_empty() || self.query == query {
            return Ok(());
        }
        deadline(&self.connection)?;
        let mut condition = String::new();
        if !query.is_empty() {
            // Identifier quoting is independent of binding the user's search
            // term. instr treats %, _ and backslashes as ordinary characters.
            let columns = self
                .headers
                .iter()
                .map(|column| {
                    format!(
                        "instr(lower(CAST({} AS TEXT)), lower(?1))",
                        identifier(column)
                    )
                })
                .collect::<Vec<_>>();
            condition = format!("WHERE {}", columns.join(" OR "));
        }
        let sql = format!("SELECT count(*) {} {condition}", self.from);
        let args = rusqlite::params_from_iter((!query.is_empty()).then_some(query));
        self.len = self.connection.query_row(&sql, args, |row| row.get(0))?;
        self.query = query.to_owned();
        self.condition = condition;
        self.page = Page::default();
        Ok(())
    }

    pub fn rows(&mut self, start: usize, count: usize) -> Result<Vec<Vec<String>>> {
        // A filtered OFFSET can skip many rows. Keep a bounded overlap around
        // the viewport so a one-line scroll does not repeat a table scan.
        let capacity = (16_384 / self.headers.len().max(1)).min(192);
        if count > capacity {
            return self.fetch(start, count);
        }
        if start < self.page.start || start + count > self.page.start + self.page.rows.len() {
            let first = start.saturating_sub((capacity - count) / 2);
            self.page = Page {
                start: first,
                rows: self.fetch(first, capacity)?,
            };
        }
        let offset = (start - self.page.start).min(self.page.rows.len());
        let end = (offset + count).min(self.page.rows.len());
        Ok(self.page.rows[offset..end].to_vec())
    }

    fn fetch(&self, start: usize, count: usize) -> Result<Vec<Vec<String>>> {
        deadline(&self.connection)?;
        let sql = format!(
            "SELECT * {} {} LIMIT ?2 OFFSET ?3",
            self.from, self.condition
        );
        let mut statement = self.connection.prepare_cached(&sql)?;
        let mut rows = statement.query(params![self.query, count, start])?;
        let mut result = Vec::with_capacity(count);
        while let Some(row) = rows.next()? {
            let mut cells = Vec::with_capacity(self.headers.len());
            for column in 0..self.headers.len() {
                cells.push(match row.get_ref(column)? {
                    ValueRef::Null => "NULL".into(),
                    ValueRef::Integer(n) => n.to_string(),
                    ValueRef::Real(n) => n.to_string(),
                    ValueRef::Text(bytes) => excerpt(bytes, CELL_BYTES),
                    ValueRef::Blob(bytes) => format!("[BLOB · {} B]", bytes.len()),
                });
            }
            result.push(cells);
        }
        Ok(result)
    }
}

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn deadline(db: &Connection) -> Result<()> {
    let start = Instant::now();
    db.progress_handler(
        50_000,
        Some(move || start.elapsed() > Duration::from_secs(5)),
    )
}
