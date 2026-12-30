use crate::{CELL_BYTES, Format, LINE_BYTES, MAX_COLUMNS, excerpt};
use csv_core::{ReadRecordResult, ReaderBuilder};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

// A million ordinary rows require about 122 KiB of seek points. Extra points
// after big gaps keep scrolling through sparse search results inexpensive.
const STEP: usize = 128;
const BYTE_STEP: u64 = 256 * 1024;
const RECORD_LIMIT: usize = 1024 * 1024;

#[derive(Default)]
struct Index {
    len: usize,
    points: Vec<(usize, u64)>,
    query: String,
}

impl Index {
    fn scan(stream: &mut Stream, query: String) -> io::Result<Self> {
        let mut index = Self {
            query,
            ..Self::default()
        };
        while stream.offset < stream.size {
            let start = stream.offset;
            if !stream.next(false, &index.query)? {
                break;
            }
            if !stream.matches(&index.query) {
                continue;
            }
            if index
                .points
                .last()
                .is_none_or(|&(row, offset)| index.len - row >= STEP || start - offset >= BYTE_STEP)
            {
                if index.points.len() == 4 * 1024 * 1024 {
                    return Err(io::Error::other("File exceeds the 64 MiB seek index limit"));
                }
                index.points.push((index.len, start));
            }
            index.len += 1;
        }
        Ok(index)
    }
}

pub(super) struct IndexedFile {
    stream: Stream,
    pub headers: Vec<String>,
    data_start: u64,
    all: Index,
    filtered: Option<Index>,
}

impl IndexedFile {
    pub fn open(path: &Path, format: Format) -> io::Result<Self> {
        let mut stream = Stream::new(File::open(path)?, format)?;
        let mut headers = Vec::new();
        if format != Format::Lines && stream.next(true, "")? {
            headers = stream.display();
        }
        let data_start = stream.offset;
        let all = Index::scan(&mut stream, String::new())?;
        while headers.len() < stream.width {
            headers.push(format!("Column {}", headers.len() + 1));
        }
        Ok(Self {
            stream,
            headers,
            data_start,
            all,
            filtered: None,
        })
    }

    pub fn len(&self) -> usize {
        self.filtered.as_ref().unwrap_or(&self.all).len
    }

    pub fn filter(&mut self, query: &str) -> io::Result<()> {
        self.filtered = if query.is_empty() {
            None
        } else {
            self.stream.seek(self.data_start)?;
            Some(Index::scan(&mut self.stream, query.to_ascii_lowercase())?)
        };
        Ok(())
    }

    pub fn rows(&mut self, start: usize, count: usize) -> io::Result<Vec<Vec<String>>> {
        let index = self.filtered.as_ref().unwrap_or(&self.all);
        let mut next = index.points.partition_point(|&(row, _)| row <= start);
        let (mut row, offset) = index.points[next - 1];
        self.stream.seek(offset)?;
        let mut result = Vec::with_capacity(count);
        while result.len() < count {
            if let Some(&(target, offset)) = index.points.get(next)
                && target == row
            {
                if self.stream.offset != offset {
                    self.stream.seek(offset)?;
                }
                next += 1;
            }
            if !self.stream.next(row >= start, &index.query)? {
                break;
            }
            if self.stream.matches(&index.query) {
                if row >= start {
                    result.push(self.stream.display());
                }
                row += 1;
            }
        }
        Ok(result)
    }
}

struct Stream {
    input: BufReader<File>,
    offset: u64,
    size: u64,
    csv: Option<Box<csv_core::Reader>>,
    bytes: Vec<u8>,
    ends: Box<[usize; MAX_COLUMNS + 1]>,
    count: usize,
    width: usize,
}

impl Stream {
    fn new(input: File, format: Format) -> io::Result<Self> {
        let size = input.metadata()?.len();
        let csv = match format {
            Format::Csv => Some(Box::new(ReaderBuilder::new().build())),
            Format::Tsv => Some(Box::new(ReaderBuilder::new().delimiter(b'\t').build())),
            _ => None,
        };
        Ok(Self {
            input: BufReader::with_capacity(128 * 1024, input),
            offset: 0,
            size,
            bytes: if csv.is_some() {
                vec![0; RECORD_LIMIT]
            } else {
                Vec::new()
            },
            ends: Box::new([0; MAX_COLUMNS + 1]),
            count: 0,
            csv,
            width: 0,
        })
    }

