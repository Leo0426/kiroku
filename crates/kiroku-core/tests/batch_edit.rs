use kiroku_core::{
    batch_edit::BatchEdit,
    library::{Library, Query},
    revision, Metadata,
};
use std::fs;

#[test]
fn batch_candidates_use_disk_previews_reindex_and_restore_exact_bytes() {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path()).unwrap();
    for code in ["SMPL-001", "SMPL-002"] {
        let dir = root.path().join(code);
        fs::create_dir(&dir).unwrap();
        let mut meta = Metadata {
            code: code.into(),
            ..Default::default()
        };
        meta.fields.tags = vec!["原标签".into()];
        let original = serde_json::to_vec(&meta).unwrap();
        fs::write(dir.join("kiroku.json"), &original).unwrap();
        fs::write(
            dir.join("movie.nfo"),
            b"<movie><title>Example</title></movie>",
        )
        .unwrap();
        fs::write(dir.join(format!("{code}.mp4")), b"video").unwrap();
        library.reindex_dir(&dir).unwrap();
        let before = revision::capture(root.path(), &dir, code).unwrap();
        let tags = BatchEdit::Tags {
            add: vec!["新增标签".into()],
            remove: vec!["原标签".into()],
        }
        .apply_to(&before.before)
        .unwrap();
        let favorite = BatchEdit::Favorite { favorite: true }
            .apply_to(&tags)
            .unwrap();
        let preview = before.prepare_after(favorite).unwrap();
        assert_eq!(
            fs::read(dir.join("kiroku.json")).unwrap(),
            original,
            "preview never writes"
        );
        let mut outcome = revision::apply(&preview).unwrap();
        assert!(outcome.error.is_none());
        library.reindex_dir(&dir).unwrap();
        assert!(library.get(code).unwrap().unwrap().meta.favorite);
        assert!(
            revision::apply(&preview).is_err(),
            "stale previews cannot overwrite a saved edit"
        );
        assert!(outcome.journal.rollback().is_empty());
        library.reindex_dir(&dir).unwrap();
        assert_eq!(fs::read(dir.join("kiroku.json")).unwrap(), original);
    }
    assert_eq!(library.list(&Query::default()).unwrap().total, 2);
    assert_eq!(library.overview(&Query::default()).unwrap().favorites, 0);
}

