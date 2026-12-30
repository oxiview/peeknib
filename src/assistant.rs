//! Optional local process bridge. Context goes to stdin, never into arguments.
use oxiview::desktop::WindowWaker;
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

const LIMIT: usize = 32 << 10;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Continue,
    Analyze,
}

impl Task {
    fn prompt(self, context: &str) -> String {
        let instruction = match self {
            Self::Continue => {
                "Continue the manuscript in its original language, style and voice. Return only new text, without repeating the excerpt, explanations or markup."
            }
            Self::Analyze => {
                "Review character consistency, timeline conflicts and pacing. Cite specific passages for any concerns. Return concise notes in the manuscript's language without rewriting it."
            }
        };
        format!("{instruction}\n\nManuscript excerpt\n\n{context}")
    }
}

type Status = Result<(), String>;
enum Event {
    Chunk(String),
    Done(Status),
}

pub struct Stream {
    events: Receiver<Event>,
    stop: Sender<Status>,
    supervisor: Option<thread::JoinHandle<()>>,
    text: String,
    error: Option<String>,
    finished: bool,
}

impl Stream {
    pub fn start(
        command: &str,
        task: Task,
        context: &str,
        waker: WindowWaker,
    ) -> Result<Self, String> {
        let args = shlex::split(command).ok_or("Unmatched quotes in assistant command")?;
        let (program, args) = args.split_first().ok_or("Empty assistant command")?;
        let mut process = Process(
            Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|err| format!("Cannot start assistant: {err}"))?,
        );
        let mut input = process.0.stdin.take().ok_or("Missing assistant stdin")?;
        let output = process.0.stdout.take().ok_or("Missing assistant stdout")?;
        let prompt = task.prompt(context);
        let (tx, events) = mpsc::channel();
        let (stop, control) = mpsc::channel();

        // Drain stdout while writing the prompt, including when both exceed pipe capacity.
        let writer = stop.clone();
        thread::spawn(move || {
            let result = input
                .write_all(prompt.as_bytes())
                .map_err(|e| format!("Assistant input: {e}"));
            let _ = writer.send(result);
        });
        let reader = stop.clone();
        let updates = tx.clone();
        let wake = waker.clone();
        thread::spawn(move || {
            let result = read_chunks(output, |chunk| {
                updates
                    .send(Event::Chunk(chunk))
                    .map_err(|_| "Preview closed")?;
                wake.wake().map_err(|e| e.to_string())
            });
            let _ = reader.send(result);
        });
        let supervisor = thread::spawn(move || {
            let result = process.wait(control, TIMEOUT);
            drop(process);
            let _ = tx.send(Event::Done(result));
            let _ = waker.wake();
        });
        Ok(Self {
            events,
            stop,
            supervisor: Some(supervisor),
            text: String::new(),
            error: None,
            finished: false,
        })
    }

    pub fn poll(&mut self) -> bool {
        if self.finished {
            return false;
        }
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            changed = true;
            match event {
                Event::Chunk(chunk) => self.text.push_str(&chunk),
                Event::Done(result) => {
                    self.finished = true;
                    self.error = result.err().or_else(|| {
                        self.text
                            .trim()
                            .is_empty()
                            .then(|| "Assistant returned no text".into())
                    });
                    break;
                }
            }
        }
        changed
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn finished(&self) -> bool {
        self.finished
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.stop.send(Err("Cancelled".into()));
        // Reap the direct child before the last app window exits. The supervisor
        // never joins the potentially blocked stdin or stdout workers.
        if let Some(supervisor) = self.supervisor.take() {
            let _ = supervisor.join();
        }
    }
}

struct Process(Child);

impl Process {
    fn wait(&mut self, control: Receiver<Status>, timeout: Duration) -> Status {
        let deadline = Instant::now() + timeout;
        let mut completed = 0;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("Assistant timed out".into());
            }
            if completed == 2
                && let Some(status) = self.0.try_wait().map_err(|e| e.to_string())?
            {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("Assistant exited with {status}"))
                };
            }
            // Once both pipes close, keep cancellation live until the process exits.
            let wait = if completed == 2 {
                remaining.min(Duration::from_millis(20))
            } else {
                remaining
            };
            match control.recv_timeout(wait) {
                Ok(result) => {
                    result?;
                    completed += 1;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Cancelled".into()),
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn read_chunks(mut output: impl Read, mut emit: impl FnMut(String) -> Status) -> Status {
    let mut buffer = [0; 4096];
    let mut partial = Vec::new();
    let mut total = 0;
    loop {
        let count = output
            .read(&mut buffer)
            .map_err(|e| format!("Assistant output: {e}"))?;
        if count == 0 {
            return if partial.is_empty() {
                Ok(())
            } else {
                Err("Truncated UTF-8 from assistant".into())
            };
        }
        total += count;
        if total > LIMIT {
            return Err("Assistant output exceeds 32 KiB".into());
        }
        partial.extend_from_slice(&buffer[..count]);
        let text = match str::from_utf8(&partial) {
            Ok(text) => text,
            Err(e) if e.error_len().is_none() => {
                str::from_utf8(&partial[..e.valid_up_to()]).map_err(|e| e.to_string())?
            }
            Err(_) => return Err("Assistant output is not UTF-8".into()),
        };
        let len = text.len();
        if len > 0 {
            emit(text.to_owned())?;
            partial.drain(..len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_can_cross_reads_without_replacement() {
        let data = format!("{}山𠮷", "x".repeat(4095));
        let mut chunks = vec![];
        read_chunks(data.as_bytes(), |chunk| {
            chunks.push(chunk);
            Ok(())
        })
        .unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks.concat(), data);
        assert!(read_chunks(&b"\xe4\x80"[..], |_| Ok(())).is_err());
        assert!(read_chunks(&b"\xff"[..], |_| Ok(())).is_err());
        assert!(read_chunks(&[b'x'; LIMIT][..], |_| Ok(())).is_ok());
        assert!(read_chunks(&[b'x'; LIMIT + 1][..], |_| Ok(())).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn cat_receives_literal_context_and_notifies_the_window() {
        struct Window(Sender<()>);
        impl oxiview::desktop::WindowWake for Window {
            fn wake(&self) -> Result<(), oxiview::desktop::Error> {
                let _ = self.0.send(());
                Ok(())
            }
        }
        let (tx, wakeups) = mpsc::channel();
        let window = WindowWaker::new(std::sync::Arc::new(Window(tx)));
        let context = "第一章\n$HOME 'quotes' | *";
        for task in [Task::Continue, Task::Analyze] {
            let mut stream = Stream::start("'/bin/cat'", task, context, window.clone()).unwrap();
            while !stream.finished() {
                wakeups.recv_timeout(Duration::from_secs(2)).unwrap();
                stream.poll();
            }
            assert_eq!(stream.error(), None);
            assert_eq!(stream.text(), task.prompt(context));
            assert!(!stream.poll());
        }
        for command in ["", "bad 'quote"] {
            assert!(Stream::start(command, Task::Continue, context, window.clone()).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn blocked_process_honors_timeout_and_cancellation() {
        let mut process = Process(
            Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let (sender, control) = mpsc::channel();
        assert!(
            process
                .wait(control, Duration::from_millis(10))
                .unwrap_err()
                .contains("timed out")
        );
        drop(sender);
        let (stop, control) = mpsc::channel();
        let stream = Stream {
            events: mpsc::channel().1,
            stop,
            supervisor: None,
            text: String::new(),
            error: None,
            finished: false,
        };
        drop(stream);
        assert_eq!(process.wait(control, TIMEOUT).unwrap_err(), "Cancelled");
    }
}
