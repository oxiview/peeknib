//! Load immutable preview snapshots. Expensive work happens on one background thread.
use oxiview::{PixelSize, RgbaImage, desktop::WindowWaker};
use peeknib_data::{Dataset, Format as Data};
use peeknib_format::{Document, Format};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, SystemTime},
};

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub path: PathBuf,
    pub format: Option<String>,
    pub pipe: Option<Arc<tempfile::TempPath>>,
    pub project: Option<Arc<Project>>,
}
#[derive(Debug)]
pub struct Project {
    pub root: PathBuf,
    pub chapters: Vec<PathBuf>,
}

impl Target {
    pub fn file(path: PathBuf) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }
    pub fn stdin(mut input: impl Read, format: Option<String>) -> io::Result<Self> {
        let mut file = tempfile::Builder::new()
            .prefix("peeknib-")
            .tempfile_in(scratch()?)?;
        io::copy(&mut input, &mut file)?;
        Ok(Self {
            path: file.path().to_owned(),
            pipe: Some(Arc::new(file.into_temp_path())),
            format,
            project: None,
        })
    }
    pub fn name(&self) -> String {
        if self.pipe.is_some() {
            "Standard input".into()
        } else if self.path.as_os_str().is_empty() {
            "PeekNib".into()
        } else {
            self.path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }
    }
    pub fn local(&self) -> bool {
        self.pipe.is_none() && !self.path.as_os_str().is_empty()
    }
}

pub fn scratch() -> io::Result<PathBuf> {
    let home = std::env::home_dir().ok_or_else(|| io::Error::other("No home directory"))?;
    let dir = home
        .join(".tmp")
        .join(format!("peeknib-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn scan(path: &Path, files: &mut Vec<PathBuf>, depth: u8) -> io::Result<()> {
    if depth > 8 {
        return Ok(());
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            scan(&entry.path(), files, depth + 1)?
        } else if kind.is_file()
            && matches!(
                ext(&entry.path()).as_str(),
                "md" | "txt" | "markdown" | "mdx"
            )
        {
            files.push(entry.path())
        }
        if files.len() > 10000 {
            return Err(io::Error::other("More than 10,000 chapters"));
        }
    }
    Ok(())
}
fn ext(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

pub struct Page {
    pub image: RgbaImage,
    pub size: (f32, f32),
    pub pages: usize,
    pub index: usize,
}
pub enum Body {
    Rich(Document, String, Format),
    Grid(Box<Dataset>),
    Image(Page),
}
pub struct Loaded {
    pub target: Target,
    pub label: String,
    pub body: Body,
}
#[derive(Clone, Default)]
pub struct Request {
    pub target: Target,
    pub filter: String,
    pub table: usize,
    pub page: usize,
    pub zoom: f32,
}
fn sniff(prefix: &[u8]) -> &'static str {
    if prefix.starts_with(b"SQLite format 3\0") {
        return "sqlite";
    }
    if prefix.starts_with(b"%PDF-") {
        return "pdf";
    }
    if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "png";
    }
    if prefix.starts_with(b"\xff\xd8\xff") {
        return "jpg";
    }
    if prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WEBP") {
        return "webp";
    }
    let text = String::from_utf8_lossy(prefix);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with("diff --git ")
        || text.starts_with("@@ -")
        || (text.starts_with("--- ") && text.contains("\n+++ "))
    {
        "diff"
    } else if text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg")) {
        "svg"
    } else if text.starts_with('{') || looks_like_array(text) {
        "json"
    } else if text.lines().any(|line| {
        let heading = line.trim_start_matches('#');
        ((1..=6).contains(&(line.len() - heading.len())) && heading.starts_with(' '))
            || line.starts_with("```")
            || line.starts_with("~~~")
            || line.starts_with("> ")
            || line.starts_with("- ")
            || line.starts_with("* ")
            || (line.trim_start_matches('!').starts_with('[') && line.contains("]("))
    }) {
        "md"
    } else {
        "txt"
    }
}

// A leading '[' is also common in logs and Markdown. Peek at the first token
// rather than treating arbitrary bracketed text as invalid JSON.
fn looks_like_array(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('[') else {
        return false;
    };
    let rest = rest.trim_start();
    if rest.starts_with(['"', '{', '[']) {
        return true;
    }
    let token = rest.split([',', ']']).next().unwrap_or(rest).trim();
    let plausible = matches!(token, "" | "true" | "false" | "null") || token.parse::<f64>().is_ok();
    plausible && !rest[token.len()..].trim_start().starts_with("](")
}

