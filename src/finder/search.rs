//! Enumerate names once per picker. Content searches use only immutable buffer snapshots.
use super::{Buffer, Choice, Kind};
use ignore::WalkBuilder;
use oxiview::desktop::WindowWaker;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

const MAX_FILES: usize = 50_000;
pub(super) const MAX_HITS: usize = 1_000;

pub(super) struct Hit {
    pub choice: Choice,
    pub title: String,
    pub detail: String,
    pub dirty: bool,
}

#[derive(Default)]
pub(super) struct Results {
    pub hits: Vec<Hit>,
    pub limited: bool,
    pub unreadable: bool,
}

pub(super) struct Index {
    kind: Kind,
    root: PathBuf,
    files: Vec<PathBuf>,
    visible_count: Option<usize>,
    buffers: Vec<Buffer>,
    limited: bool,
    unreadable: bool,
}

impl Index {
    pub fn new(kind: Kind, root: PathBuf, buffers: Vec<Buffer>) -> Self {
        Self {
            kind,
            root,
            buffers,
            files: Vec::new(),
            visible_count: None,
            limited: false,
            unreadable: false,
        }
    }

    fn scan(&mut self, hidden: bool, stopped: impl Fn() -> bool) {
        if self.kind != Kind::Files {
            return;
        }
        let walk = WalkBuilder::new(&self.root)
            .hidden(!hidden)
            .follow_links(false)
            .require_git(false)
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !entry.file_type().is_some_and(|t| t.is_dir())
                    || !matches!(
                        entry.file_name().to_str(),
                        Some(
                            ".git"
                                | ".hg"
                                | ".svn"
                                | "target"
                                | "node_modules"
                                | "dist"
                                | "build"
                                | "__pycache__"
                        )
                    )
            })
            .build();
        for entry in walk {
            if stopped() {
                break;
            }
            let Ok(entry) = entry else {
                self.unreadable = true;
                continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if hidden
                && !entry
                    .path()
                    .strip_prefix(&self.root)
                    .is_ok_and(|path| path.iter().any(|s| s.as_encoded_bytes().starts_with(b".")))
            {
                continue;
            }
            if self.files.len() >= MAX_FILES {
                self.limited = true;
                break;
            }
            self.files.push(entry.into_path());
        }
    }

    fn search(&mut self, query: &str, stale: impl Fn() -> bool) -> Results {
        let query = if self.kind == Kind::Files {
            query.trim_start_matches("./")
        } else {
            query
        };
        let hidden = query.split('/').any(|c| c.starts_with('.') && c != "..");
        if self.kind == Kind::Files && hidden && self.visible_count.is_none() {
            // Defer scanning dot directories until the user explicitly asks.
            let start = self.files.len();
            self.scan(true, &stale);
            if stale() {
                self.files.truncate(start);
                return Results::default();
            }
            self.visible_count = Some(start);
        }
        let mut out = Results {
            limited: self.limited,
            unreadable: self.unreadable,
            ..Results::default()
        };
        let needle = query.to_ascii_lowercase();
        if self.kind == Kind::Grep {
            if needle.is_empty() {
                return out;
            }
            for buffer in &self.buffers {
                for (line, text) in buffer.text.lines().enumerate() {
                    if stale() {
                        return Results::default();
                    }
                    if let Some(start) = text.to_ascii_lowercase().find(&needle) {
                        if out.hits.len() == MAX_HITS {
                            out.limited = true;
                            return out;
                        }
                        let column = text[..start].chars().count() + 1;
                        let from = text[..start]
                            .char_indices()
                            .rev()
                            .nth(20)
                            .map_or(0, |(i, _)| i);
                        let title = text[from..]
                            .trim_start()
                            .chars()
                            .take(160)
                            .collect::<String>()
                            .replace('\t', " ");
                        out.hits.push(Hit {
                            title,
                            detail: format!("{}:{}  ·  {}", line + 1, column, buffer.name),
                            dirty: buffer.dirty,
                            choice: Choice::Position {
                                id: buffer.id,
                                line: line + 1,
                                column,
                            },
                        });
                    }
                }
            }
        } else if self.kind == Kind::Files {
            let mut matches = Vec::new();
            let count = if hidden {
                self.files.len()
            } else {
                self.visible_count.unwrap_or(self.files.len())
            };
            for file in &self.files[..count] {
                if stale() {
                    return Results::default();
                }
                let relative = file.strip_prefix(&self.root).unwrap_or(file);
                if let Some(rank) = score(&relative.to_string_lossy(), &needle) {
                    matches.push((rank, relative, file));
                }
            }
            if matches.len() > MAX_HITS {
                matches.select_nth_unstable(MAX_HITS);
                matches.truncate(MAX_HITS);
                out.limited = true;
            }
            matches.sort_unstable();
            for (_, relative, file) in matches {
                let title = file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let dir = relative.parent().unwrap_or(&self.root).to_string_lossy();
                out.hits.push(Hit {
                    title,
                    detail: if dir.is_empty() {
                        "./".into()
                    } else {
                        dir.into_owned()
                    },
                    dirty: false,
                    choice: Choice::File(file.to_owned()),
                });
            }
        } else {
            let mut matches = Vec::new();
            for buffer in &self.buffers {
                if let Some(rank) = score(&buffer.name, &needle) {
                    matches.push((if needle.is_empty() { 0 } else { rank }, buffer));
                }
            }
            matches.sort_by_key(|m| m.0);
            for (_, buffer) in matches {
                out.hits.push(Hit {
                    choice: Choice::Position {
                        id: buffer.id,
                        line: 1,
                        column: 1,
                    },
                    title: buffer
                        .name
                        .rsplit(std::path::MAIN_SEPARATOR)
                        .next()
                        .unwrap_or(&buffer.name)
                        .to_owned(),
                    detail: buffer.name.clone(),
                    dirty: buffer.dirty,
                });
            }
        }
        out
    }
}

