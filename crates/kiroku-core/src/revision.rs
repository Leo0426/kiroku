//! In-place metadata revisions; previews bind disk bytes, library and code. Never touches video.
mod plex_poster;
use crate::{
    directory_identity::DirectoryIdentity,
    journal::{
        replacement::{current, digest, read, within},
        Journal, JournalItem, ReplacementInput,
    },
    organize::SIDECAR,
    Metadata,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};
pub const EDITABLE_FIELDS: &[&str] = &[
    "title",
    "plot",
    "actors",
    "tags",
    "studio",
    "publisher",
    "series",
    "release_date",
    "runtime_min",
    "directors",
];
#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub field: String,
    pub before: Value,
    pub after: Value,
}
/// Both files guard the preview, even when the operation should write only one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetadataWrites {
    Both,
    Sidecar,
    Nfo,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    #[serde(skip)]
    actor_cache: Option<crate::actor_hosting::CachePlan>,
    pub root: PathBuf,
    pub dir: PathBuf,
    #[serde(rename = "nfoPath")]
    pub nfo_path: PathBuf,
    pub code: String,
    pub before: Metadata,
    pub after: Metadata,
    pub changes: Vec<Change>,
    pub warnings: Vec<String>,
    /// A bounded JPEG of the poster planned for a manual version edit.
    #[serde(rename = "posterPreview", skip_serializing_if = "Option::is_none")]
    pub poster_preview: Option<Vec<u8>>,
    #[serde(skip)]
    inputs: Vec<ReplacementInput>,
    #[serde(skip)]
    writes: MetadataWrites,
    #[serde(skip)]
    media_guards: Vec<(PathBuf,String)>,
    #[serde(skip)]
    root_guard: Arc<DirectoryIdentity>,
    #[serde(skip)]
    dir_guard: Arc<DirectoryIdentity>,
}
pub struct Outcome {
    pub journal: Journal,
    pub error: Option<String>,
}

fn load(
    root: &Path,
    dir: &Path,
    code: &str,
) -> io::Result<(Metadata, Value, PathBuf, Option<Vec<u8>>, Option<Vec<u8>>)> {
    within(root, &dir.join(SIDECAR))?;
    let mut nfos = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    nfos.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("nfo")));
    if nfos.len() > 1 {
        return Err(io::Error::other(
            "影片目录存在多个 NFO，请先明确保留一个再编辑",
        ));
    }
    let side = read(&dir.join(SIDECAR))?;
    let nfo = match nfos.pop() {
        Some(path) => path,
        None => match &side {
            Some(bytes) => crate::assets::Paths::for_movie(dir, &serde_json::from_slice::<Metadata>(bytes)?)?.nfo,
            None => dir.join("movie.nfo"),
        },
    };
    within(root, &nfo)?;
    let nfo_bytes = read(&nfo)?;
    let (meta, raw) = if let Some(bytes) = &side {
        let raw: Value = serde_json::from_slice(bytes)?;
        let meta: Metadata = serde_json::from_value(raw.clone())?;
        (meta, raw)
    } else {
        let text = nfo_bytes
            .as_ref()
            .and_then(|b| std::str::from_utf8(b).ok())
            .ok_or_else(|| io::Error::other("无法读取磁盘元数据"))?;
        let mut meta = crate::nfo_read::parse_nfo(text, code)
            .ok_or_else(|| io::Error::other("无法解析 NFO"))?;
        crate::assets::infer_from_nfo(&mut meta, &nfo);
        let raw = serde_json::to_value(&meta)?;
        (meta, raw)
    };
    if meta.code != code {
        return Err(io::Error::other("磁盘番号已变化，请重建索引"));
    }
    Ok((meta, raw, nfo, side, nfo_bytes))
}
/// Capture authoritative disk metadata and all digests before an asynchronous update.
pub fn capture(root: &Path, dir: &Path, code: &str) -> io::Result<Preview> {
    let root = root.canonicalize()?;
    let dir = dir.canonicalize()?;
    let (before, _, _, _, _) = load(&root, &dir, code)?;
    let preview = prepare(&root, &dir, code, before.clone())?;
    if preview.before != before {
        return Err(io::Error::other("捕获期间磁盘内容变化，请重试"));
    }
    Ok(preview)
}
/// Validate a manual field patch and lock just the changed values, without disk I/O.
pub(crate) fn edit_fields(before: &Metadata, patch: Value, library_edit: bool) -> io::Result<Metadata> {
    let patch = patch
        .as_object()
        .ok_or_else(|| io::Error::other("编辑内容必须是字段对象"))?;
    let mut value = serde_json::to_value(before)?;
    for (field, v) in patch {
        let allowed = EDITABLE_FIELDS.contains(&field.as_str())
            || (library_edit && matches!(field.as_str(), "artwork_phase" | "personal"));
        if !allowed {
            return Err(io::Error::other(format!("不可人工编辑字段: {field}")));
        }
        value[field] = v.clone();
    }
    let mut after: Metadata = serde_json::from_value(value)?;
    // Session-only companions and warnings have no JSON representation.
    after.import_local = before.import_local.clone();
    after.scrape_notes = before.scrape_notes.clone();
    if patch.contains_key("actors") {
        let existing: std::collections::HashSet<_> = before.fields.actors.iter()
            .filter_map(|actor| actor.thumb.as_deref())
            .collect();
        for url in after.fields.actors.iter().filter_map(|actor| actor.thumb.as_deref()) {
            if !existing.contains(url) {
                crate::actor_image::validate_url(url)?;
            }
        }
    }
    if patch.contains_key("artwork_phase") {
        let phase = after.artwork_phase.as_ref().ok_or_else(|| io::Error::other("版本标记不能为空"))?;
        if phase.definition.as_deref().is_some_and(|d| !["8K", "4K", "1440p", "1080p", "720p", "480p", "HD", "SD"].contains(&d)) {
            return Err(io::Error::other("无效清晰度标记"));
        }
        if let Some(artwork) = &mut after.artwork { artwork.phase = phase.clone(); }
        if after.artwork_phase != before.artwork_phase {
            after.provenance.insert("artwork_phase".into(), "manual".into());
        }
    }
    let old = serde_json::to_value(before)?;
    let new = serde_json::to_value(&after)?;
    for field in EDITABLE_FIELDS {
        if old[field] != new[field] {
            after.name_projection.remove(*field);
            after.locked_fields.insert((*field).into());
            after.provenance.insert((*field).into(), "manual".into());
        }
    }
    Ok(after)
}

