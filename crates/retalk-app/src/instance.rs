//! A second desktop launch asks the resident process to open settings.
use std::{
    env, fs,
    io::{self, ErrorKind, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{SocketAddr, UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::watch,
    task::JoinHandle,
    time::timeout,
};

const SETTINGS: &[u8] = b"settings";

pub(super) struct Instance {
    socket: SocketFile,
    task: JoinHandle<()>,
}

impl Instance {
    pub(super) fn start(requests: watch::Sender<crate::DesktopRequest>) -> io::Result<Option<Self>> {
        // Ask the kernel for our effective uid without trusting $USER/$UID.
        let uid = tokio::net::UnixStream::pair()?.0.peer_cred()?.uid();
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let path = socket_path(runtime.as_deref(), uid);
        Self::bind(&path, uid, requests)
    }

    fn bind(path: &Path, uid: u32, requests: watch::Sender<crate::DesktopRequest>) -> io::Result<Option<Self>> {
        // Binding first makes two simultaneous launches compete for one name.
        for _ in 0..3 {
            let listener = match UnixListener::bind(path) {
                Ok(listener) => listener,
                Err(e) if e.kind() == ErrorKind::AddrInUse => {
                    let existing = match SocketFile::inspect(path, uid) {
                        Err(e) if e.kind() == ErrorKind::NotFound => continue,
                        result => result?,
                    };
                    if forward_or_recover(UnixStream::connect(path), || existing.remove_if_same())? {
                        return Ok(None);
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            let socket = SocketFile::inspect(path, uid)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            let listener = tokio::net::UnixListener::from_std(listener)?;
            let task = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    if stream.peer_cred().is_ok_and(|peer| peer.uid() == uid) {
                        handle_request(stream, &requests).await;
                    }
                }
            });
            return Ok(Some(Self { socket, task }));
        }
        Err(ErrorKind::AddrInUse.into())
    }
}

/// True when the resident has been notified. Retry binding only if the
/// original socket disappeared or explicitly refused our connection.
fn forward_or_recover(
    connection: io::Result<impl Write>,
    remove_stale: impl FnOnce() -> io::Result<()>,
) -> io::Result<bool> {
    match connection {
        Ok(mut stream) => {
            stream.write_all(SETTINGS)?;
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            remove_stale()?;
            Ok(false)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

async fn handle_request(stream: impl AsyncRead + Unpin, requests: &watch::Sender<crate::DesktopRequest>) {
    // One short command per connection. Bound both its length and duration.
    let mut message = Vec::new();
    let mut input = stream.take(10);
    if matches!(timeout(Duration::from_secs(1), input.read_to_end(&mut message)).await, Ok(Ok(_)))
        && (message == SETTINGS || message == b"settings\n")
    {
        requests.send_replace(crate::DesktopRequest::Settings);
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.task.abort();
        let _ = self.socket.remove_if_same();
    }
}

fn socket_path(runtime: Option<&Path>, uid: u32) -> PathBuf {
    if let Some(dir) = runtime {
        let path = dir.join("retalk.sock");
        if dir.is_absolute()
            && dir.metadata().is_ok_and(|m| m.is_dir() && m.uid() == uid)
            && SocketAddr::from_pathname(&path).is_ok()
        {
            return path;
        }
    }
    PathBuf::from(format!("/tmp/retalk-{uid}.sock"))
}

// Never unlink a symlink, a regular file, another user's socket, or a socket
// that replaced ours between the failed connection and cleanup.
struct SocketFile {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

impl SocketFile {
    fn inspect(path: &Path, uid: u32) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_socket() || meta.uid() != uid {
            return Err(io::Error::new(ErrorKind::AddrInUse, "ReTalk 套接字路径被占用"));
        }
        Ok(Self { path: path.to_owned(), dev: meta.dev(), ino: meta.ino() })
    }

    fn remove_if_same(&self) -> io::Result<()> {
        match fs::symlink_metadata(&self.path) {
            Ok(m) if m.file_type().is_socket() && (m.dev(), m.ino()) == (self.dev, self.ino) => {
                fs::remove_file(&self.path)
            }
            Ok(_) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn path_uses_runtime_directory_or_uid() {
        let dir = tempdir().unwrap();
        let uid = dir.path().metadata().unwrap().uid();
        assert_eq!(socket_path(Some(dir.path()), uid), dir.path().join("retalk.sock"));
        for invalid in [None, Some(Path::new("")), Some(Path::new("relative"))] {
            assert_eq!(socket_path(invalid, uid), PathBuf::from(format!("/tmp/retalk-{uid}.sock")));
        }
    }

    #[test]
    fn only_connection_refused_allows_removing_a_stale_socket() {
        for kind in [ErrorKind::ConnectionRefused, ErrorKind::NotFound, ErrorKind::PermissionDenied] {
            let mut removed = false;
            let result = forward_or_recover(Err::<Vec<u8>, _>(kind.into()), || {
                removed = true;
                Ok(())
            });
            assert_eq!(removed, kind == ErrorKind::ConnectionRefused);
            if kind == ErrorKind::PermissionDenied {
                assert_eq!(result.unwrap_err().kind(), kind);
            } else {
                assert!(!result.unwrap());
            }
        }
    }

    #[tokio::test]
    async fn relaunch_requests_settings_and_preserves_replacement_socket() {
        let dir = tempdir().unwrap();
        let uid = dir.path().metadata().unwrap().uid();
        let path = dir.path().join("retalk.sock");
        let (tx, mut requests) = watch::channel(crate::DesktopRequest::Settings);
        match UnixListener::bind(&path) {
            Ok(stale) => drop(stale),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                // Restricted test runners deny AF_UNIX. Exercise the same wire
                // protocol using an in-memory stream without a real desktop.
                eprintln!("AF_UNIX denied, testing the settings protocol in memory");
                let mut wire = Vec::new();
                assert!(forward_or_recover(Ok(&mut wire), || panic!("live socket")).unwrap());
                assert_eq!(wire, b"settings");
                handle_request(wire.as_slice(), &tx).await;
                assert!(requests.has_changed().unwrap());
                return;
            }
            Err(e) => panic!("cannot create test socket: {e}"),
        }
        let resident = Instance::bind(&path, uid, tx.clone()).unwrap().unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        UnixStream::connect(&path).unwrap().write_all(b"unknown").unwrap();
        assert!(timeout(Duration::from_millis(30), requests.changed()).await.is_err());
        for _ in 0..2 {
            assert!(Instance::bind(&path, uid, tx.clone()).unwrap().is_none());
            timeout(Duration::from_secs(2), requests.changed()).await.unwrap().unwrap();
        }
        drop(resident);
        assert!(!path.exists());
        let resident = Instance::bind(&path, uid, tx).unwrap().unwrap();
        let other = dir.path().join("other");
        drop(UnixListener::bind(&other).unwrap());
        fs::rename(&other, &path).unwrap();
        drop(resident);
        assert!(path.exists());
    }

    #[test]
    fn cleanup_preserves_unrelated_files_and_symlinks() {
        let dir = tempdir().unwrap();
        let uid = dir.path().metadata().unwrap().uid();
        let path = dir.path().join("retalk.sock");
        fs::write(&path, "unrelated").unwrap();
        assert!(SocketFile::inspect(&path, uid).is_err());
        let meta = path.metadata().unwrap();
        let stale = SocketFile { path: path.clone(), dev: meta.dev(), ino: meta.ino() };
        stale.remove_if_same().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "unrelated");
        let other = dir.path().join("other");
        fs::rename(&path, &other).unwrap();
        symlink(&other, &path).unwrap();
        assert!(SocketFile::inspect(&path, uid).is_err());
        stale.remove_if_same().unwrap();
        assert!(path.is_symlink() && other.exists());
    }

    #[tokio::test]
    async fn only_settings_wakes_the_idle_desktop() {
        use crate::{desktop, AppConfig, Coordinator, LocalOcrManager, Next};
        use retalk_core::{ocr::{OcrEngine, OcrError}, OcrBox};
        use retalk_platform::{MockPlatformBackend, RgbaImage};
        use std::sync::Arc;

        struct NoOcr;
        #[async_trait::async_trait]
        impl OcrEngine for NoOcr {
            fn name(&self) -> &str { "unused" }
            async fn recognize(&self, _: &RgbaImage) -> Result<Vec<OcrBox>, OcrError> {
                panic!("opening settings must not trigger OCR")
            }
        }

        let dir = tempdir().unwrap();
        let coordinator = Coordinator::start(
            Arc::new(MockPlatformBackend::new()),
            LocalOcrManager::new(NoOcr),
            AppConfig::default(),
            dir.path().join("roles.json"),
        ).unwrap();
        let (tx, mut requests) = watch::channel(crate::DesktopRequest::Settings);
        for message in ["", "unknown", "settings-extra"] {
            handle_request(message.as_bytes(), &tx).await;
            assert!(!requests.has_changed().unwrap());
        }
        let (mut client, server) = tokio::io::duplex(4);
        let send = async move {
            tokio::io::AsyncWriteExt::write_all(&mut client, SETTINGS).await.unwrap();
            drop(client);
        };
        let next = timeout(Duration::from_secs(2), async {
            tokio::join!(desktop(&coordinator, &mut requests), send, handle_request(server, &tx)).0
        }).await.unwrap().unwrap();
        assert!(next == Next::Settings);
        assert!(!requests.has_changed().unwrap());
        coordinator.shutdown().await;
    }
}
