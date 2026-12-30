//! One local preview receiver per user. Only invocations with --reuse participate.
use std::{io, sync::mpsc};

use crate::source::Target;
use oxiview::desktop::WindowWaker;

#[cfg(unix)]
pub use unix::{Server, start};

#[cfg(not(unix))]
pub struct Server;

#[cfg(not(unix))]
pub fn start(_: &Target) -> io::Result<Option<Server>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "--reuse requires Unix sockets",
    ))
}

#[cfg(not(unix))]
impl Server {
    pub fn listen(self, _: WindowWaker) -> mpsc::Receiver<Target> {
        mpsc::channel().1
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        ffi::OsString,
        fs::{self, DirBuilder, File, Permissions},
        io::{Error, ErrorKind, Read, Write},
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
        path::Path,
        time::Duration,
    };

    const MAX_STDIN: u64 = 128 << 20;
    const MAX_PATH: u64 = 16 << 10;
    const TIMEOUT: Option<Duration> = Some(Duration::from_secs(5));

    pub struct Server(UnixListener);

    pub fn start(target: &Target) -> io::Result<Option<Server>> {
        let home = std::env::home_dir().ok_or_else(|| Error::other("No home directory"))?;
        start_at(&home, target)
    }

    fn start_at(home: &Path, target: &Target) -> io::Result<Option<Server>> {
        let dir = home.join(".peeknib");
        match DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != home.metadata()?.uid() {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Expected a private ~/.peeknib directory (0700)",
            ));
        }
        // Serialize stale socket reclamation and bind across simultaneous launches.
        let guard = File::open(&dir)?;
        guard.lock()?;
        let socket = dir.join("preview.sock");
        if let Ok(meta) = fs::symlink_metadata(&socket) {
            if !meta.file_type().is_socket() {
                return Err(Error::other(
                    "Refusing to replace a non-socket at ~/.peeknib/preview.sock",
                ));
            }
            match UnixStream::connect(&socket) {
                Ok(mut stream) => {
                    drop(guard);
                    configure(&stream)?;
                    send(&mut stream, target)?;
                    let mut ack = [0; 2];
                    stream.read_exact(&mut ack)?;
                    if ack != *b"OK" {
                        return Err(Error::other("Preview was rejected"));
                    }
                    return Ok(None);
                }
                Err(e) if e.kind() == ErrorKind::ConnectionRefused => fs::remove_file(&socket)?,
                Err(e) => return Err(e),
            }
        }
        let listener = UnixListener::bind(&socket)?;
        fs::set_permissions(socket, Permissions::from_mode(0o600))?;
        Ok(Some(Server(listener)))
    }

    fn configure(stream: &UnixStream) -> io::Result<()> {
        stream.set_read_timeout(TIMEOUT)?;
        stream.set_write_timeout(TIMEOUT)
    }

    impl Server {
        pub fn listen(self, waker: WindowWaker) -> mpsc::Receiver<Target> {
            let (tx, rx) = mpsc::sync_channel(2);
            std::thread::spawn(move || {
                while let Ok((mut stream, _)) = self.0.accept() {
                    let Ok(target) = configure(&stream).and_then(|_| receive(&mut stream)) else {
                        let _ = stream.write_all(b"NO");
                        continue;
                    };
                    match tx.try_send(target) {
                        Err(mpsc::TrySendError::Full(_)) => {
                            let _ = stream.write_all(b"NO");
                            continue;
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => break,
                        Ok(()) if waker.wake().is_err() => break,
                        Ok(()) => {}
                    }
                    let _ = stream.write_all(b"OK");
                }
            });
            rx
        }
    }

    // PNB1 | F(ile) or S(tdin) | u8 format length | u64 BE payload length
    //      | optional UTF-8 format | raw path bytes or stdin bytes
    fn send(writer: &mut impl Write, target: &Target) -> io::Result<()> {
        let format = target.format.as_deref().unwrap_or("");
        let len = u8::try_from(format.len()).map_err(|_| Error::other("Format too long"))?;
        let mut file = None;
        let mut path = target.path.clone();
        let (kind, size) = if target.pipe.is_some() {
            let source = File::open(&path)?;
            let size = source.metadata()?.len();
            file = Some(source);
            (b'S', size)
        } else {
            if target.local() {
                path = std::path::absolute(&path)?;
            }
            (b'F', path.as_os_str().len() as u64)
        };
        check_size(kind, size)?;
        writer.write_all(b"PNB1")?;
        writer.write_all(&[kind, len])?;
        writer.write_all(&size.to_be_bytes())?;
        writer.write_all(format.as_bytes())?;
        if let Some(source) = file {
            if io::copy(&mut source.take(size), writer)? != size {
                return Err(ErrorKind::UnexpectedEof.into());
            }
        } else {
            writer.write_all(path.as_os_str().as_bytes())?;
        }
        Ok(())
    }

    fn check_size(kind: u8, size: u64) -> io::Result<()> {
        match kind {
            b'F' if size <= MAX_PATH => Ok(()),
            b'S' if size <= MAX_STDIN => Ok(()),
            b'S' => Err(Error::other("--reuse input exceeds 128 MiB")),
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }

    fn receive(reader: &mut impl Read) -> io::Result<Target> {
        let mut header = [0; 6];
        reader.read_exact(&mut header)?;
        if &header[..4] != b"PNB1" {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut bytes = [0; 8];
        reader.read_exact(&mut bytes)?;
        let size = u64::from_be_bytes(bytes);
        check_size(header[4], size)?;
        let mut format = vec![0; header[5] as usize];
        reader.read_exact(&mut format)?;
        let format = String::from_utf8(format).map_err(|_| ErrorKind::InvalidData)?;
        let format = (!format.is_empty()).then_some(format);
        if header[4] == b'S' {
            let mut limit = reader.take(size);
            let target = Target::stdin(&mut limit, format)?;
            if limit.limit() != 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            return Ok(target);
        }
        let mut path = vec![0; size as usize];
        reader.read_exact(&mut path)?;
        if !path.is_empty() && (!path.starts_with(b"/") || path.contains(&0)) {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Target {
            format,
            ..Target::file(OsString::from_vec(path).into())
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::Arc;

        struct TestWindow;
        impl oxiview::desktop::WindowWake for TestWindow {
            fn wake(&self) -> Result<(), oxiview::desktop::Error> {
                Ok(())
            }
        }

        #[test]
        fn reclaims_stale_socket_and_forwards_private_targets() -> io::Result<()> {
            let temp = tempfile::tempdir_in(crate::source::scratch()?)?;
            let home = temp.path();
            let mut target = Target::file(OsString::from_vec(b"relative-\xff".to_vec()).into());
            target.format = Some("md".into());
            drop(start_at(home, &target)?);
            let server = start_at(home, &target)?.unwrap();
            let path = home.join(".peeknib/preview.sock");
            assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
            let rx = server.listen(WindowWaker::new(Arc::new(TestWindow)));
            assert!(start_at(home, &target)?.is_none());
            let received = rx.try_recv().unwrap();
            assert_eq!(received.path, std::path::absolute(&target.path)?);
            assert_eq!(received.format, target.format);

            let bytes = b"\0\xff\nx";
            let pipe = Target::stdin(&bytes[..], None)?;
            assert!(start_at(home, &pipe)?.is_none());
            let stdin = rx.try_recv().unwrap();
            drop(pipe);
            assert_eq!(fs::read(&stdin.path)?, bytes);
            drop(rx);
            assert!(start_at(home, &target).is_err()); // Listener closes on a dropped window.
            Ok(())
        }

        #[test]
        fn rejects_oversized_unknown_and_truncated_payloads() {
            for (kind, len) in [
                (b'S', MAX_STDIN + 1),
                (b'F', MAX_PATH + 1),
                (b'X', 0),
                (b'S', 1),
            ] {
                let input = [&b"PNB1"[..], &[kind, 0], &len.to_be_bytes()].concat();
                assert!(receive(&mut input.as_slice()).is_err());
            }
        }

        #[test]
        fn refuses_public_directory_and_never_removes_files() -> io::Result<()> {
            let temp = tempfile::tempdir_in(crate::source::scratch()?)?;
            let home = temp.path();
            let dir = home.join(".peeknib");
            fs::create_dir(&dir)?;
            fs::set_permissions(&dir, Permissions::from_mode(0o755))?;
            assert!(start_at(home, &Target::default()).is_err());
            fs::set_permissions(&dir, Permissions::from_mode(0o700))?;
            let path = dir.join("preview.sock");
            fs::write(&path, b"keep")?;
            assert!(start_at(home, &Target::default()).is_err());
            assert_eq!(fs::read(path)?, b"keep");
            Ok(())
        }
    }
}