pub fn preview(root: &Path, dir: &Path, code: &str, patch: Value) -> io::Result<Preview> {
    let root = root.canonicalize()?;
    let dir = dir.canonicalize()?;
    let (before, _, _, _, _) = load(&root, &dir, code)?;
    let after = edit_fields(&before, patch, true)?;
    let prepared = prepare(&root, &dir, code, after)?;
    if prepared.before != before {
        return Err(io::Error::other("预览期间磁盘内容变化，请重试"));
    }
    Ok(prepared)
}
/// Shared entry for explicit rescrape/lock/crop updates. Unknown sidecar keys are retained.
/// Additional artwork replacements may be attached with `with_file`, with expected digest checks.
pub fn prepare(root: &Path, dir: &Path, code: &str, after: Metadata) -> io::Result<Preview> {
    let root = root.canonicalize()?;
    let dir = dir.canonicalize()?;
    let root_guard = Arc::new(DirectoryIdentity::capture(&root)?);
    let dir_guard = Arc::new(DirectoryIdentity::capture(&dir)?);
    let (before, mut raw, nfo, side, nfo_bytes) = load(&root, &dir, code)?;
    if after.code != code
        || after
            .locked_fields
            .iter()
            .any(|f| !crate::aggregate::FIELDS.contains(&f.as_str()))
    {
        return Err(io::Error::other("无效番号或锁定字段"));
    }
    let new = serde_json::to_value(&after)?;
    let projected_old=serde_json::to_value(crate::localization::project(&before,&before.nfo_language).metadata)?;
    let projected_new=serde_json::to_value(crate::localization::project(&after,&after.nfo_language).metadata)?;
    let mut changes:Vec<Change> = crate::aggregate::FIELDS
        .iter()
        .filter(|f| projected_old[**f] != projected_new[**f])
        .map(|f| Change {
            field: (*f).into(),
            before: projected_old[*f].clone(),
            after: projected_new[*f].clone(),
        })
        .collect();
    if before.artwork_phase != after.artwork_phase {
        changes.push(Change { field: "artwork_phase".into(), before: serde_json::to_value(&before.artwork_phase)?, after: serde_json::to_value(&after.artwork_phase)? });
    }
    if before.hosted_actor_images != after.hosted_actor_images {
        changes.push(Change { field: "hosted_actor_images".into(), before: serde_json::to_value(&before.hosted_actor_images)?, after: serde_json::to_value(&after.hosted_actor_images)? });
    }
    let media_changed = before.media_info != after.media_info;
    if media_changed {
        changes.push(Change {
            field: "media_info".into(),
            before: before.media_info.len().into(),
            after: after.media_info.len().into(),
        });
    }
    let personal_changed = before.personal != after.personal;
    if personal_changed {
        after.personal.validate()?;
        changes.push(Change {
            field: "personal".into(),
            before: serde_json::to_value(&before.personal)?,
            after: serde_json::to_value(&after.personal)?,
        });
    }
    let mut writes = MetadataWrites::Both;
    if media_changed || personal_changed {
        let mut expected = before.clone();
        expected.media_info.clone_from(&after.media_info);
        expected.personal.clone_from(&after.personal);
        if expected == after {
            writes = MetadataWrites::Sidecar;
        }
    }
    if before.favorite != after.favorite {
        changes.push(Change { field: "favorite".into(), before: before.favorite.into(), after: after.favorite.into() });
    }
    let media_guards=if before.placements!=after.placements {changes.push(Change{field:"placements".into(),before:serde_json::to_value(&before.placements)?,after:serde_json::to_value(&after.placements)?});after.placements.iter().filter(|p|p.mode==crate::placement::OrganizeMode::Symlink).map(|p|(p.source.clone(),p.source_proof.clone())).collect()}else{vec![]};
    // Drop a formerly serialized optional field when the new value omits it.
    // Unknown keys belonging to other applications stay in the original JSON object.
    if let Some(object) = raw.as_object_mut() {
        for key in serde_json::to_value(&before)?.as_object().expect("metadata object").keys() {
            if new.get(key).is_none() { object.remove(key); }
        }
    }
    for (k, v) in new.as_object().expect("metadata object") {
        raw[k] = v.clone();
    }
    let inputs = vec![
        ReplacementInput {
            path: nfo.clone(),
            expected: nfo_bytes.as_ref().map(|b| digest(b)),
            // Keep the NFO digest as a stale-preview guard even for a sidecar-only edit.
            bytes: match &nfo_bytes {
                _ if writes == MetadataWrites::Sidecar => nfo_bytes.clone().unwrap_or_default(),
                Some(bytes) => crate::nfo::merge_revision(
                    std::str::from_utf8(bytes).map_err(io::Error::other)?,
                    &before,
                    &after,
                )?
                .into_bytes(),
                None => crate::nfo::to_nfo(&after).into_bytes(),
            },
        },
        ReplacementInput {
            path: dir.join(SIDECAR),
            expected: side.as_ref().map(|b| digest(b)),
            bytes: serde_json::to_vec_pretty(&raw)?,
        },
    ];
    root_guard.verify(&root)?;
    dir_guard.verify(&dir)?;
    Ok(Preview {
        actor_cache: None,
        poster_preview: None,
        root_guard,dir_guard,
        root,
        dir,
        nfo_path: nfo,
        code: code.into(),
        before,
        warnings: crate::localization::project(&after,&after.nfo_language).warnings,
        after,
        changes,
        inputs,
        writes,
        media_guards,
    })
}
impl Preview {
    /// Only fill a missing streamdetails node. A user or another application
    /// may have already provided richer track data in this NFO.
    pub(crate) fn fill_stream_details(&mut self, name: &str) -> io::Result<()> {
        let info = self.after.media_info.get(name).ok_or_else(|| io::Error::other("主文件缺少轨道信息"))?;
        let input = self.inputs.first_mut().ok_or_else(|| io::Error::other("缺少 NFO 输入"))?;
        let xml = if input.expected.is_some() {
            std::str::from_utf8(&input.bytes).map_err(io::Error::other)?.to_owned()
        } else {
            crate::nfo::to_nfo(&self.after)
        };
        if let Some(merged) = crate::nfo::fill_stream_details(&xml, info)? {
            input.bytes = merged.into_bytes();
            self.writes = if self.before == self.after {
                MetadataWrites::Nfo
            } else {
                MetadataWrites::Both
            };
            self.changes.push(Change { field: "streamdetails".into(), before: Value::Null, after: name.into() });
        } else {
            self.warnings.push("NFO 已有轨道信息，保留原内容".into());
        }
        Ok(())
    }

