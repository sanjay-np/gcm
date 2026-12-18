use std::fs::File;
use std::io;
use std::path::{Component, Path};

/// Open a repository file without following symlinks, including in parent directories.
pub fn open_regular(root: &Path, relative: &Path) -> io::Result<Option<File>> {
    let mut parts = relative.components().peekable();
    #[cfg(unix)]
    let mut dir = File::open(root)?;
    #[cfg(not(unix))]
    let mut path = root.to_path_buf();

    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Ok(None);
        };
        let last = parts.peek().is_none();
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, openat};
            use rustix::io::Errno;

            // Resolve each component relative to an open directory so a rename
            // between checking and reading cannot redirect us through a link.
            let flags = OFlags::RDONLY
                | OFlags::NOFOLLOW
                | OFlags::CLOEXEC
                | if last {
                    OFlags::NONBLOCK
                } else {
                    OFlags::DIRECTORY
                };
            let file = match openat(&dir, name, flags, Mode::empty()) {
                Ok(fd) => File::from(fd),
                Err(Errno::LOOP | Errno::NOTDIR | Errno::NOENT) => return Ok(None),
                Err(err) => return Err(err.into()),
            };
            if last {
                return Ok(file.metadata()?.is_file().then_some(file));
            }
            dir = file;
        }
        #[cfg(not(unix))]
        {
            path.push(name);
            let metadata = match path.symlink_metadata() {
                Ok(metadata) => metadata,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(err) => return Err(err),
            };
            if metadata.is_symlink() || (!last && !metadata.is_dir()) {
                return Ok(None);
            }
            if last && metadata.is_file() {
                return File::open(path).map(Some);
            }
        }
    }
    Ok(None)
}
