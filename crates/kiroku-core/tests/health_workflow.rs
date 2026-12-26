use kiroku_core::{health, library::Library, Metadata};
use std::fs;
use tokio_util::sync::CancellationToken;
#[test]
fn health_is_read_only_and_reports_metadata_artwork_and_cache_issues() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("lib");
    let dir = root.join("ABC-123");
    fs::create_dir_all(&dir).unwrap();
    let m = Metadata {
        code: "ABC-123".into(),
        ..Default::default()
    };
    fs::write(dir.join("kiroku.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    fs::write(dir.join("movie.nfo"), b"not XML").unwrap();
    fs::write(dir.join("ABC-123.mp4"), b"video").unwrap();
    let l = Library::open(&root).unwrap();
    l.reindex_dir(&dir).unwrap();
    drop(l);
    fs::remove_file(dir.join("ABC-123.mp4")).unwrap();
    let before = fs::read(Library::db_path(&root)).unwrap();
    let r = health::scan(&root, &CancellationToken::new(), &|_| {}).unwrap();
    let kinds = r.issues.iter().map(|i| i.kind.as_str()).collect::<Vec<_>>();
    assert!(kinds.contains(&"missingVideo"));
    assert!(kinds.contains(&"invalidNfo"));
    assert!(kinds.contains(&"missingArtwork"));
    assert!(kinds.contains(&"staleIndex"));
    assert_eq!(before, fs::read(Library::db_path(&root)).unwrap());
}
#[test]
fn missing_root_is_not_healthy_and_cancelled_report_is_partial() {
    let t = tempfile::tempdir().unwrap();
    assert!(health::scan(
        &t.path().join("missing"),
        &CancellationToken::new(),
        &|_| {}
    )
    .is_err());
    let token = CancellationToken::new();
    token.cancel();
    let r = health::scan(t.path(), &token, &|_| {}).unwrap();
    assert!(r.cancelled);
    assert_eq!(r.scanned, 0);
}
#[test]
fn invalid_sidecar_and_escaping_original_are_reported() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("ABC-123");
    fs::create_dir(&d).unwrap();
    fs::write(d.join("kiroku.json"), b"garbage").unwrap();
    fs::write(d.join("ABC-123.mp4"), b"video").unwrap();
    let r = health::scan(t.path(), &CancellationToken::new(), &|_| {}).unwrap();
    assert!(r.issues.iter().any(|i| i.kind == "invalidSidecar"));
    let m = serde_json::json!({"code":"ABC-123","fields":{},"artwork":{"original":"../../outside.png"}});
    fs::write(d.join("kiroku.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let r = health::scan(t.path(), &CancellationToken::new(), &|_| {}).unwrap();
    assert!(r.issues.iter().any(|i| i.kind == "invalidOriginal"));
}

#[test]
fn optional_duplicates_separates_identifiers_identical_bytes_hardlinks_and_parts() {
    use kiroku_core::library::{FacetFilter, FacetKind, Query};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let library = Library::open(root).unwrap();
    let create = |dir: &str, code: &str| {
        let dir = root.join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("kiroku.json"),
            serde_json::to_vec(&Metadata {
                code: code.into(),
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        dir
    };
    let a = create("a", "SMPL-701");
    let b = create("b", "SMPL-702");
    let c = create("c", "SMPL-701");
    fs::write(a.join("SMPL-701-CD1.mp4"), b"same!").unwrap();
    fs::write(a.join("SMPL-701-CD2.mp4"), b"other").unwrap();
    fs::write(b.join("SMPL-702.mp4"), b"same!").unwrap();
    fs::write(b.join("SMPL-702-LTX.mkv"), b"other version").unwrap();
    fs::hard_link(a.join("SMPL-701-CD2.mp4"), c.join("link.mp4")).unwrap();
    fs::write(root.join(".kiroku/ignore.mp4"), b"same!").unwrap();
    library.reindex_dir(&a).unwrap();
    library.reindex_dir(&b).unwrap();
    let versions = Query {
        filters: vec![FacetFilter {
            kind: FacetKind::MultiVersion,
            value: "yes".into(),
        }],
        ..Default::default()
    };
    let list = library.list(&versions).unwrap();
    assert_eq!(list.total, 1);
    assert_eq!(list.items[0].code, "SMPL-702");
    let cancel = CancellationToken::new();
    let normal = health::scan(root, &cancel, &|_| {}).unwrap();
    assert!(normal.issues.iter().any(|v| v.kind == "duplicateCode"));
    assert!(normal.issues.iter().all(|v| v.kind != "duplicateVideo"));
    let deep = health::scan_with_duplicates(root, &cancel, &|_| {}, &|_, _| {}).unwrap();
    let matches = deep
        .issues
        .iter()
        .filter(|v| v.kind == "duplicateVideo")
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].path, b.join("SMPL-702.mp4").canonicalize().unwrap());
    assert_eq!(
        matches[0].related.as_ref().unwrap(),
        &a.join("SMPL-701-CD1.mp4").canonicalize().unwrap()
    );
    let partial =
        health::scan_with_duplicates(root, &cancel, &|_| {}, &|_, _| cancel.cancel()).unwrap();
    assert!(partial.cancelled);
    assert_eq!(fs::read(b.join("SMPL-702.mp4")).unwrap(), b"same!");
    assert!(c.join("link.mp4").exists());
}
