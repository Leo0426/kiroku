//! 操作意图先持久化,目标盘暂存文件作为提交/恢复依据。
use super::{Journal, JournalStatus, Pending, Proof};
use super::ownership::{verified, verified_checked, owned, same, conflict};
use crate::organize::{self, Exec, Op, Plan};
use sha2::{Digest, Sha256};
use std::{fs, io::{self, Read, Write}, path::Path};

fn digest(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

#[cfg(test)]
mod performance_tests {
    use super::*;

    struct CrossVolume;
    impl CrossVolume {
        fn new() -> Self {
            FORCE_MOVE_COPY.set(true);
            Self
        }
    }
    impl Drop for CrossVolume {
        fn drop(&mut self) { FORCE_MOVE_COPY.set(false); }
    }

    #[test]
    fn same_volume_move_does_not_hash_and_other_modes_bound_content_reads() {
        for mode in [crate::placement::OrganizeMode::Move, crate::placement::OrganizeMode::Copy,
            crate::placement::OrganizeMode::Hardlink, crate::placement::OrganizeMode::Symlink] {
            let d = tempfile::tempdir().unwrap();
            let from = d.path().join("source.mp4");
            let root = d.path().join("library");
            let to = root.join("movie.mp4");
            let bytes = vec![42; 256 * 1024];
            fs::write(&from, &bytes).unwrap();
            let plan = Plan { ops: vec![mode.operation(from.clone(), to.clone())] };
            crate::append::hash_reads::take();
            let mut journal = Journal::new(&root);
            let result = journal.execute(&plan, &mut |_| unreachable!(), &|| false);
            assert!(result.error.is_none(), "{mode:?}: {:?}", result.error);
            let reads = crate::append::hash_reads::take();
            if cfg!(unix) && mode == crate::placement::OrganizeMode::Move {
                assert_eq!(reads, 0, "same-volume move must not read the video");
            } else {
                assert!(reads <= 3 * bytes.len() as u64, "{mode:?}: read {reads} bytes");
            }
            assert_eq!(fs::read(&to).unwrap(), bytes);
            let mut reloaded = Journal::load(&journal.path()).unwrap();
            assert!(reloaded.rollback().is_empty(), "{mode:?}");
            if cfg!(unix) && mode == crate::placement::OrganizeMode::Move {
                assert_eq!(crate::append::hash_reads::take(), 0, "same-volume undo must not read the video");
            }
            assert_eq!(fs::read(&from).unwrap(), bytes);
            assert!(!to.exists());
        }
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn published_symlink_and_anchor_share_the_link_even_when_the_source_is_offline() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("source.mp4");
        let root = tmp.path().join("library");
        let to = root.join("movie.mp4");
        fs::write(&from, b"video").unwrap();
        let op = crate::placement::OrganizeMode::Symlink.operation(from.clone(), to.clone());
        let mut journal = Journal::new(&root);
        let result = journal.execute(&Plan { ops: vec![op] }, &mut |_| unreachable!(), &|| false);
        assert!(result.error.is_none(), "{:?}", result.error);
        let source = from.canonicalize().unwrap();
        let anchor = &journal.proofs[&0].stage;
        assert!(to.is_symlink() && anchor.is_symlink());
        assert_eq!(to.canonicalize().unwrap(), source);
        assert_eq!(anchor.canonicalize().unwrap(), source);
        fs::remove_file(&from).unwrap();
        assert_eq!(fs::read_link(&to).unwrap(), fs::read_link(anchor).unwrap());
        assert!(crate::placement::link_points_to(&to, &source).unwrap());
        assert!(crate::placement::same_link(&to, anchor).unwrap());
        let mut reopened = Journal::load(&journal.path()).unwrap();
        assert_eq!(reopened.rollback(), Vec::<String>::new());
        assert!(!to.is_symlink() && !anchor.is_symlink());
    }

    #[test]
    fn copied_media_hashes_source_during_copy_without_a_second_source_pass() {
        let t=tempfile::tempdir().unwrap();
        let root=t.path().join("library");
        let from=t.path().join("video.mp4");
        let bytes=vec![31;4*1024*1024];
        fs::write(&from,&bytes).unwrap();
        let plan=Plan{ops:vec![crate::placement::OrganizeMode::Copy.operation(from.clone(),root.join("video.mp4"))]};
        crate::append::hash_reads::take();
        let mut journal=Journal::new(&root);
        assert!(journal.execute(&plan,&mut |_|unreachable!(),&||false).error.is_none());
        // Initial source proof + streaming copy proof + independent stage read.
        assert_eq!(crate::append::hash_reads::take(),3*bytes.len() as u64);
        assert_eq!(fs::read(root.join("video.mp4")).unwrap(),bytes);
        assert!(journal.rollback().is_empty());
        assert_eq!(fs::read(from).unwrap(),bytes);
    }

    #[test]
    fn cancel_during_source_read_keeps_source_and_never_publishes() {
        let _force_copy = CrossVolume::new();
        let t=tempfile::tempdir().unwrap();
        let root=t.path().join("library");
        let from=t.path().join("video.mp4");
        fs::write(&from,vec![31;4*1024*1024]).unwrap();
        let reads=std::cell::Cell::new(0);
        let cancel=|| {let n=reads.get();reads.set(n+1);n>=8};
        let mut journal=Journal::new(&root);
        let out=journal.execute(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:root.join("video.mp4")}]},&mut |_|unreachable!(),&cancel);
        assert_eq!(out.error.unwrap().kind(),io::ErrorKind::Interrupted);
        assert!(from.exists());assert!(!root.join("video.mp4").exists());
    }

    #[test]
    fn copy_cancel_after_intent_removes_only_its_partial_stage() {
        let t=tempfile::tempdir().unwrap();let root=t.path().join("lib");
        let from=t.path().join("video.mp4");fs::write(&from,vec![8;4*1024*1024]).unwrap();
        let plan=Plan{ops:vec![crate::placement::OrganizeMode::Copy.operation(from.clone(),root.join("video.mp4"))]};
        let copying=std::cell::Cell::new(false);let calls=std::cell::Cell::new(0);
        let cancel=|| {if !copying.get(){return false}let n=calls.get();calls.set(n+1);n>=8};
        let mut j=Journal::new(&root);
        let out=j.execute_observed(&plan,&mut |_|unreachable!(),&cancel,&mut |point|{if point==Checkpoint::Intent{copying.set(true)}Ok(())});
        assert_eq!(out.error.unwrap().kind(),io::ErrorKind::Interrupted);
        assert!(!root.join("video.mp4").exists());assert!(from.exists());
        assert!(!j.pending.as_ref().unwrap().proof.stage.exists());
        let mut saved=Journal::load(&j.path()).unwrap();saved.recover_pending().unwrap();
        assert!(saved.pending.is_none());assert!(from.exists());
    }

    #[test]
    fn retained_source_replacement_after_intent_is_never_authorized() {
        for mode in [crate::placement::OrganizeMode::Copy,crate::placement::OrganizeMode::Hardlink,crate::placement::OrganizeMode::Symlink] {
            let t=tempfile::tempdir().unwrap();let root=t.path().join("lib");let from=t.path().join("video.mp4");
            fs::write(&from,b"video").unwrap();
            let plan=Plan{ops:vec![mode.operation(from.clone(),root.join("video.mp4"))]};
            let mut j=Journal::new(&root);
            let out=j.execute_observed(&plan,&mut |_|unreachable!(),&||false,&mut |point|{
                if point==Checkpoint::Intent {fs::rename(&from,t.path().join("original.mp4"))?;fs::write(&from,b"video")?;}Ok(())
            });
            assert!(out.error.is_some(),"{mode:?}");assert!(!root.join("video.mp4").exists());assert_eq!(fs::read(from).unwrap(),b"video");
        }
    }

    #[test]
    #[ignore = "large media logical disk traffic measurement"]
    fn large_media_disk_traffic() {
        use std::io::Write;
        for mib in [64u64,256] {
            for (mode,passes) in [(crate::placement::OrganizeMode::Move,if cfg!(unix) {0} else {3}),(crate::placement::OrganizeMode::Copy,5),(crate::placement::OrganizeMode::Hardlink,4),(crate::placement::OrganizeMode::Symlink,4)] {
                let t=tempfile::tempdir().unwrap();let from=t.path().join("ABC-123.mp4");
                let mut f=fs::File::create(&from).unwrap();for _ in 0..mib*16 {f.write_all(&[11;65536]).unwrap();}f.sync_all().unwrap();drop(f);
                let code=crate::code::parse_code("ABC-123.mp4").unwrap();let root=t.path().join("lib");
                crate::append::hash_reads::take();crate::append::hash_reads::take_writes();
                let mut plan=crate::organize::plan_with(&from,&code,&crate::Metadata{code:code.id.clone(),..Default::default()},&root,"{code}",true,crate::organize::PlanOpts{mode,..Default::default()});
                let mut j=Journal::new(&root);crate::placement::bind_plan(&mut plan,&j).unwrap();
                assert!(crate::placement::execute(&mut j,&plan,&mut |_|unreachable!(),&||false).error.is_none());
                let read=crate::append::hash_reads::take();let expected=mib*1024*1024*passes;
                // Small NFO/sidecar stage checks add metadata bytes to the media traffic.
                assert!(read>=expected && read<expected+65536,"{mode:?}: {read} vs {expected}");
                let written=crate::append::hash_reads::take_writes();
                assert_eq!(written,if mode==crate::placement::OrganizeMode::Copy{mib*1024*1024}else{0});
                println!("disk mode={mode:?} size={mib}MiB read={read}B media-write={written}B");
                assert!(j.rollback().is_empty());
            }
        }
    }

    #[test]
    fn cross_volume_move_checks_copy_and_keeps_recoverable_boundaries() {
        let _force_copy = CrossVolume::new();
        for stop in [None,Some(Checkpoint::Intent),Some(Checkpoint::Staged),Some(Checkpoint::Published),Some(Checkpoint::SourceRemoved)] {
            let t=tempfile::tempdir().unwrap();let from=t.path().join("video.mp4");let root=t.path().join("lib");
            let bytes=vec![17;8*1024*1024];fs::write(&from,&bytes).unwrap();
            let to=root.join("video.mp4");let mut j=Journal::new(&root);
            crate::append::hash_reads::take();
            crate::append::hash_reads::take_writes();
            let out=j.execute_observed(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:to.clone()}]},&mut |_|unreachable!(),&||false,&mut |point|{
                if Some(point)==stop {Err(io::Error::other("simulated interruption"))}else{Ok(())}
            });
            assert_eq!(out.error.is_some(),stop.is_some());
            if stop.is_none() {
                assert_eq!(crate::append::hash_reads::take_writes(), bytes.len() as u64);
                assert_eq!(crate::append::hash_reads::take(), 4 * bytes.len() as u64);
            }
            if matches!(stop,Some(Checkpoint::Intent|Checkpoint::Staged|Checkpoint::Published)){assert_eq!(fs::read(&from).unwrap(),bytes);}
            let mut saved=Journal::load(&j.path()).unwrap();assert!(saved.rollback().is_empty(),"{stop:?}");
            assert_eq!(fs::read(from).unwrap(),bytes);assert!(!to.exists());
        }
    }

    #[test]
    fn dropout_during_initial_source_hash_never_recreates_library() {
        let _force_copy = CrossVolume::new();
        let t=tempfile::tempdir().unwrap();let root=t.path().join("lib");fs::create_dir(&root).unwrap();
        let from=t.path().join("video.mp4");fs::write(&from,vec![7;4*1024*1024]).unwrap();
        let mut j=Journal::new(&root);let polls=std::cell::Cell::new(0);
        let cancel=||{let n=polls.get();polls.set(n+1);if n==8{fs::rename(&root,t.path().join("detached")).unwrap();}false};
        let out=j.execute(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:root.join("video.mp4")}]},&mut |_|unreachable!(),&cancel);
        assert!(out.error.is_some());assert!(from.exists());assert!(!root.exists());
    }

    #[test]
    fn move_preserves_source_modified_at_each_commit_boundary() {
        for at in [Checkpoint::Intent, Checkpoint::Staged, Checkpoint::Published] {
            let d = tempfile::tempdir().unwrap();
            let from = d.path().join("source.mp4");
            let root = d.path().join("library");
            fs::write(&from, b"video").unwrap();
            let mut journal = Journal::new(&root);
            let result = journal.execute_observed(&Plan { ops: vec![Op::MoveFile { from: from.clone(), to: root.join("movie.mp4") }] },
                &mut |_| unreachable!(), &|| false, &mut |point| {
                    if point == at { fs::write(&from, b"other")?; }
                    Ok(())
                });
            assert!(result.error.is_some(), "{at:?}");
            assert_eq!(fs::read(&from).unwrap(), b"other");
            assert!(Journal::load(&journal.path()).unwrap().pending.is_some());
        }
    }

    #[test]
    fn move_never_deletes_a_same_content_replacement_source() {
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("source.mp4");
        let root = d.path().join("library");
        let to = root.join("movie.mp4");
        fs::write(&from, b"video").unwrap();
        let mut journal = Journal::new(&root);
        let result = journal.execute_observed(&Plan { ops: vec![Op::MoveFile { from: from.clone(), to: to.clone() }] },
            &mut |_| unreachable!(), &|| false, &mut |point| {
                if point == Checkpoint::Published {
                    fs::remove_file(&from)?;
                    fs::write(&from, b"video")?;
                }
                Ok(())
            });
        assert!(result.error.is_some());
        assert_eq!(fs::read(&from).unwrap(), b"video");
        assert_eq!(fs::read(&to).unwrap(), b"video");
        assert!(Journal::load(&journal.path()).unwrap().pending.is_some());
    }
}
#[cfg(test)]
thread_local! {static FORCE_MOVE_COPY: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};}
fn link_move_stage(from:&Path,stage:&Path)->io::Result<()> {
    #[cfg(test)] if FORCE_MOVE_COPY.get() {return Err(io::Error::new(io::ErrorKind::CrossesDevices,"test cross-volume boundary"))}
    fs::hard_link(from,stage)
}
#[cfg(test)]
thread_local! {static FORCE_PUBLISH_COPY: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};}
fn publish_link(from:&Path,to:&Path)->io::Result<()> {
    #[cfg(test)] if FORCE_PUBLISH_COPY.get(){return Err(io::Error::new(io::ErrorKind::Unsupported,"test SMB link"))}
    if crate::nas_ops::mapped_pair(from,to){return Err(io::Error::new(io::ErrorKind::Unsupported,"NAS sidecars use SMB exclusive copy publication"))}
    fs::hard_link(from,to)
}
fn nas_move(op:&Op)->bool {matches!(op,Op::MoveFile{from,to} if crate::nas_ops::mapped_pair(from,to))}
/// Only Unix currently establishes a same-volume move stamp. Other platforms
/// retain the streaming content proof before removal of the source.
#[cfg(unix)]
fn same_volume_move_stamp(from: &Path, to: &Path) -> Option<String> {
    #[cfg(test)]
    if FORCE_MOVE_COPY.get() || FORCE_PUBLISH_COPY.get() { return None; }
    use std::os::unix::fs::MetadataExt;
    if crate::nas_ops::mapped_pair(from, to) { return None; }
    let source = fs::symlink_metadata(from).ok()?;
    let target = std::path::absolute(to).ok()?;
    let parent = target.parent()?.ancestors().find_map(|p| match fs::metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        result => Some(result),
    })?.ok()?;
    if source.dev() != parent.dev() { return None; }
    super::ownership::move_stamp(&source).ok()
}