    fn seek(&mut self, at: u64) -> io::Result<()> {
        self.input.seek(SeekFrom::Start(at))?;
        self.offset = at;
        if let Some(reader) = &mut self.csv {
            reader.reset();
        }
        Ok(())
    }

    fn next(&mut self, need_text: bool, query: &str) -> io::Result<bool> {
        if self.offset >= self.size {
            return Ok(false);
        }
        let Some(reader) = &mut self.csv else {
            return self.line(need_text, query);
        };
        // Decode into reusable, fixed-size storage. The parser handles quoted
        // delimiters, embedded newlines, escaped quotes, CRLF and UTF-8 BOM.
        let mut bytes = 0;
        let mut fields = 0;
        loop {
            let block = self.input.fill_buf()?;
            let n = block.len().min((self.size - self.offset) as usize);
            let (status, consumed, written, found) = reader.read_record(
                &block[..n],
                &mut self.bytes[bytes..],
                &mut self.ends[fields..],
            );
            self.input.consume(consumed);
            self.offset += consumed as u64;
            bytes += written;
            fields += found;
            match status {
                ReadRecordResult::InputEmpty => continue,
                ReadRecordResult::End => return Ok(false),
                ReadRecordResult::OutputFull => {
                    return Err(io::Error::other("Delimited record exceeds 1 MiB"));
                }
                ReadRecordResult::Record if fields <= MAX_COLUMNS => {
                    self.count = fields;
                    self.width = self.width.max(fields);
                    return Ok(true);
                }
                ReadRecordResult::Record | ReadRecordResult::OutputEndsFull => {
                    return Err(io::Error::other("Delimited file exceeds 256 columns"));
                }
            }
        }
    }

    fn line(&mut self, need_text: bool, query: &str) -> io::Result<bool> {
        let mut input = self.input.by_ref().take(self.size - self.offset);
        if !need_text && query.is_empty() {
            let count = input.skip_until(b'\n')?;
            self.offset += count as u64;
            return Ok(count > 0);
        }
        self.bytes.clear();
        loop {
            let count = input
                .by_ref()
                .take(LINE_BYTES as u64 + 4)
                .read_until(b'\n', &mut self.bytes)?;
            self.offset += count as u64;
            if self.bytes.last() == Some(&b'\n') {
                self.bytes.pop();
                if self.bytes.last() == Some(&b'\r') {
                    self.bytes.pop();
                }
                break;
            }
            if self.offset >= self.size || count == 0 {
                if self.bytes.is_empty() {
                    return Ok(false);
                }
                break;
            }
            if query.is_empty() || contains(&self.bytes, query) {
                self.offset += input.skip_until(b'\n')? as u64;
                break;
            }
            // A match in a long log line can straddle two chunks. Keep only
            // the overlap required for this query instead of buffering the line.
            let overlap = query.len() - 1;
            let at = self.bytes.len().saturating_sub(overlap);
            self.bytes.copy_within(at.., 0);
            self.bytes.truncate(overlap);
        }
        self.count = 1;
        self.ends[0] = self.bytes.len();
        Ok(true)
    }

    fn fields(&self) -> impl Iterator<Item = &[u8]> {
        let mut start = 0;
        self.ends[..self.count].iter().map(move |&end| {
            let field = &self.bytes[start..end];
            start = end;
            field
        })
    }

    fn matches(&self, query: &str) -> bool {
        query.is_empty() || self.fields().any(|field| contains(field, query))
    }

    fn display(&self) -> Vec<String> {
        let limit = if self.csv.is_some() {
            CELL_BYTES
        } else {
            LINE_BYTES
        };
        self.fields().map(|field| excerpt(field, limit)).collect()
    }
}

fn contains(field: &[u8], query: &str) -> bool {
    String::from_utf8_lossy(field)
        .to_ascii_lowercase()
        .contains(query)
}