// Keep using the probed handle even if an editor replaces the file. A size
// hint alone cannot bound the read when another process appends concurrently.
fn finish_read(
    input: impl Read,
    bytes: &mut Vec<u8>,
    hint: u64,
    limit: usize,
) -> Result<bool, String> {
    if hint > limit as u64 || bytes.len() > limit {
        return Ok(false);
    }
    bytes
        .try_reserve_exact((hint as usize + 1).saturating_sub(bytes.len()))
        .map_err(|e| e.to_string())?;
    input
        .take((limit + 1 - bytes.len()) as u64)
        .read_to_end(bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes.len() <= limit)
}

pub fn load(req: &Request) -> Result<Loaded, String> {
    let mut target = req.target.clone();
    if target.path.is_dir() {
        let mut chapters = Vec::new();
        scan(&target.path, &mut chapters, 0).map_err(|e| e.to_string())?;
        chapters.sort();
        let root = target.path;
        target.path = chapters
            .first()
            .ok_or("No Markdown or text chapters in this folder")?
            .clone();
        target.project = Some(Arc::new(Project { root, chapters }));
    }
    let path = &target.path;
    let meta = fs::metadata(path).map_err(|e| format!("{} · {e}", path.display()))?;
    if !meta.is_file() {
        return Err("Expected a regular file or a manuscript folder".into());
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(8192)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let mut name = target
        .format
        .clone()
        .unwrap_or_else(|| ext(path))
        .to_ascii_lowercase();
    if name.is_empty() || target.pipe.is_some() && target.format.is_none() {
        name = sniff(&bytes).into()
    }
    let label = name.to_ascii_uppercase();
    let grid = |format: Data| -> Result<Body, String> {
        let mut data = peeknib_data::open(path, format)?;
        if req.table != 0 {
            data.select(req.table)?
        }
        if !req.filter.is_empty() {
            data.filter(&req.filter)?
        }
        Ok(Body::Grid(Box::new(data)))
    };
    let body = match name.as_str() {
        "csv" => grid(Data::Csv)?,
        "tsv" => grid(Data::Tsv)?,
        "db" | "sqlite" | "sqlite3" => grid(Data::Sqlite)?,
        "pdf" | "png" | "jpeg" | "jpg" | "webp" | "svg" => {
            let mib = if name == "svg" { 16 } else { 128 };
            if !finish_read(file, &mut bytes, meta.len(), mib << 20)? {
                return Err(format!("Media exceeds {mib} MiB"));
            }
            let media = peeknib_media::from_bytes(&bytes, &name)?;
            drop(bytes);
            let pages = media.pages();
            let index = req.page.min(pages.saturating_sub(1));
            let size = media.size(index);
            let scale =
                (2000.0 * req.zoom.max(1.) / size.0.max(size.1)).min(3800.0 / size.0.max(size.1));
            let scale = if matches!(name.as_str(), "pdf" | "svg") {
                scale
            } else {
                scale.min(1.)
            };
            let raster = media.render(index, scale)?;
            let image = RgbaImage::new(
                PixelSize {
                    width: raster.width,
                    height: raster.height,
                },
                raster.rgba,
            )
            .map_err(|e| e.to_string())?;
            Body::Image(Page {
                image,
                size,
                pages,
                index,
            })
        }
        _ => {
            if bytes.contains(&0) {
                return Err("Unsupported binary file".into());
            }
            if name == "log" || !finish_read(file, &mut bytes, meta.len(), 4 << 20)? {
                grid(Data::Lines)?
            } else {
                if bytes.get(8192..).is_some_and(|rest| rest.contains(&0)) {
                    return Err("Unsupported binary file".into());
                }
                let text = String::from_utf8(bytes).map_err(|_| "Expected UTF-8 text")?;
                if text
                    .lines()
                    .enumerate()
                    .any(|(index, line)| index >= 50_000 || line.len() > 65_536)
                {
                    grid(Data::Lines)?
                } else {
                    let format = match name.as_str() {
                        "md" | "markdown" | "mdx" => Format::Markdown,
                        "json" => Format::Json,
                        "yml" | "yaml" => Format::Yaml,
                        "toml" => Format::Toml,
                        "diff" | "patch" => Format::Diff,
                        "rs" | "js" | "jsx" | "ts" | "tsx" | "py" | "go" | "rb" | "c" | "cpp"
                        | "h" | "hpp" | "swift" | "java" | "sh" | "css" | "html" | "sql"
                        | "code" | "kt" | "lua" | "cs" | "php" | "zig" | "zsh" | "bash" => {
                            Format::Code
                        }
                        _ => Format::Text,
                    };
                    Body::Rich(peeknib_format::parse(format, &text, &name), text, format)
                }
            }
        }
    };
    Ok(Loaded {
        target,
        label,
        body,
    })
}

#[derive(PartialEq)]
struct Stamp(Option<SystemTime>, u64, u64);
fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let id = 0;
    Some(Stamp(meta.modified().ok(), meta.len(), id))
}

