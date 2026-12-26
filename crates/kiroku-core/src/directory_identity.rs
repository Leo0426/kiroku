//! Directory identity for long-lived import snapshots and revision previews.
//! The operation-level RootGuard remains held for the active library.
#[cfg(unix)]
use std::fs;
use std::{io, path::Path};

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DirectoryIdentity {
    device: u64,
    inode: u64,
    generation: DirectoryGeneration,
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum DirectoryGeneration {
    Birth(std::time::SystemTime),
    Change(i64, i64),
}

#[cfg(unix)]
impl DirectoryIdentity {
    pub(crate) fn capture(dir: &Path) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;

        let metadata = fs::symlink_metadata(dir)?;
        if !metadata.is_dir() {
            return Err(io::Error::other("指定路径不是目录"));
        }
        // Retain an identity instead of holding one open directory per movie.
        // On filesystems without a birth time, reject a changed directory conservatively.
        let generation = match metadata.created() {
            Ok(time) if time != std::time::UNIX_EPOCH => DirectoryGeneration::Birth(time),
            _ => DirectoryGeneration::Change(metadata.ctime(), metadata.ctime_nsec()),
        };
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            generation,
        })
    }
}

#[cfg(not(unix))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DirectoryIdentity(same_file::Handle);

#[cfg(not(unix))]
impl DirectoryIdentity {
    pub(crate) fn capture(dir: &Path) -> io::Result<Self> {
        same_file::Handle::from_path(dir).map(Self)
    }
}

impl DirectoryIdentity {
    pub(crate) fn verify(&self, dir: &Path) -> io::Result<()> {
        if Self::capture(dir)? != *self {
            return Err(io::Error::other("目录身份已变化，请重新预览"));
        }
        Ok(())
    }
}