    pub fn has_actor_cache(&self) -> bool { self.actor_cache.is_some() }

    /// Bytes prepared for the current, authorized avatar publication preview.
    pub fn cached_avatar(&self, source: &str) -> Option<&[u8]> {
        let image = self.after.hosted_actor_images.get(source)?;
        self.actor_cache.as_ref()?.image(&image.file)
    }

    pub(crate) fn for_version_export(mut self) -> io::Result<Self> {
        let input = self.inputs.first_mut().ok_or_else(|| io::Error::other("缺少 NFO 输入"))?;
        input.bytes = crate::nfo::merge_version_export(
            std::str::from_utf8(&input.bytes).map_err(io::Error::other)?, &self.after,
        )?.into_bytes();
        Ok(self)
    }

    pub fn with_actor_cache(mut self, cache: crate::actor_hosting::CachePlan, warnings: Vec<String>) -> io::Result<Self> {
        let input = self.inputs.first_mut().ok_or_else(|| io::Error::other("缺少 NFO 输入"))?;
        let bytes = read(&input.path)?;
        if bytes.as_ref().map(|b| digest(b)) != input.expected { return Err(io::Error::other("预览期间 NFO 已变化")); }
        input.bytes = crate::nfo::merge_actor_export(
            std::str::from_utf8(&input.bytes).map_err(io::Error::other)?, &self.after,
        )?.into_bytes();
        self.actor_cache = Some(cache); self.warnings.extend(warnings); Ok(self)
    }
    /// Explicit export rewrites only language-owned nodes, even if the selected language is unchanged.
    pub fn for_language_export(mut self)->io::Result<Self>{
        let input=self.inputs.first_mut().ok_or_else(||io::Error::other("缺少 NFO 输入"))?;
        let bytes=read(&input.path)?;
        if bytes.as_ref().map(|b|digest(b))!=input.expected {return Err(io::Error::other("预览期间 NFO 已变化"));}
        input.bytes=match bytes {Some(bytes)=>crate::nfo::merge_language_export(std::str::from_utf8(&bytes).map_err(io::Error::other)?,&self.after)?.into_bytes(),None=>crate::nfo::to_nfo(&self.after).into_bytes()};
        Ok(self)
    }

