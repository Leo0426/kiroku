//! Windows ownership checks must address the link entry, never its referent.
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub volume: u64,
    pub index: u128,
    birth: u64,
}

impl Identity {
    pub fn stamp(self) -> String {
        format!("win:{}:{:032x}:{}", self.volume, self.index, self.birth)
    }
}

fn open_entry(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn read_id(file: &File, link: bool) -> io::Result<Identity> {
    let meta = file.metadata()?;
    if link {
        if !meta.file_type().is_symlink() {
            return Err(io::Error::other("目标不是文件软链接"));
        }
    } else if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("目标不是普通文件"));
    }
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the borrowed file stays open and info is a writable, correctly sized
    // FILE_ID_INFO. The synchronous call does not retain the pointer.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = u128::from_le_bytes(info.FileId.Identifier);
    if index == 0 || index == u128::MAX {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "文件系统未提供有效的文件标识",
        ));
    }
    Ok(Identity {
        volume: info.VolumeSerialNumber,
        index,
        birth: meta.creation_time(),
    })
}

pub(crate) fn regular(file: &File) -> io::Result<Identity> {
    read_id(file, false)
}

pub(crate) fn regular_at(path: &Path) -> io::Result<Identity> {
    regular(&open_entry(path)?)
}

/// read_link may return a DOS/UNC prefix for a stored verbatim source. Compare
/// only these equivalent prefixes; do not follow the path or fold traversal.
pub(crate) fn same_target(actual: &Path, source: &Path) -> bool {
    if actual.as_os_str() == source.as_os_str() {
        return true;
    }
    equivalent_tails(actual, source)
        .is_some_and(|(a, b)| a.as_path().as_os_str() == b.as_path().as_os_str())
}

fn equivalent_tails<'a, 'b>(
    actual: &'a Path,
    source: &'b Path,
) -> Option<(std::path::Components<'a>, std::path::Components<'b>)> {
    use std::path::{Component, Prefix};
    if !actual.is_absolute() || !source.is_absolute() {
        return None;
    }
    let mut left = actual.components();
    let mut right = source.components();
    let (Some(Component::Prefix(a)), Some(Component::Prefix(b))) = (left.next(), right.next())
    else {
        return None;
    };
    let same_root = match (a.kind(), b.kind()) {
        (Prefix::Disk(a), Prefix::VerbatimDisk(b)) | (Prefix::VerbatimDisk(a), Prefix::Disk(b)) => {
            a == b
        }
        (Prefix::UNC(a, b), Prefix::VerbatimUNC(c, d))
        | (Prefix::VerbatimUNC(a, b), Prefix::UNC(c, d)) => a == c && b == d,
        _ => false,
    };
    same_root.then_some((left, right))
}

/// Match a configured drive or UNC root against its verbatim form without
/// following filesystem links or canonicalizing untrusted descendants.
pub(crate) fn strip_equivalent_root<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    use std::path::Component::RootDir;
    let (mut path, mut root) = equivalent_tails(path, root)?;
    // UNC share roots can have an implicit separator.
    if path.clone().next() == Some(RootDir) {
        path.next();
    }
    if root.clone().next() == Some(RootDir) {
        root.next();
    }
    for component in root {
        if path.next() != Some(component) {
            return None;
        }
    }
    Some(path.as_path())
}

pub(crate) fn same_link(left: &Path, right: &Path) -> io::Result<bool> {
    // Keep both entries open until the comparison. Two separate symlinks to
    // the same target have identical text but different file IDs.
    let left = open_entry(left)?;
    let right = open_entry(right)?;
    Ok(read_id(&left, true)? == read_id(&right, true)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn link_text_matches_only_equivalent_drive_and_unc_prefixes() {
        let source = Path::new(r"\\?\C:\Media\video.mp4");
        assert!(same_target(Path::new(r"C:\Media\video.mp4"), source));
        for foreign in [
            r"D:\Media\video.mp4",
            r"C:\other\video.mp4",
            r"Media\video.mp4",
            r"C:\other\..\Media\video.mp4",
            r"\\.\C:\Media\video.mp4",
        ] {
            assert!(!same_target(Path::new(foreign), source));
        }
        let unc = Path::new(r"\\?\UNC\host\share\video.mp4");
        assert!(same_target(Path::new(r"\\host\share\video.mp4"), unc));
        assert!(!same_target(Path::new(r"\\other\share\video.mp4"), unc));
        assert!(!same_target(Path::new(r"\\host\other\video.mp4"), unc));
    }

    #[test]
    fn identity_follows_hard_links_but_not_same_byte_replacements_or_reparse_points() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("sample.mp4");
        let alias = temp.path().join("alias.mp4");
        let link = temp.path().join("link.mp4");
        fs::write(&file, b"sample").unwrap();
        fs::hard_link(&file, &alias).unwrap();
        let stamped = super::super::identity_file(&File::open(&file).unwrap()).unwrap();
        assert_eq!(super::super::identity(&alias).unwrap(), stamped);
        std::os::windows::fs::symlink_file(&file, &link).unwrap();
        assert!(super::super::identity(&link).is_err());
        fs::remove_file(&file).unwrap();
        fs::write(&file, b"sample").unwrap();
        assert_ne!(super::super::identity(&file).unwrap(), stamped);
        assert_eq!(super::super::identity(&alias).unwrap(), stamped);
    }
}
