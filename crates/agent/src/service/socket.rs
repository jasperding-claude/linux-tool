//! Bind only in the service's runtime directory.

use socket2::{Domain, SockAddr, Socket, Type};
use std::{
    fs,
    io::{self, ErrorKind},
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tokio::net::{UnixListener, UnixStream};

pub(super) struct Bound {
    pub(super) listener: UnixListener,
    _file: SocketFile,
}

struct SocketFile {
    path: PathBuf,
    inode: u64,
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.file_type().is_socket() && m.ino() == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Serialize the probe, stale-file removal and bind across simultaneous starts.
pub(super) async fn bind(path: &Path) -> io::Result<Bound> {
    let directory = fs::File::open(path.parent().unwrap_or(Path::new(".")))?;
    directory.try_lock()?;
    match UnixStream::connect(path).await {
        Ok(_) => return Err(ErrorKind::AddrInUse.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            if !fs::symlink_metadata(path)?.file_type().is_socket() {
                return Err(ErrorKind::AlreadyExists.into());
            }
            fs::remove_file(path)?;
        }
        Err(e) => return Err(e),
    }
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SockAddr::unix(path)?)?;
    let file = SocketFile {
        path: path.to_owned(),
        inode: fs::symlink_metadata(path)?.ino(),
    };
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    socket.listen(16)?;
    Ok(Bound {
        listener: UnixListener::from_std(socket.into())?,
        _file: file,
    })
}
