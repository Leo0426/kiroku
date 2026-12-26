use super::*;

#[derive(Serialize)]
pub struct BatchEditItem {
    code: String,
    changes: Vec<kiroku_core::revision::Change>,
    warnings: Vec<String>,
    #[serde(rename="mediaInfo", skip_serializing_if="Option::is_none")]
    media_info: Option<std::collections::BTreeMap<String, kiroku_core::media_info::MediaInfo>>,
}
#[derive(Serialize)]
pub struct BatchEditPreview {
    token: String,
    root: String,
    items: Vec<BatchEditItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failures: Vec<String>,
}
impl BatchEditPreview {
    fn new(token: String, root: String, previews: &[kiroku_core::revision::Preview]) -> Self {
        Self { token, root, failures: vec![], items: previews.iter().map(|p| BatchEditItem {
            code: p.code.clone(),
            // A bulk watch toggle never needs to expose notes or ratings.
            changes: p.changes.iter().map(|c| if c.field == "personal" {
                kiroku_core::revision::Change {
                    field: "watched".into(),
                    before: p.before.personal.watched.into(),
                    after: p.after.personal.watched.into(),
                }
            } else { c.clone() }).collect(),
            warnings: p.warnings.clone(),
            media_info: None,
        }).collect() }
    }
}

fn take_pending(state: &AppState, token: &str) -> Option<crate::state::PendingLanguageExport> {
    let mut slot = state.batch_edit.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|p| p.token == token) { slot.take() } else { None }
}