    /// Only content-addressed immutable original images beside this movie. Never arbitrary paths.
    pub fn with_original(mut self, bytes: Vec<u8>) -> io::Result<Self> {
        if crate::artwork::normalize(&bytes)? != bytes {
            return Err(io::Error::other("仅能保留规范静态原图"));
        }
        let hash = digest(&bytes);
        let path = self.dir.join(crate::artwork::original_name(&hash));
        within(&self.root, &path)?;
        let expected = current(&path)?;
        if (self
            .before
            .artwork
            .as_ref()
            .is_some_and(|a| a.digest == hash)
            && expected.is_none())
            || expected.as_ref().is_some_and(|value| value != &hash)
        {
            return Err(io::Error::other("原图资产被外部修改，请检查文件"));
        }
        self.inputs.push(ReplacementInput {
            path,
            expected,
            bytes,
        });
        Ok(self)
    }

    /// Bind a long-running candidate to the disk snapshot captured before network work.
    pub fn prepare_after(&self, after: Metadata) -> io::Result<Preview> {
        self.verify_location()?;
        for input in &self.inputs {
            if current(&input.path)? != input.expected {
                return Err(io::Error::other("更新期间磁盘内容已变化，请重新预览"));
            }
        }
        let preview = prepare(&self.root, &self.dir, &self.code, after)?;
        self.verify_location()?;
        if self.inputs.len() != preview.inputs.len()
            || self
                .inputs
                .iter()
                .zip(&preview.inputs)
                .any(|(a, b)| a.path != b.path || a.expected != b.expected)
        {
            return Err(io::Error::other("更新期间磁盘内容已变化，请重新预览"));
        }
        Ok(preview)
    }

    pub fn with_file(
        mut self,
        path: PathBuf,
        expected: Option<String>,
        bytes: Vec<u8>,
    ) -> io::Result<Self> {
        within(&self.root, &path)?;
        let assets = crate::assets::Paths::for_movie(&self.dir, &self.before)?;
        if path.parent() != Some(self.dir.as_path())
            || (path != assets.poster && path != assets.fanart)
        {
            return Err(io::Error::other("仅支持影片目录内的海报修订"));
        }
        self.inputs.push(ReplacementInput {
            path,
            expected,
            bytes,
        });
        Ok(self)
    }
}
impl Preview {
    pub fn verify_location(&self) -> io::Result<()> {
        self.root_guard.verify(&self.root)?;
        self.dir_guard.verify(&self.dir)
    }
}

