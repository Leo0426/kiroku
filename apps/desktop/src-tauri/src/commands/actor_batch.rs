use super::*;
use crate::state::PendingLanguageExport;
use kiroku_core::actor_hosting::{Batch, MovieSummary};
use std::collections::BTreeSet;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActorBatchPreview {
    token: String,
    root: String,
    actionable: usize,
    items: Vec<MovieSummary>,
}

fn take_pending(state: &AppState, token: &str) -> Option<PendingLanguageExport> {
    let mut slot = state.actor_batch.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|p| p.token == token) {
        slot.take()
    } else {
        None
    }
}

#[tauri::command]
pub async fn actor_batch_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    codes: Vec<String>,
    find_sources: bool,
    request_id: Option<String>,
) -> CmdResult<ActorBatchPreview> {
    let (id, cancel) = reliability::begin_reported_job(
        &state,
        "actor-batch-preview",
        request_id,
        |id, request_id| {
            emit(
                &app,
                "job:started",
                id,
                serde_json::json!({"requestId": request_id}),
            )
        },
    )?;
    let _job = JobGuard {
        app: app.clone(),
        id,
    };
    let root = state.library_root().ok_or("请先设置媒体库")?;
    let settings = state.settings();
    let codes: BTreeSet<_> = codes.into_iter().collect();
    if codes.is_empty() {
        return Err("当前范围没有影片".into());
    }
    state
        .actor_batch
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let batch_root = root.clone();
    let batch_settings = settings.clone();
    let (guard, mut batch) = tauri::async_runtime::spawn_blocking(move || {
        let guard = pipeline::RootGuard::capture(&batch_root, false)?;
        let batch = Batch::new(batch_settings, find_sources)?;
        Ok::<_, std::io::Error>((guard, batch))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let mut items = Vec::with_capacity(codes.len());
    let mut previews = Vec::new();
    let total = codes.len();
    for code in codes {
        if cancel.is_cancelled() {
            return Err("已取消".into());
        }
        guard.verify().map_err(|e| e.to_string())?;
        let movie_app = app.clone();
        let movie_root = root.clone();
        let movie_code = code.clone();
        let capture = tauri::async_runtime::spawn_blocking(move || -> CmdResult<_> {
            let state = movie_app.state::<AppState>();
            let detail = with_lib(&state, |lib| lib.get(&movie_code))?.ok_or("影片不在媒体库中")?;
            kiroku_core::revision::capture(&movie_root, Path::new(&detail.dir), &movie_code)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?;
        let prepared = match capture {
            Ok(capture) => batch
                .prepare(capture, &cancel)
                .await
                .map_err(|e| e.to_string()),
            Err(error) => Err(error),
        };
        match prepared {
            Ok((summary, preview)) => {
                items.push(summary);
                previews.extend(preview);
            }
            Err(error) => items.push(MovieSummary {
                code,
                warnings: vec![error],
                ..Default::default()
            }),
        }
        emit(
            &app,
            "actor:preview",
            id,
            serde_json::json!({"done": items.len(), "total": total}),
        );
    }
    drop(batch);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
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
        let response = ActorBatchPreview {
            token: token.clone(),
            root: root.to_string_lossy().into_owned(),
            actionable: previews.len(),
            items,
        };
        if !previews.is_empty() {
            *state.actor_batch.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(PendingLanguageExport {
                    token,
                    root,
                    settings,
                    previews,
                    guard,
                });
        }
        Ok(response)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn actor_batch_discard(app: AppHandle, token: String) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        drop(take_pending(&app.state::<AppState>(), &token))
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn actor_batch_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    token: String,
    root: String,
    request_id: Option<String>,
) -> CmdResult<batch::BatchEditResult> {
    let (id, cancel) = reliability::begin_reported_job(
        &state,
        "actor-batch-apply",
        request_id,
        |id, request_id| {
            emit(
                &app,
                "job:started",
                id,
                serde_json::json!({"requestId": request_id}),
            )
        },
    )?;
    let _job = JobGuard {
        app: app.clone(),
        id,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _writer = state
            .settings_writer
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        kiroku_core::nas_ops::ensure_writes_allowed().map_err(|e| e.to_string())?;
        let pending = take_pending(&state, &token).ok_or("预览已过期，请重新预览")?;
        batch::apply_pending(&app, &state, pending, root, id, &cancel)
    })
    .await
    .map_err(|e| e.to_string())?
}