struct BatchSource(std::sync::Arc<std::sync::atomic::AtomicUsize>);
#[async_trait::async_trait]
impl kiroku_core::source::Source for BatchSource {
    fn id(&self) -> &'static str {
        "javdb"
    }
    fn supports(&self, _: &kiroku_core::code::Code) -> bool {
        true
    }
    async fn fetch(
        &self,
        code: &kiroku_core::code::Code,
        _: &kiroku_core::net::Http,
    ) -> Result<kiroku_core::metadata::PartialMetadata, kiroku_core::source::SourceError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if code.id == "SMPL-003" {
            return Err(kiroku_core::source::SourceError::NotFound);
        }
        Ok(kiroku_core::metadata::PartialMetadata {
            title: Some("Source title".into()),
            plot: Some("Source text".into()),
            studio: Some("Source studio".into()),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn batch_refresh_skips_full_and_locked_fields_isolates_failures_and_checks_conflicts() {
    use kiroku_core::{batch_edit::Refresh, pipeline::Scraper, settings::Settings};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio_util::sync::CancellationToken;
    let calls = Arc::new(AtomicUsize::new(0));
    let scraper = Scraper::with_sources(
        Settings::default(),
        vec![Box::new(BatchSource(calls.clone()))],
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let mut options = Refresh {
        fields: vec!["title".into(), "plot".into()],
        replace: false,
        force: true,
    };
    let mut meta = Metadata {
        code: "SMPL-001".into(),
        ..Default::default()
    };
    meta.fields.title = Some("Existing title".into());
    meta.locked_fields.insert("plot".into());
    assert_eq!(
        options.resolve(&scraper, &meta, &cancel).await.unwrap(),
        meta
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    meta.locked_fields.clear();
    let merged = options.resolve(&scraper, &meta, &cancel).await.unwrap();
    assert_eq!(merged.fields.title, meta.fields.title);
    assert_eq!(merged.fields.plot.as_deref(), Some("Source text"));
    assert_eq!(merged.fields.studio, None);
    let bad = Metadata {
        code: "SMPL-003".into(),
        ..Default::default()
    };
    assert!(options.resolve(&scraper, &bad, &cancel).await.is_err());
    options.replace = true;
    meta.locked_fields.insert("plot".into());
    let updated = options.resolve(&scraper, &meta, &cancel).await.unwrap();
    assert_eq!(updated.fields.title.as_deref(), Some("Source title"));
    assert_eq!(updated.fields.plot, None);
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(&meta.code);
    fs::create_dir(&dir).unwrap();
    let sidecar = dir.join("kiroku.json");
    fs::write(&sidecar, serde_json::to_vec(&meta).unwrap()).unwrap();
    let before = revision::capture(root.path(), &dir, &meta.code).unwrap();
    let preview = before.prepare_after(updated).unwrap();
    fs::write(&sidecar, b"changed elsewhere").unwrap();
    assert!(revision::apply(&preview).is_err());
    assert_eq!(fs::read(&sidecar).unwrap(), b"changed elsewhere");
    options.fields = vec!["raw_sources".into()];
    assert!(options.resolve(&scraper, &meta, &cancel).await.is_err());
    options.fields = vec!["title".into()];
    cancel.cancel();
    assert!(options.resolve(&scraper, &meta, &cancel).await.is_err());
}

#[test]
fn missing_metadata_filters_select_only_movies_needing_work() {
    use kiroku_core::library::MissingField;
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path()).unwrap();
    for code in ["SMPL-401", "SMPL-402"] {
        let dir = root.path().join(code);
        fs::create_dir(&dir).unwrap();
        let mut meta = Metadata {
            code: code.into(),
            ..Default::default()
        };
        if code == "SMPL-402" {
            meta.fields.title = Some("Title".into());
            meta.fields.plot = Some("Sample text".into());
            meta.fields.actors.push(kiroku_core::metadata::Actor::new(
                "Example",
                kiroku_core::metadata::Gender::Unknown,
            ));
            meta.fields.tags.push("Sample".into());
            meta.fields.studio = Some("Studio".into());
            meta.fields.runtime_min = Some(42);
        }
        fs::write(dir.join(format!("{code}.mp4")), b"video").unwrap();
        fs::write(dir.join("kiroku.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        library.reindex_dir(&dir).unwrap();
    }
    for missing in [
        MissingField::Title,
        MissingField::Plot,
        MissingField::Actors,
        MissingField::Tags,
        MissingField::Studio,
        MissingField::Runtime,
    ] {
        let q = Query {
            missing: Some(missing),
            ..Default::default()
        };
        let list = library.list(&q).unwrap();
        assert_eq!(list.total, 1);
        assert_eq!(list.items[0].code, "SMPL-401");
        assert_eq!(library.overview(&q).unwrap().movies, 1);
    }
}

#[cfg(unix)]
#[path = "support/low_fd.rs"]
mod low_fd;

#[cfg(unix)]
#[test]
fn full_batch_releases_directory_handles_but_rejects_an_identical_replacement() {
    if low_fd::run_in_child(
        "full_batch_releases_directory_handles_but_rejects_an_identical_replacement",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut previews = Vec::new();
    for index in 0..200 {
        let code = format!("SMPL-{index:04}");
        let dir = root.join(&code);
        fs::create_dir(&dir).unwrap();
        let meta = Metadata {
            code: code.clone(),
            ..Default::default()
        };
        fs::write(dir.join("kiroku.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        let before = revision::capture(root, &dir, &code).unwrap();
        let after = BatchEdit::Watched { watched: true }
            .apply_to(&before.before)
            .unwrap();
        previews.push(before.prepare_after(after).unwrap());
    }
    // Replacing the directory while keeping the same bytes must invalidate the preview.
    let first = &previews[0];
    let old = root.join("old");
    fs::rename(&first.dir, &old).unwrap();
    fs::create_dir(&first.dir).unwrap();
    let sidecar = first.dir.join("kiroku.json");
    let saved = fs::read(old.join("kiroku.json")).unwrap();
    fs::write(&sidecar, &saved).unwrap();
    assert!(revision::apply(first).is_err());
    assert_eq!(fs::read(&sidecar).unwrap(), saved);
    let mut outcome = revision::apply(previews.last().unwrap()).unwrap();
    assert!(outcome.error.is_none());
    assert!(outcome.journal.rollback().is_empty());
}