type Job = (u64, Request);
type Snapshot = (Option<Stamp>, Option<Stamp>);

struct Watch {
    job: Job,
    wal: Option<PathBuf>,
    last: Snapshot,
}

impl Watch {
    fn new(job: Job) -> Self {
        let target = &job.1.target;
        let format = target.format.clone().unwrap_or_else(|| ext(&target.path));
        // SQLite can commit entirely to the write-ahead log without changing
        // the main file. Probe extensionless targets too until sniffed.
        let wal = matches!(
            format.to_ascii_lowercase().as_str(),
            "" | "db" | "sqlite" | "sqlite3"
        )
        .then(|| {
            let mut path = target.path.as_os_str().to_owned();
            path.push("-wal");
            PathBuf::from(path)
        });
        let last = (stamp(&target.path), wal.as_deref().and_then(stamp));
        Self { job, wal, last }
    }

    fn snapshot(&self) -> Snapshot {
        (
            stamp(&self.job.1.target.path),
            self.wal.as_deref().and_then(stamp),
        )
    }

    fn wait(&self, rx: &mpsc::Receiver<Job>) -> Option<Job> {
        use mpsc::RecvTimeoutError::{Disconnected, Timeout};
        loop {
            match rx.recv_timeout(Duration::from_millis(220)) {
                Ok(job) => return Some(job),
                Err(Disconnected) => return None,
                Err(Timeout) => {}
            }
            let now = self.snapshot();
            if now == self.last {
                continue;
            }
            // New user input supersedes the pending reload during debounce.
            match rx.recv_timeout(Duration::from_millis(70)) {
                Ok(job) => return Some(job),
                Err(Disconnected) => return None,
                Err(Timeout) if self.snapshot() == now => return Some(self.job.clone()),
                Err(Timeout) => {}
            }
        }
    }
}

pub struct Worker {
    pub send: mpsc::Sender<(u64, Request)>,
    pub results: mpsc::Receiver<(u64, Result<Loaded, String>)>,
}
impl Worker {
    pub fn new(waker: WindowWaker, watch: bool) -> Self {
        let (send, rx) = mpsc::channel::<(u64, Request)>();
        // A single undelivered raster may already occupy tens of MiB.
        let (tx, results) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut current: Option<Watch> = None;
            loop {
                let job = match &current {
                    Some(watch) => watch.wait(&rx),
                    None => rx.recv().ok(),
                };
                let Some(job) = job else { break };
                let (id, req) = rx.try_iter().last().unwrap_or(job);
                current = (watch && req.target.local()).then(|| Watch::new((id, req.clone())));
                let result = load(&req);
                if let (Some(active), Ok(loaded)) = (&mut current, &result) {
                    if loaded.target.path != req.target.path {
                        // A project resolves to one active chapter.
                        *active = Watch::new((
                            id,
                            Request {
                                target: loaded.target.clone(),
                                ..req
                            },
                        ));
                    }
                    if !matches!(loaded.label.as_str(), "DB" | "SQLITE" | "SQLITE3") {
                        active.wal = None;
                        active.last.1 = None;
                    }
                }
                if tx.send((id, result)).is_err() || waker.wake().is_err() {
                    break;
                }
            }
        });
        Self { send, results }
    }
}

#[cfg(test)]
mod tests;
