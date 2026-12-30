//! Only the local date and net count are persisted. No manuscript names or contents.
use crate::source::Target;
use oxiview::desktop::WindowWaker;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    sync::mpsc,
};

pub fn count(text: &str) -> i64 {
    text.chars().filter(|c| !c.is_whitespace()).count() as i64
}

#[derive(Default)]
pub struct Stats {
    other: Option<i64>,
    pending: Option<mpsc::Receiver<Option<i64>>>,
    today: i64,
}
impl Stats {
    pub fn start(target: &Target, waker: Option<WindowWaker>) -> Self {
        let mut stats = Self {
            today: daily(0).unwrap_or(0),
            ..Default::default()
        };
        if let (Some(project), Some(wake)) = (target.project.clone(), waker) {
            let active = target.path.clone();
            let (tx, rx) = mpsc::channel();
            stats.pending = Some(rx);
            std::thread::spawn(move || {
                let mut total = Some(0);
                for path in &project.chapters {
                    if path != &active {
                        let Ok(text) = chapter(path) else {
                            total = None;
                            break;
                        };
                        total = total.map(|n| n + count(&text));
                    }
                }
                if tx.send(total).is_ok() {
                    let _ = wake.wake();
                }
            });
        }
        stats
    }
    pub fn poll(&mut self) -> bool {
        if let Some(Ok(n)) = self.pending.as_ref().map(|r| r.try_recv()) {
            self.other = n;
            self.pending = None;
            true
        } else {
            false
        }
    }
    pub fn saved(&mut self, delta: i64) {
        self.today = daily(delta).unwrap_or(self.today + delta)
    }
    pub fn summary(&self, current: i64, delta: i64) -> String {
        let book = self
            .other
            .map_or(String::new(), |n| format!("    ·    全书 {}", n + current));
        format!(
            "本章 {current} 字{book}    ·    今日 {:+}",
            self.today + delta
        )
    }
}
pub fn chapter(path: &Path) -> io::Result<String> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Not a chapter"));
    }
    let mut s = String::new();
    file.take(4 * 1024 * 1024 + 1).read_to_string(&mut s)?;
    if s.len() > 4 * 1024 * 1024 {
        return Err(io::Error::other("Chapter exceeds 4 MiB"));
    }
    Ok(s)
}

fn daily(delta: i64) -> io::Result<i64> {
    #[cfg(test)]
    let root = crate::source::scratch()?;
    #[cfg(not(test))]
    let root = std::env::home_dir()
        .ok_or_else(|| io::Error::other("No home directory"))?
        .join(".peeknib");
    let day = chrono::Local::now().date_naive().to_string();
    let path = root.join("writing-count");
    if delta == 0 && !path.exists() {
        return Ok(0);
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    if !root.exists() {
        builder.create(&root)?
    }
    let lock = File::open(&root)?;
    lock.lock()?;
    let n = fs::read_to_string(&path)
        .ok()
        .and_then(|s| {
            let (date, n) = s.split_once(' ')?;
            if date == day {
                n.parse::<i64>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
        .saturating_add(delta);
    if delta != 0 {
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        write!(file, "{day} {n}")?;
        file.persist(path)?;
    }
    Ok(n)
}