fn hash_move_source(from: &Path, cancel: &dyn Fn() -> bool) -> io::Result<String> {
    let size = fs::metadata(from).map(|m| m.len()).unwrap_or(0);
    if size >= 512 * 1024 * 1024 {
        log::info!(target: "kiroku::organize", "  校验 {}({:.1} GB),确认文件完整后再移动…", from.display(), size as f64 / 1e9);
    }
    crate::append::fingerprint_stream(from, cancel, &|_, _| {}, None)
}
fn within(root: &Path, target: &Path) -> io::Result<()> {
    crate::append::confined_path(root,target.parent().ok_or_else(||conflict(target))?)?;
    let root = root.canonicalize()?;
    let mut parent = target.parent().ok_or_else(|| conflict(target))?;
    while !organize::occupied(parent) { parent = parent.parent().ok_or_else(|| conflict(target))?; }
    if !parent.canonicalize()?.starts_with(root) { return Err(conflict(target)); }
    Ok(())
}
impl Proof {
    fn check_disposable_stage(&self) -> io::Result<()> {
        if let Some(expected) = &self.disposable_stage_identity {
            if crate::durable_fs::identity(&self.stage)? != *expected {
                return Err(conflict(&self.stage));
            }
        }
        Ok(())
    }

    fn release_staged_copy(&self, root: &Path, target: &Path, cancel: &dyn Fn() -> bool) -> io::Result<()> {
        if self.disposable_stage_identity.is_none() {
            return Ok(());
        }
        within(root, &self.stage)?;
        if self.published_identity.is_none()
            || !owned(target, self)
            || !verified_checked(target, self, cancel)?
            || !owned(target, self)
        {
            return Err(conflict(target));
        }
        if self.occupied(&self.stage)? {
            self.check_disposable_stage()?;
            fs::remove_file(&self.stage)?;
        }
        #[cfg(unix)]
        crate::durable_fs::sync_directory(self.stage.parent().expect("stage parent"))?;
        Ok(())
    }
}

