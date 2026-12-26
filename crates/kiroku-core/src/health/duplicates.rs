//! Read-only checks. A repeated code is a separate finding from two copies
//! with identical bytes. Never treat different parts as identical on name alone.
use super::{HealthIssue, HealthReport};
use crate::append;
use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

pub(super) fn check_codes<'a>(
    report: &mut HealthReport,
    entries: impl Iterator<Item = (&'a PathBuf, &'a str)>,
) {
    let mut entries: Vec<_> = entries
        .filter(|(_, code)| !code.trim().is_empty())
        .collect();
    entries.sort_unstable();
    let mut first = HashMap::new();
    for (dir, code) in entries {
        let normalized = crate::code::parse_code(code)
            .map(|c| c.id)
            .unwrap_or_else(|| code.to_owned());
        let previous = *first.entry(normalized).or_insert(dir);
        if dir != previous {
            report.issues.push(HealthIssue {
                kind: "duplicateCode".into(),
                severity: "warning".into(),
                dir: dir.clone(),
                code: Some(code.into()),
                path: dir.clone(),
                related: Some(previous.clone()),
                message: "多个影片目录使用同一编号，请核对版本与索引".into(),
                action: "reveal".into(),
            });
        }
    }
}

pub(super) fn compare(
    report: &mut HealthReport,
    mut files: Vec<(PathBuf, Option<String>)>,
    cancel: &CancellationToken,
    progress: &dyn Fn(u64, u64),
) {
    files.sort_unstable();
    let mut sizes = BTreeMap::new();
    #[cfg(unix)]
    let mut inodes = std::collections::HashSet::new();
    for (path, code) in files {
        if cancel.is_cancelled() {
            return;
        }
        let Ok(stat) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !stat.is_file() || stat.len() == 0 {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if stat.nlink() > 1 && !inodes.insert((stat.dev(), stat.ino())) {
                continue;
            }
        }
        sizes
            .entry(stat.len())
            .or_insert_with(Vec::new)
            .push((path, code));
    }
    sizes.retain(|_, files| files.len() > 1);
    let total = sizes.iter().fold(0_u64, |sum, (size, files)| {
        sum.saturating_add(size.saturating_mul(files.len() as u64))
    });
    progress(0, total);
    let mut offset = 0_u64;
    let reported = Cell::new(0_u64);
    for (size, group) in sizes {
        let mut first: HashMap<String, PathBuf> = HashMap::new();
        for (path, code) in group {
            if cancel.is_cancelled() {
                return;
            }
            let result = append::confined_path(&report.root, &path).and_then(|_| {
                append::fingerprint_observed(&path, cancel, &|bytes, _| {
                    let done = offset.saturating_add(bytes.min(size));
                    if done.saturating_sub(reported.get()) >= 8 * 1024 * 1024 {
                        progress(done, total);
                        reported.set(done);
                    }
                })
            });
            offset = offset.saturating_add(size);
            if cancel.is_cancelled() {
                return;
            }
            let dir = path.parent().unwrap_or(Path::new("")).to_owned();
            match result {
                Ok(proof) => {
                    // The final component is the content hash. The other components
                    // describe the file identity and must differ for independent copies.
                    let Some((_, digest)) = proof.rsplit_once(':') else {
                        continue;
                    };
                    let Some(old) = first.get(digest) else {
                        first.insert(digest.into(), path);
                        continue;
                    };
                    if !matches!(same_file::is_same_file(&path, old), Ok(false)) {
                        continue;
                    }
                    report.issues.push(HealthIssue {
                        kind: "duplicateVideo".into(),
                        severity: "warning".into(),
                        dir,
                        code,
                        path,
                        related: Some(old.clone()),
                        message: "两个独立视频的大小与完整 SHA-256 校验值相同".into(),
                        action: "reveal".into(),
                    });
                }
                Err(error) => super::add(
                    report,
                    "unreadable",
                    &dir,
                    code.as_deref(),
                    &path,
                    format!("无法核对视频内容，{error}"),
                    "reveal",
                ),
            }
        }
    }
    progress(total, total);
}