pub fn apply(preview: &Preview) -> io::Result<Outcome> {
    preview.verify_location()?;
    if preview.changes.iter().any(|c| matches!(c.field.as_str(), "media_info" | "streamdetails")) {
        crate::media_info::verify_files(preview)?;
    }
    for (source,proof) in &preview.media_guards {if crate::placement::source_proof(source)?!=*proof{return Err(io::Error::other("预览后链接来源已变化，请重新验证"))}}
    preview.verify_location()?;
    // Reject stale previews before creating a journal. All targets are checked again by transaction.
    for input in &preview.inputs {
        within(&preview.root, &input.path)?;
        if current(&input.path)? != input.expected {
            return Err(io::Error::other("预览后磁盘内容已变化，请重新预览"));
        }
    }
    let actor_dir=preview.dir.join(".actors");
    if preview.inputs.iter().any(|i|i.path.parent()==Some(&actor_dir)) {
        within(&preview.root,&actor_dir)?;
        match fs::create_dir(&actor_dir) {
            Ok(())=>{},
            Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>{within(&preview.root,&actor_dir)?;},
            Err(e)=>return Err(e),
        }
    }
    if let Some(cache) = &preview.actor_cache { cache.publish()?; }
    let mut journal = Journal::new(&preview.root);
    journal.items.push(JournalItem {
        code: preview.code.clone(),
        dir: preview.dir.clone(),
    });
    let changed = preview.changed_inputs()
        .cloned()
        .collect::<Vec<_>>();
    if changed.is_empty() && preview.actor_cache.is_none() {
        return Err(io::Error::other("没有需要保存的内容变化"));
    }
    let error = journal.replace_files_observed(&changed,&mut |_| {
        for (source,proof) in &preview.media_guards {if crate::placement::source_proof(source)?!=*proof{return Err(io::Error::other("链接来源已变化，请重新验证"))}}Ok(())
    }).err().map(|e| e.to_string());
    Ok(Outcome { journal, error })
}

/// Capture bytes and expected digest for an artwork replacement before presenting its preview.
pub fn snapshot_file(root: &Path, path: &Path) -> io::Result<(Option<String>, Option<Vec<u8>>)> {
    within(&root.canonicalize()?, path)?;
    let bytes = read(path)?;
    Ok((bytes.as_ref().map(|b| digest(b)), bytes))
}

impl Preview {
    fn changed_inputs(&self) -> impl Iterator<Item = &ReplacementInput> {
        self.inputs.iter()
            .filter(|i| match self.writes {
                MetadataWrites::Both => true,
                MetadataWrites::Sidecar => i.path != self.nfo_path,
                MetadataWrites::Nfo => i.path != self.dir.join(SIDECAR),
            })
            .filter(|i| i.expected.as_deref() != Some(digest(&i.bytes).as_str()))
    }

    pub(crate) fn package_paths(&self) -> Vec<String> {
        self.changed_inputs()
            .map(|i|i.path.display().to_string()).collect()
    }
    pub(crate) fn with_package_art(mut self, path: PathBuf, expected: Option<String>, bytes: Vec<u8>) -> io::Result<Self> {
        let targets = crate::assets::Paths::for_movie(&self.dir, &self.before)?;
        let allowed = [targets.poster, targets.fanart].iter().any(|p| p.file_stem() == path.file_stem());
        if path.parent() != Some(self.dir.as_path()) || !allowed { return Err(io::Error::other("无效影片图片目标")); }
        within(&self.root, &path)?;
        self.inputs.push(ReplacementInput { path, expected, bytes });
        Ok(self)
    }
    pub(crate) fn with_package_avatar(mut self, name: &str, bytes: Vec<u8>) -> io::Result<Self> {
        let base=crate::organize::sanitize(name);
        if base.is_empty() || base.len()>240 || !self.after.fields.actors.iter().any(|a|a.name==name) { return Err(io::Error::other("演员头像名称无效")); }
        let path=crate::supplement::local_avatar_path(&self.dir,name)?.unwrap_or_else(||self.dir.join(".actors").join(format!("{base}.png")));
        within(&self.root,&path)?;
        if self.inputs.iter().any(|i|i.path==path) {return Err(io::Error::other("演员头像目标重名"));}
        let expected=current(&path)?;
        self.inputs.push(ReplacementInput{path,expected,bytes});
        Ok(self)
    }
    /// Bind a batch preview to both the previous and proposed bytes without keeping images in memory.
    pub(crate) fn package_signature(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut signature = Sha256::new();
        for input in &self.inputs {
            let path = input.path.as_os_str().as_encoded_bytes();
            signature.update((path.len() as u64).to_be_bytes());
            signature.update(path);
            signature.update(input.expected.as_deref().unwrap_or("missing"));
            signature.update(digest(&input.bytes));
        }
        format!("{:x}", signature.finalize())
    }
}