/// A late response from a closed editor can release only its own preview.
#[tauri::command]
pub async fn batch_edit_discard(app: AppHandle, token: String) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || drop(take_pending(&app.state::<AppState>(), &token)))
        .await.map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchEditResult {
    job_id: u64,
    results: Vec<RevisionResult>,
    failed: Vec<String>,
    skipped: Vec<String>,
    cancelled: bool,
}
#[tauri::command]
pub async fn batch_edit_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    codes: Vec<String>,
    edit: kiroku_core::batch_edit::BatchEdit,
    request_id: Option<String>,
) -> CmdResult<BatchEditPreview> {
    let (id, cancel) = reliability::begin_reported_job(
        &state,
        "batch-edit-preview",
        request_id,
        |id, request_id| {
            emit(
                &app,
                "job:started",
                id,
                serde_json::json!({"requestId":request_id}),
            );
        },
    )?;
    let job_guard = JobGuard {
        app: app.clone(),
        id,
    };
    let root = state.library_root().ok_or("请先设置媒体库")?;
    let settings = state.settings();
    let result = tauri::async_runtime::spawn_blocking(move || -> CmdResult<_> {
        let state = app.state::<AppState>();
        // Release the previous batch before allocating another batch's metadata.
        state.batch_edit.lock().unwrap_or_else(|e| e.into_inner()).take();
        let guard =
            kiroku_core::pipeline::RootGuard::capture(&root, false).map_err(|e| e.to_string())?;
        let mut previews = vec![];
        let mut seen = std::collections::BTreeSet::new();
        if codes.is_empty() || codes.len() > 200 {
            return Err("请选择 1–200 部影片".into());
        }
        let refresh = match &edit {
            kiroku_core::batch_edit::BatchEdit::Refresh(options) => {
                options.validate()?;
                Some((options, scraper(settings.clone())?))
            }
            _ => None,
        };
        let analyze = matches!(edit, kiroku_core::batch_edit::BatchEdit::MediaInfo { .. });
        let codes: Vec<_> = codes.into_iter().filter(|code| seen.insert(code.clone())).collect();
        let mut failures = vec![];
        for (index, code) in codes.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(format!("预览已停止，已核对 {index} / {} 部，未写入媒体库", codes.len()));
            }
            guard.verify().map_err(|e| e.to_string())?;
            let candidate = (|| -> CmdResult<_> {
                let detail = with_lib(&state, |lib| lib.get(code))?.ok_or("影片不在媒体库中")?;
                let captured = kiroku_core::revision::capture(&root, Path::new(&detail.dir), code)
                    .map_err(|e| e.to_string())?;
                if let kiroku_core::batch_edit::BatchEdit::MediaInfo { export_nfo } = &edit {
                    return kiroku_core::media_info::analyze(&captured, *export_nfo, &cancel).map_err(|e| e.to_string());
                }
                let after = if let Some((options, sc)) = &refresh {
                    tauri::async_runtime::block_on(options.resolve(sc, &captured.before, &cancel))?
                } else {
                    edit.apply_to(&captured.before).map_err(|e| e.to_string())?
                };
                if after == captured.before { return Ok(captured); }
                let preview = captured.prepare_after(after).map_err(|e| e.to_string())?;
                // A language projection can hide an update. Save only visible changes.
                Ok(if refresh.is_some() && preview.changes.is_empty() { captured } else { preview })
            })();
            if cancel.is_cancelled() {
                return Err(format!("预览已停止，已核对 {index} / {} 部，未写入媒体库", codes.len()));
            }
            match candidate {
                Ok(preview) => previews.push(preview),
                Err(error) if analyze || refresh.is_some() => failures.push(format!("{code}：{error}")),
                Err(error) => return Err(error),
            }
            if analyze || refresh.is_some() {
                emit(&app, "batch:edit", id, serde_json::json!({
                    "completed": previews.len(), "failed": failures.len(), "code": code,
                }));
            }
        }
        let _writer = state
            .settings_writer
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if state.settings() != settings || state.library_root() != Some(root.clone()) {
            return Err("媒体库或设置已变化，请重新预览".into());
        }
        guard.verify().map_err(|e| e.to_string())?;
        if cancel.is_cancelled() {
            return Err("已取消".into());
        }
        let token = id.to_string();
        let mut response = BatchEditPreview::new(token.clone(), root.to_string_lossy().into_owned(), &previews);
        response.failures = failures;
        if analyze {
            for (item, preview) in response.items.iter_mut().zip(&previews) {
                item.media_info = Some(preview.after.media_info.clone());
            }
        }
        *state.batch_edit.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(crate::state::PendingLanguageExport {
                token: token.clone(),
                root: root.clone(),
                settings,
                previews,
                guard,
            });
        Ok(response)
    })
    .await
    .map_err(|e| e.to_string())?;
    drop(job_guard);
    result
}
#[tauri::command]
pub async fn batch_edit_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    token: String,
    root: String,
    request_id: Option<String>,
) -> CmdResult<BatchEditResult> {
    let (id, cancel) = reliability::begin_reported_job(
        &state,
        "batch-edit-apply",
        request_id,
        |id, request_id| {
            emit(
                &app,
                "job:started",
                id,
                serde_json::json!({"requestId":request_id}),
            );
        },
    )?;
    let job_guard = JobGuard {
        app: app.clone(),
        id,
    };
    let result=tauri::async_runtime::spawn_blocking(move||->CmdResult<_>{
  let state=app.state::<AppState>();let _writer=state.settings_writer.lock().unwrap_or_else(|e|e.into_inner());
  let pending=take_pending(&state,&token).ok_or("预览已过期，请重新预览")?;
  apply_pending(&app, &state, pending, root, id, &cancel)
 }).await.map_err(|e|e.to_string())?;
    drop(job_guard);
    result
}