// Prefer exact filenames, then contiguous filename matches, then relative
// paths. Subsequence matching lets "rmd" find "README.md".
fn score(path: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(path.matches(std::path::MAIN_SEPARATOR).count());
    }
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit(std::path::MAIN_SEPARATOR).next()?;
    if lower == needle {
        return Some(0);
    }
    if name == needle {
        return Some(1);
    }
    if name.starts_with(needle) {
        return Some(1 + name.len().min(99));
    }
    if let Some(i) = name.find(needle) {
        return Some(101 + i.min(99));
    }
    if let Some(i) = lower.find(needle) {
        return Some(201 + i.min(99));
    }
    let mut chars = needle.chars().filter(|c| !c.is_whitespace());
    let mut want = chars.next()?;
    let mut gap = 0;
    let mut matched = false;
    for ch in lower.chars() {
        if ch == want {
            matched = true;
            let Some(next) = chars.next() else {
                return Some(301 + gap + path.len());
            };
            want = next;
        } else if matched {
            gap += 3
        }
    }
    None
}

pub(super) enum Search {
    Local(Index),
    Worker {
        send: mpsc::Sender<(u64, String)>,
        receive: mpsc::Receiver<(u64, Results)>,
        generation: Arc<AtomicU64>,
    },
}

impl Search {
    pub fn new(mut index: Index, wake: Option<WindowWaker>) -> Self {
        let Some(wake) = wake else {
            index.scan(false, || false);
            return Self::Local(index);
        };
        let (send, jobs) = mpsc::channel::<(u64, String)>();
        let (publish, receive) = mpsc::sync_channel(1);
        let generation = Arc::new(AtomicU64::new(0));
        let latest = generation.clone();
        std::thread::spawn(move || {
            index.scan(false, || latest.load(Ordering::Relaxed) == u64::MAX);
            while let Ok(job) = jobs.recv() {
                let (id, query) = jobs.try_iter().last().unwrap_or(job);
                let stale = || latest.load(Ordering::Relaxed) != id;
                let results = index.search(&query, stale);
                if stale() {
                    continue;
                }
                if publish.send((id, results)).is_err() || wake.wake().is_err() {
                    break;
                }
            }
        });
        Self::Worker {
            send,
            receive,
            generation,
        }
    }

    pub fn request(&mut self, query: &str) -> Option<Results> {
        match self {
            Self::Local(index) => Some(index.search(query, || false)),
            Self::Worker {
                send, generation, ..
            } => {
                let id = generation.fetch_add(1, Ordering::Relaxed) + 1;
                if send.send((id, query.to_owned())).is_err() {
                    return Some(Results {
                        unreadable: true,
                        ..Default::default()
                    });
                }
                None
            }
        }
    }

    pub fn poll(&self) -> Option<Results> {
        let Self::Worker {
            receive,
            generation,
            ..
        } = self
        else {
            return None;
        };
        let id = generation.load(Ordering::Relaxed);
        receive
            .try_iter()
            .find_map(|(n, result)| (id == n).then_some(result))
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        if let Self::Worker { generation, .. } = self {
            generation.store(u64::MAX, Ordering::Relaxed)
        }
    }
}
