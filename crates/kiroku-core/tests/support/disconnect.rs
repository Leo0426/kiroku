//! A disposable mount point that tests can rename while its contents are open.
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn library(parent: &Path) -> PathBuf {
    let base = parent.canonicalize().unwrap();
    let root = base.join("library");
    #[cfg(windows)]
    {
        // Windows does not permit renaming a directory with open descendants
        // (SQLite, journal handles, active directory walks). Detach the root
        // alias instead, keeping the old volume live through those handles.
        let storage = base.join("mounted-data");
        fs::create_dir(&storage).unwrap();
        std::os::windows::fs::symlink_dir(storage, &root).unwrap();
    }
    #[cfg(not(windows))]
    fs::create_dir(&root).unwrap();
    root
}