fn compact(op: &Op) -> Op {
    let abs = |path: &std::path::PathBuf| std::path::absolute(path).unwrap_or_else(|_| path.clone());
    match op {
        Op::WriteFile { path, .. } => Op::WriteFile { path: abs(path), content: String::new() },
        Op::MoveFile { from, to } => Op::MoveFile { from: abs(from), to: abs(to) },
        Op::CopyFile{from,to,expected}=>Op::CopyFile{from:abs(from),to:abs(to),expected:expected.clone()},
        Op::HardlinkFile{from,to,expected}=>Op::HardlinkFile{from:abs(from),to:abs(to),expected:expected.clone()},
        Op::SymlinkFile{from,to,expected}=>Op::SymlinkFile{from:abs(from),to:abs(to),expected:expected.clone()},
        Op::Download { path, url, crop, stamp } => Op::Download { path: abs(path), url: url.clone(), crop: *crop, stamp: stamp.clone() },
    }
}

/// 操作的持久边界,可用于进度汇报或中止执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkpoint { Intent, Staged, Published, SourceRemoved, Committed }

impl Journal {
    pub(crate) fn validate_recorded_targets(&self) -> io::Result<()> {
        for op in &self.ops { within(&self.root, op.target())?; }
        Ok(())
    }

    pub fn execute(&mut self, plan: &Plan, fetch: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>, cancel: &dyn Fn() -> bool) -> Exec {
        self.execute_observed(plan, fetch, cancel, &mut |_| Ok(()))
    }