pub(super) fn apply_pending(
    app: &AppHandle,
    state: &AppState,
    pending: crate::state::PendingLanguageExport,
    root: String,
    id: u64,
    cancel: &CancellationToken,
) -> CmdResult<BatchEditResult> {
  if pending.settings!=state.settings()||Path::new(&root)!=pending.root||state.library_root()!=Some(pending.root.clone()){return Err("媒体库或设置已变化，请重新预览".into());}
  pending.guard.verify().map_err(|e|e.to_string())?;
  let mut results = vec![];
  let mut failed = vec![];
  let mut skipped = vec![];
  for preview in pending.previews {
    if cancel.is_cancelled() { break; }
    if preview.changes.is_empty() && preview.before == preview.after && !preview.has_actor_cache() {
        skipped.push(preview.code);
        continue;
    }
    let code = preview.code.clone();
    let saved = (|| -> CmdResult<_> {
        pending.guard.verify().map_err(|e| e.to_string())?;
        let detail = with_lib(state, |lib| lib.get(&code))?.ok_or("影片已不在媒体库中")?;
        if Path::new(&detail.dir).canonicalize().ok().as_ref() != Some(&preview.dir) {
            return Err("影片目录已变化，请重新预览".into());
        }
        let out = kiroku_core::revision::apply(&preview).map_err(|e| e.to_string())?;
        let index_error = reindex(app, &[preview.dir]).err();
        Ok(RevisionResult { job_id: id, root: root.clone(), code: code.clone(), journal_id: out.journal.id, error: out.error, index_error })
    })();
    match saved {
        Ok(result) => results.push(result),
        Err(error) => failed.push(format!("{code}：{error}")),
    }
    emit(app, "batch:edit", id, serde_json::json!({
        "completed": results.iter().filter(|r| r.error.is_none()).count(),
        "failed": failed.len() + results.iter().filter(|r| r.error.is_some()).count(),
        "code": code
    }));
  }
  Ok(BatchEditResult{skipped,job_id:id,results,failed,cancelled:cancel.is_cancelled()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiroku_core::{batch_edit::BatchEdit, revision, Metadata};

    fn previews(root: &Path, count: usize, bytes: usize) -> Vec<revision::Preview> {
        (0..count).map(|i| {
            let code = format!("SMPL-{i:06}");
            let dir = root.join(&code);
            std::fs::create_dir(&dir).unwrap();
            let mut meta = Metadata { code: code.clone(), ..Default::default() };
            meta.fields.plot = Some("x".repeat(bytes));
            std::fs::write(dir.join("kiroku.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
            let before = revision::capture(root, &dir, &code).unwrap();
            before.prepare_after(BatchEdit::Favorite { favorite: true }.apply_to(&before.before).unwrap()).unwrap()
        }).collect()
    }

    #[test]
    fn batch_response_omits_full_metadata_and_discard_only_releases_matching_token() {
        let root = tempfile::tempdir().unwrap();
        let previews = previews(root.path(), 2, 256 * 1024);
        let response = BatchEditPreview::new("new".into(), root.path().display().to_string(), &previews);
        let json = serde_json::to_value(&response).unwrap();
        assert!(serde_json::to_vec(&response).unwrap().len() < 1024);
        assert_eq!(json["items"][0]["changes"][0]["field"], "favorite");
        assert!(json["items"][0].get("before").is_none());
        assert!(json["items"][0].get("after").is_none());
        let state = AppState::new(Settings::default());
        *state.batch_edit.lock().unwrap() = Some(crate::state::PendingLanguageExport {
            token: "new".into(), root: root.path().into(), settings: state.settings(), previews,
            guard: pipeline::RootGuard::capture(root.path(), false).unwrap(),
        });
        assert!(take_pending(&state, "old").is_none());
        assert!(state.batch_edit.lock().unwrap().is_some());
        drop(take_pending(&state, "new"));
        assert!(state.batch_edit.lock().unwrap().is_none());
        assert!(take_pending(&state, "new").is_none());
    }

    #[test]
    #[ignore = "isolated synthetic maximum-batch response measurement"]
    fn batch_response_size_measurement() {
        let root = tempfile::tempdir().unwrap();
        let descriptors = || std::fs::read_dir("/dev/fd").ok().map(|entries| entries.count());
        let before_fds = descriptors();
        let previews = previews(root.path(), 200, 64 * 1024);
        // Run each mode in its own process when measuring peak RSS.
        let mode = std::env::var("KIROKU_RESPONSE_MODE").unwrap_or_else(|_| "compact".into());
        let bytes = if mode == "legacy" {
            let old = LanguageBatchPreview {
                token: "batch".into(), root: root.path().display().to_string(),
                items: previews.iter().map(|p| RevisionPreview { token:"batch".into(), preview:p.clone() }).collect(),
            };
            serde_json::to_vec(&old).unwrap().len()
        } else {
            assert_eq!(mode, "compact");
            let compact = BatchEditPreview::new("batch".into(), root.path().display().to_string(), &previews);
            let bytes = serde_json::to_vec(&compact).unwrap().len();
            assert!(bytes < 32 * 1024);
            bytes
        };
        let state = AppState::new(Settings::default());
        *state.batch_edit.lock().unwrap() = Some(crate::state::PendingLanguageExport {
            token: "batch".into(), root: root.path().into(), settings: state.settings(), previews,
            guard: pipeline::RootGuard::capture(root.path(), false).unwrap(),
        });
        let retained_fds = descriptors();
        drop(take_pending(&state, "batch"));
        let after_fds = descriptors();
        println!("batch=200 plot_bytes=65536 mode={mode} response_bytes={bytes} fds_before={before_fds:?} fds_retained={retained_fds:?} fds_after_discard={after_fds:?}");
        assert_eq!(before_fds, after_fds);
    }
}