    pub fn execute_observed(&mut self, plan: &Plan, fetch: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>, cancel: &dyn Fn() -> bool,
        checkpoint: &mut dyn FnMut(Checkpoint) -> io::Result<()>) -> Exec {
        self.execute_images_observed(plan, &mut |url| fetch(url).map(crate::artwork::ImageInput::Unchecked), cancel, checkpoint)
    }

    pub(crate) fn execute_images_observed(&mut self, plan: &Plan, fetch: &mut dyn FnMut(&str) -> io::Result<crate::artwork::ImageInput>, cancel: &dyn Fn() -> bool,
        checkpoint: &mut dyn FnMut(Checkpoint) -> io::Result<()>) -> Exec {
        let mut out = Exec::default();
        if let Err(error) = crate::nas_ops::ensure_writes_allowed() { out.error = Some(error); return out; }
        if cancel() { return out; }
        if let Err(e) = organize::preflight(&plan.ops) {
            log::error!(target: "kiroku::organize", "  目标已被占用,本项不执行: {e}");
            out.error = Some(e); return out;
        }
        self.status = JournalStatus::Partial;
        if self.pending.is_some() { out.error = Some(io::Error::other("批次有待恢复操作,请先检查历史")); return out; }
        // ADR-0006 修订:项目开始(状态、影片记录)和每个操作的提交都不单独同步,
        // 随下一个操作的意图帧原子写入;没有下一个意图时在返回前补写。
        let mut unsynced = true;
        'run: {
            // 原先由开始记录顺带创建库目录;库身份检查需要它已存在(只建目录,不同步)
            if let Err(e) = self.prepare_storage_directory() { out.error = Some(io::Error::other(format!("保存整理日志失败: {e}"))); break 'run; }
            for op in &plan.ops {
                if let Err(e) = within(&self.root, op.target()) { out.error = Some(e); break 'run; }
            }
            let identity=match same_file::Handle::from_path(&self.root){Ok(id)=>id,Err(e)=>{out.error=Some(e);break 'run;}};
            let root=self.root.clone();
            let verify_root=||->io::Result<()> {if same_file::Handle::from_path(&root)?!=identity{return Err(io::Error::other("库目录身份已变化，已停止整理"))}Ok(())};
            let mut checked_checkpoint=|point|->io::Result<()> {verify_root()?;checkpoint(point)?;verify_root()};
            for op in &plan.ops {
                if cancel() { break; }
                match self.commit_op(op, fetch, cancel, &verify_root, &mut checked_checkpoint, &mut unsynced) {
                    Ok(()) => {
                        log::info!(target: "kiroku::organize", "  {}", op.describe());
                        out.done.push(op.clone())
                    }
                    Err(e) if matches!(op, Op::Download { .. }) && self.pending.is_none() && e.kind() != io::ErrorKind::AlreadyExists => {
                        log::warn!(target: "kiroku::organize", "  跳过图片 {}: {e}", op.target().display());
                        out.warnings.push(format!("图片 {}: {e}",op.target().display()))
                    }
                    Err(e) => {
                        log::error!(target: "kiroku::organize", "  失败:{}: {e}", op.describe());
                        out.error = Some(e); break;
                    }
                }
            }
        }
        // 结束前把延后的提交落盘;调用方据此报告完成。日志还没写过说明没有任何媒体改动,
        // 不补写(否则会在库掉线后重建库目录)
        if unsynced && self.storage_initialized() {
            if let Err(e) = self.persist_progress() {
                log::error!(target: "kiroku::organize", "  保存整理日志失败: {e}");
                if out.error.is_none() { out.error = Some(io::Error::other(format!("保存整理日志失败: {e}"))); }
            }
        }
        out
    }

    /// `unsynced`:内存里有尚未落盘的变化(项目开始或上一个提交)。意图帧把它们一起写入;
    /// 本操作的提交只改内存并置位,由下一个意图帧或调用方结束时落盘。
    fn commit_op(&mut self, op: &Op, fetch: &mut dyn FnMut(&str) -> io::Result<crate::artwork::ImageInput>, cancel: &dyn Fn()->bool, verify_root: &dyn Fn()->io::Result<()>, checkpoint: &mut dyn FnMut(Checkpoint) -> io::Result<()>, unsynced: &mut bool) -> io::Result<()> {
        if let Op::SymlinkFile{from,to,..}=op {
            #[cfg(not(any(unix, windows)))] return Err(io::Error::other("此平台无法安全验证软链接所有权，请选择复制或硬链接"));
            if !crate::placement::valid_media(from)||!crate::placement::valid_media(to)||from.components().any(|c|c.as_os_str()==".kiroku") {return Err(io::Error::other("软链接只允许普通视频或字幕来源"))}
        }
        let fetched = match op { Op::Download { url, .. } => Some(fetch(url)?), _ => None };
        let bytes = match op {
            Op::MoveFile { .. } | Op::CopyFile { .. } | Op::HardlinkFile { .. } | Op::SymlinkFile { .. } => None,
            Op::WriteFile { content, .. } => Some(std::borrow::Cow::Borrowed(content.as_bytes())),
            Op::Download { crop, stamp, .. } => {
                let input = fetched.as_ref().unwrap();
                let b = input.bytes();
                Some(if input.crop_is_noop(*crop) && stamp.is_none() {
                    if !input.validated() {
                        #[cfg(test)] crate::artwork::decode_metrics::record();
                        image::load_from_memory(b).map_err(io::Error::other)?;
                    }
                    std::borrow::Cow::Borrowed(b)
                } else { organize::process_image_shared(b, *crop, stamp.as_ref())? })
            }
        };
        let move_stamp: Option<String> = match op {
            #[cfg(unix)]
            Op::MoveFile { from, to } => same_volume_move_stamp(from, to),
            _ => None,
        };
        let source_proof = match op {
            Op::MoveFile { from, .. } if move_stamp.is_none() => Some(hash_move_source(from, cancel)?),
            Op::MoveFile { .. } => None,
            _ => op.source().map(|path| crate::append::fingerprint_stream(path, cancel, &|_, _| {}, None)).transpose()?,
        };
        match op {Op::CopyFile{from,expected,..}|Op::HardlinkFile{from,expected,..}|Op::SymlinkFile{from,expected,..}=>{if expected.as_ref()!=source_proof.as_ref(){return Err(conflict(from))}},_=>{}}
        // fingerprint contains identity plus the SHA-256 of exactly this read.
        // Reuse only within this operation; never cache across files or jobs.
        let expected = match &source_proof {
            Some(proof) => proof.rsplit(':').next().expect("source fingerprint digest").to_owned(),
            None => bytes.as_ref().map_or_else(String::new, |bytes| digest(bytes)),
        };
        let target = op.target();
        let parent = target.parent().ok_or_else(|| io::Error::other("目标缺少父目录"))?;
        let mut proof = Proof { stage: std::path::absolute(parent.join(super::anchor_name(&self.id, self.ops.len())))?, digest: expected, link: if matches!(op,Op::SymlinkFile{..}){Some(op.source().unwrap().canonicalize()?)}else{None}, source_proof, published_identity: None, move_stamp, disposable_stage_identity: None };
        if op.retained(){self.version=4;}
        self.pending = Some(Pending { op: compact(op), proof: proof.clone() });
        verify_root()?; self.persist_progress()?; *unsynced = false; checkpoint(Checkpoint::Intent)?;
        fs::create_dir_all(parent)?;
        let remote_move=nas_move(op);
        let mut copied_proof=None;
        match op {
            Op::MoveFile { from, .. } => {
                if let Some(result)=crate::nas_ops::link(from,&proof.stage,cancel){result?;}
                else if let Err(error) = link_move_stage(from, &proof.stage) {
                    if proof.move_stamp.is_some() {
                        if error.kind() != io::ErrorKind::CrossesDevices && !crate::durable_fs::unsupported_link(&error) {
                            return Err(error);
                        }
                        if !verified_checked(from, &proof, cancel)? { return Err(conflict(from)); }
                        let fingerprint = hash_move_source(from, cancel)?;
                        if !verified_checked(from, &proof, cancel)? { return Err(conflict(from)); }
                        proof.digest = fingerprint.rsplit(':').next().expect("source fingerprint digest").to_owned();
                        proof.source_proof = Some(fingerprint);
                        proof.move_stamp = None;
                        self.pending = Some(Pending { op: compact(op), proof: proof.clone() });
                        verify_root()?;
                        self.persist_progress()?;
                    }
                    copied_proof=Some(organize::copy_proven(from,&proof.stage,cancel)?);
                }
            }
            Op::CopyFile { from,.. } => {copied_proof=Some(organize::copy_proven(from,&proof.stage,cancel)?);},
            Op::HardlinkFile { from,.. } => fs::hard_link(from,&proof.stage).map_err(|e|io::Error::new(e.kind(),format!("硬链接要求同卷，不能降级；可重新选择复制：{e}")))?,
            Op::SymlinkFile { .. } => crate::placement::symlink(proof.link.as_ref().unwrap(),&proof.stage)?,
            _ => {
                let mut stage = fs::OpenOptions::new().write(true).create_new(true).open(&proof.stage)?;
                stage.write_all(bytes.as_ref().unwrap())?; stage.sync_all()?;
            }
        }
        let linked_stage_verified = if let Op::HardlinkFile {from,..}=op {
            // One read verifies both names only after proving they own the same inode.
            let current=crate::append::fingerprint_stream(&proof.stage,cancel,&|_,_|{},None)?;
            if !same(from,&proof.stage) || proof.source_proof.as_ref()!=Some(&current) {return Err(conflict(from))}
            true
        } else {false};
        if let Some(copied)=copied_proof {
            if proof.source_proof.as_ref()!=Some(&copied) {return Err(conflict(op.source().unwrap()))}
        } else if op.retained() && !linked_stage_verified { let from=op.source().unwrap(); if proof.source_proof.as_ref()!=Some(&crate::append::fingerprint_stream(from,cancel,&|_,_|{},None)?){return Err(conflict(from))} }
        if !linked_stage_verified && !verified_checked(&proof.stage, &proof, cancel)? { return Err(conflict(&proof.stage)); }
        if proof.link.is_none() && !remote_move {crate::durable_fs::sync_file(&proof.stage)?;}
        checkpoint(Checkpoint::Staged)?;
        crate::append::check_stopped(cancel)?;
        // NAS anchors are never opened over SMB. Publish video by atomic no-replace
        // rename so the SMB client observes one live video name, not hardlink aliases.
        if remote_move {
            let from=op.source().unwrap();
            if proof.source_proof.as_ref()!=Some(&crate::append::fingerprint_stream(from,cancel,&|_,_|{},None)?) {return Err(conflict(from))}
            crate::nas_ops::rename(from,target,&proof.stage,cancel).expect("mapped move")?;
        } else {match publish_link(&proof.stage, target) {
            Ok(()) => {},
            Err(e) if proof.move_stamp.is_none() && proof.link.is_none() && crate::durable_fs::unsupported_link(&e) => {
                // SMB has no link or exclusive rename. Claim a new file, persist its
                // birth identity before writing, and never delete the source until verified.
                proof.disposable_stage_identity = Some(crate::durable_fs::identity(&proof.stage)?);
                let mut output=fs::OpenOptions::new().write(true).create_new(true).open(target)?;
                proof.published_identity=Some(crate::durable_fs::identity_file(&output)?);
                self.pending=Some(Pending{op:compact(op),proof:proof.clone()});
                self.persist_progress()?;
                let mut input=fs::File::open(&proof.stage)?;
                let mut buf=[0;65536];
                loop {crate::append::check_stopped(cancel)?;let n=input.read(&mut buf)?;if n==0{break}output.write_all(&buf[..n])?;}
                output.set_permissions(input.metadata()?.permissions())?;
                output.sync_all()?;
                if !owned(target,&proof) || !verified_checked(target,&proof,cancel)? {return Err(conflict(target))}
            },
            Err(e) => return Err(e),
        }}
        // Publishing a link is only successful if both names address the same
        // link entry. Do not accept a filesystem that linked the source instead.
        if proof.link.is_some() && (!owned(target, &proof) || !verified(target, &proof)?) {
            return Err(conflict(target));
        }
        #[cfg(unix)] crate::durable_fs::sync_directory(parent)?;
        checkpoint(Checkpoint::Published)?;
        crate::append::check_stopped(cancel)?;
        if let Op::MoveFile { from, .. } = op {if !remote_move {
            if proof.published_identity.is_some() && (!owned(target,&proof) || !verified_checked(target,&proof,cancel)?) {return Err(conflict(target))}
            // Check both inode identity and content at the deletion boundary.
            // A same-byte replacement belongs to the user and must be preserved.
            let unchanged = if proof.move_stamp.is_some() {
                verified_checked(from, &proof, cancel)? && owned(target, &proof)
                    && verified_checked(target, &proof, cancel)?
            } else {
                proof.source_proof.as_ref() == Some(&crate::append::fingerprint_stream(from, cancel, &|_, _| {}, None)?)
            };
            if !unchanged { return Err(conflict(from)); }
            fs::remove_file(from)?;
            #[cfg(unix)] if let Some(dir) = from.parent() { crate::durable_fs::sync_directory(dir)?; }
        }}
        checkpoint(Checkpoint::SourceRemoved)?;
        proof.release_staged_copy(&self.root, target, cancel)?;
        let index = self.ops.len();
        self.push_ops([op.clone()]); self.proofs.insert(index, proof); self.pending = None;
        // 崩溃时提交未落盘:日志里本操作仍是 pending,recover_pending 按暂存证明补记,与原来提交前崩溃相同
        *unsynced = true;
        verify_root()?; checkpoint(Checkpoint::Committed)
    }

    /// 重启后只依据暂存文件身份及摘要判断提交结果,不凭目标存在猜测归属。
    pub fn recover_pending(&mut self) -> io::Result<()> {
        crate::nas_ops::ensure_writes_allowed()?;
        self.check_storage()?;
        let Some(p) = self.pending.clone() else { return Ok(()) };
        let target = p.op.target();

        within(&self.root, target)?;
        within(&self.root, &p.proof.stage)?;
        if p.proof.disposable_stage_identity.is_some() && p.proof.occupied(target)? {
            p.proof.release_staged_copy(&self.root, target, &|| false)?;
            let i = self.ops.len();
            self.push_ops([p.op]);
            self.proofs.insert(i, p.proof);
            self.pending = None;
            self.persist_progress()?;
            return Ok(());
        }
        if p.proof.occupied(&p.proof.stage)? {
            if !verified(&p.proof.stage, &p.proof)? { return Err(conflict(&p.proof.stage)); }
            if p.proof.occupied(target)? {
                if !owned(target, &p.proof) || !verified(target, &p.proof)? { return Err(conflict(target)); }
                let i = self.ops.len(); self.push_ops([p.op]); self.proofs.insert(i, p.proof); self.pending = None; self.persist_progress()?;
                return Ok(());
            }
            if let Op::MoveFile { from, .. } = &p.op {
                if !verified(from, &p.proof)? { return Err(conflict(from)); }
            }
            p.proof.check_disposable_stage()?;
            p.proof.remove(&p.proof.stage, p.op.source().unwrap_or(&p.proof.stage))?;
        } else {
            if p.proof.occupied(target)? { return Err(conflict(target)); }
            if let Op::MoveFile { from, .. } = &p.op { if !verified(from, &p.proof)? { return Err(conflict(from)); } }
        }
        self.pending = None; self.persist_progress()?; Ok(())
    }

    pub(super) fn undo_recorded(&self, i: usize) -> Vec<String> {
        let op = &self.ops[i];
        let Some(proof) = self.proofs.get(&i) else {
            if matches!(op, Op::Download { .. }) {
                if let Err(error) = self.ensure_original_unreferenced(op.target()) { return vec![error.to_string()]; }
            }
            return organize::rollback(&self.ops[i..=i], Some(&self.root))
        };
        let remote=proof.remote_for(op.target());
        let undo = (|| -> io::Result<()> {
            within(&self.root, op.target())?;
            within(&self.root, &proof.stage)?;
            if proof.disposable_stage_identity.is_none() && !verified(&proof.stage, proof)? {
                return Err(conflict(&proof.stage));
            }
            let target = op.target();
            if proof.occupied(target)? {
                if !owned(target, proof) || !verified(target, proof)? { return Err(conflict(target)); }
                if let Op::MoveFile { from, .. } = op {
                    if proof.occupied(from)? {
                        // 发布完成但尚未删源时中断:保留内容一致的原文件。
                        if !verified(from, proof)? { return Err(conflict(from)); }
                        proof.remove(target, &proof.stage)?;
                        return Ok(());
                    }
                }
                if matches!(op, Op::Download { .. }) { self.ensure_original_unreferenced(target)?; }
                if op.retained(){
                    let side=target.parent().ok_or_else(||conflict(target))?.join(crate::organize::SIDECAR);
                    if organize::occupied(&side){
                        crate::append::confined_path(&self.root,&side)?;
                        let metadata=crate::append::read_meta(side.parent().unwrap())?;
                        if metadata.placements.iter().any(|p|p.anchor.as_ref()==Some(&proof.stage)){
                            return Err(io::Error::other("较新或未恢复的 sidecar 仍引用本次媒体，已保留目标"));
                        }
                    }
                    proof.remove(target, &proof.stage)?;return Ok(())
                }
                if remote && matches!(op,Op::MoveFile{..}) {
                    let from=op.source().unwrap();
                    if let Some(parent)=from.parent(){fs::create_dir_all(parent)?;}
                    proof.restore_move(target,from)?;
                    return Ok(());
                }
                if remote {proof.remove(target,&proof.stage)?;return Ok(());}
                let errors = organize::rollback(&self.ops[i..=i], Some(&self.root));
                if !errors.is_empty() { return Err(io::Error::other(errors.join("; "))); }
            } else if let Op::MoveFile { from, .. } = op {
                let same_source=proof.same_anchor(from)?;
                if !same_source || !verified(from, proof)? { return Err(conflict(from)); }
            }
            // 暂存文件在成功进度持久化之前保留,保证撤销自身也可重试。
            Ok(())
        })();
        undo.err().map(|e| vec![e.to_string()]).unwrap_or_default()
    }
}

#[cfg(test)]
mod smb_publication_tests {
 use super::*;
 struct CopyMode;
 impl CopyMode {fn new()->Self{FORCE_PUBLISH_COPY.set(true);Self}}
 impl Drop for CopyMode {fn drop(&mut self){FORCE_PUBLISH_COPY.set(false)}}
 #[test]
 fn copied_sidecar_preserves_original_reference_undo_guards(){
  let _mode=CopyMode::new();let d=tempfile::tempdir().unwrap();let root=d.path().canonicalize().unwrap();
  let side=root.join(crate::organize::SIDECAR);let original=root.join(".kiroku-original-fixture.png");
  let content=serde_json::json!({"artwork":{"original":".kiroku-original-fixture.png"}}).to_string();
  let mut bytes=std::io::Cursor::new(vec![]);image::DynamicImage::new_rgb8(4,6).write_to(&mut bytes,image::ImageFormat::Png).unwrap();let bytes=bytes.into_inner();
  let mut j=Journal::new(&root);let out=j.execute(&Plan{ops:vec![Op::WriteFile{path:side.clone(),content},Op::Download{path:original.clone(),url:"fixture".into(),crop:None,stamp:None}]},&mut |_|Ok(bytes.clone()),&||false);
  assert!(out.error.is_none());assert!(j.proofs[&0].published_identity.is_some());
  let mut loaded=Journal::load(&j.path()).unwrap();let errors=loaded.rollback();assert!(errors.is_empty(),"{errors:?}");assert!(!side.exists());assert!(!original.exists());
 }
 #[test]
 fn exclusive_copy_survives_reload_and_undo(){
  let _mode=CopyMode::new();let d=tempfile::tempdir().unwrap();let from=d.path().join("source");let root=d.path().join("lib");let to=root.join("target");fs::write(&from,b"video").unwrap();
  let mut j=Journal::new(&root);
  assert!(j.execute(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:to.clone()}]},&mut |_|unreachable!(),&||false).error.is_none());
  assert!(j.proofs[&0].published_identity.is_some());
  assert!(!j.proofs[&0].stage.exists(), "committed SMB copy still retains its staging bytes");
  let mut saved=Journal::load(&j.path()).unwrap();assert!(saved.rollback().is_empty());assert_eq!(fs::read(from).unwrap(),b"video");assert!(!to.exists());
 }
 #[test]
 fn recovery_after_staging_copy_was_removed_keeps_undo_available() {
    let _mode = CopyMode::new();
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.mp4");
    let root = temp.path().join("library");
    let target = root.join("movie.mp4");
    fs::write(&source, b"video").unwrap();
    let mut journal = Journal::new(&root);
    let journal_path = journal.path();
    let mut on_disk_intent = Vec::new();
    let plan = Plan { ops: vec![Op::MoveFile { from: source.clone(), to: target.clone() }] };
    let out = journal.execute_observed(&plan, &mut |_| unreachable!(), &|| false, &mut |point| {
        if point == Checkpoint::SourceRemoved {
            on_disk_intent = fs::read(&journal_path)?;
        }
        Ok(())
    });
    assert!(out.error.is_none(), "{:?}", out.error);
    assert!(!source.exists());
    assert!(!journal.proofs[&0].stage.exists());

    // Simulate loss of the final progress write after deletion was synced.
    fs::write(&journal_path, on_disk_intent).unwrap();
    let mut recovered = Journal::load(&journal_path).unwrap();
    assert!(recovered.pending.is_some());
    recovered.recover_pending().unwrap();
    let errors = recovered.rollback();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(fs::read(source).unwrap(), b"video");
    assert!(!target.exists());
 }
 #[test]
 fn cancelled_publication_keeps_source_and_reports_partial_target(){
  let _mode=CopyMode::new();let d=tempfile::tempdir().unwrap();let from=d.path().join("source");let root=d.path().join("lib");let to=root.join("target");let bytes=vec![7;131072];fs::write(&from,&bytes).unwrap();
  let mut j=Journal::new(&root);
  let cancel=||fs::metadata(&to).is_ok_and(|m|m.len()>=65536);
  let out=j.execute(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:to.clone()}]},&mut |_|unreachable!(),&cancel);
  assert_eq!(out.error.unwrap().kind(),io::ErrorKind::Interrupted);
  assert_eq!(fs::read(&from).unwrap(),bytes);
  let mut saved=Journal::load(&j.path()).unwrap();assert!(saved.recover_pending().is_err());
  assert!(from.exists());assert!(to.exists()); // Never silently delete a partial or externally changed target.
 }
 #[test]
 fn target_race_is_never_overwritten(){
  let _mode=CopyMode::new();let d=tempfile::tempdir().unwrap();let from=d.path().join("source");let root=d.path().join("lib");let to=root.join("target");fs::write(&from,b"video").unwrap();
  let mut j=Journal::new(&root);
  let out=j.execute_observed(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:to.clone()}]},&mut |_|unreachable!(),&||false,&mut |p|{if p==Checkpoint::Staged{fs::write(&to,b"external")?}Ok(())});
  assert!(out.error.is_some());assert_eq!(fs::read(from).unwrap(),b"video");assert_eq!(fs::read(to).unwrap(),b"external");
 }
 #[test]
 fn published_copy_recovers_but_replaced_target_is_preserved(){
  for replace in [false,true]{
   let _mode=CopyMode::new();let d=tempfile::tempdir().unwrap();let from=d.path().join("source");let root=d.path().join("lib");let to=root.join("target");fs::write(&from,b"video").unwrap();let mut j=Journal::new(&root);
   let out=j.execute_observed(&Plan{ops:vec![Op::MoveFile{from:from.clone(),to:to.clone()}]},&mut |_|unreachable!(),&||false,&mut |p|{if p==Checkpoint::Published{return Err(io::Error::other("test interruption"))}Ok(())});assert!(out.error.is_some());
   if replace{fs::rename(&to,root.join("old-target")).unwrap();fs::write(&to,b"video").unwrap();}
   let mut saved=Journal::load(&j.path()).unwrap();
   if replace{assert!(saved.recover_pending().is_err());assert!(to.exists());}else{saved.recover_pending().unwrap();assert!(saved.rollback().is_empty());assert!(!to.exists());}
   assert_eq!(fs::read(from).unwrap(),b"video");
  }
 }
}
