//! ADR-0008:同番号同分片、内容不同的视频作为新版本并存。
use kiroku_core::{append, journal::Journal, organize::Op, Metadata};
use std::{fs, path::{Path, PathBuf}};
use tokio_util::sync::CancellationToken;

fn library(t: &Path, videos: &[(&str, &[u8])]) -> (PathBuf, PathBuf) {
    let root = t.join("lib");
    let dir = root.join("ABC-123");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kiroku.json"), serde_json::to_vec(&Metadata { code: "ABC-123".into(), ..Default::default() }).unwrap()).unwrap();
    for (name, bytes) in videos {
        fs::write(dir.join(name), bytes).unwrap();
    }
    (root, dir.canonicalize().unwrap())
}

fn targets(p: &append::AppendPreview) -> Vec<String> {
    p.ops.iter().map(|o| o.target().file_name().unwrap().to_string_lossy().into_owned()).collect()
}

#[test]
fn a_subtitled_version_coexists_with_its_subtitle_and_rolls_back() {
    let t = tempfile::tempdir().unwrap();
    let (root, dir) = library(t.path(), &[("ABC-123.mp4", b"original")]);
    let input = t.path().join("in").join("ABC-123-C.mp4");
    fs::create_dir_all(input.parent().unwrap()).unwrap();
    fs::write(&input, b"subtitled").unwrap();
    fs::write(input.with_file_name("ABC-123-C.chs.srt"), b"srt").unwrap();
    let p = append::preview(&root, "ABC-123", &[input.clone()], None).unwrap();
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
    assert_eq!(targets(&p), ["ABC-123 - 中字.mp4", "ABC-123 - 中字.chs.srt"]);
    assert_eq!(p.new_versions, [dir.join("ABC-123 - 中字.mp4")]);
    let r = append::apply(&p, &CancellationToken::new()).unwrap();
    assert!(r.failed.is_empty());
    assert_eq!(fs::read(dir.join("ABC-123.mp4")).unwrap(), b"original", "旧版本不动");
    assert_eq!(fs::read(dir.join("ABC-123 - 中字.mp4")).unwrap(), b"subtitled");
    let mut j = Journal::load(&root.join(".kiroku").join(format!("journal-{}.json", r.journal_id))).unwrap();
    assert!(j.rollback().is_empty());
    assert!(input.exists() && !dir.join("ABC-123 - 中字.mp4").exists());
}

#[test]
fn labels_combine_phases_and_fall_back_to_numbered_versions() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = library(t.path(), &[("ABC-123.mp4", b"original"), ("ABC-123 - v2.mp4", b"second")]);
    let fourk = t.path().join("ABC-123-UC 4K.mp4");
    fs::write(&fourk, b"4k").unwrap();
    let p = append::preview(&root, "ABC-123", &[fourk], None).unwrap();
    assert_eq!(targets(&p), ["ABC-123 - 4K 中字 破解.mp4"]);

    let plain = t.path().join("plain").join("ABC-123.mp4");
    fs::create_dir_all(plain.parent().unwrap()).unwrap();
    fs::write(&plain, b"third").unwrap();
    let p = append::preview(&root, "ABC-123", &[plain], None).unwrap();
    assert_eq!(targets(&p), ["ABC-123 - v3.mp4"], "v2 已被占用");
}

#[test]
fn ltx_and_cracked_versions_keep_distinct_labels_on_rescan() {
    use kiroku_core::code::{parse_code, Mosaic};
    for (existing, incoming, label, expected) in [
        ("ABC-123-U", "ABC-123-LTX", "LTX", Mosaic::Ltx),
        ("ABC-123", "ABC-123-LTX-C-4K", "4K 中字 LTX", Mosaic::Ltx),
        ("ABC-123-LTX", "ABC-123-U", "破解", Mosaic::Cracked),
    ] {
        let t = tempfile::tempdir().unwrap();
        let (root, _) = library(t.path(), &[(&format!("{existing}.mp4"), b"original")]);
        let input = t.path().join(format!("{incoming}.mp4"));
        fs::write(&input, b"another version").unwrap();
        let p = append::preview(&root, "ABC-123", &[input], None).unwrap();
        assert_eq!(targets(&p), [format!("{existing} - {label}.mp4")]);
        assert_eq!(parse_code(&targets(&p)[0]).unwrap().mosaic, Some(expected));
    }
}

#[test]
fn bytes_identical_to_any_existing_version_are_skipped() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = library(t.path(), &[("ABC-123.mp4", b"original"), ("ABC-123 - 中字.mp4", b"subtitled")]);
    let input = t.path().join("ABC-123-C.mp4");
    fs::write(&input, b"subtitled").unwrap();
    let p = append::preview(&root, "ABC-123", &[input.clone()], None).unwrap();
    assert!(p.ops.is_empty() && p.conflicts.is_empty(), "{:?} {:?}", p.ops, p.conflicts);
    assert_eq!(p.skipped.len(), 1);
}

#[test]
fn appending_a_new_part_does_not_inherit_or_drop_ltx() {
    for (anchor, incoming) in [
        ("ABC-123-CD1-U.mp4", "ABC-123-CD2-LTX.mp4"),
        ("ABC-123-CD1-LTX.mp4", "ABC-123-CD2-U.mp4"),
        ("ABC-123-CD1-LTX.mp4", "ABC-123-CD2-LTX-C.mp4"),
    ] {
        let t = tempfile::tempdir().unwrap();
        let (root, _) = library(t.path(), &[(anchor, b"one")]);
        let input = t.path().join(incoming);
        fs::write(&input, b"two").unwrap();
        let preview = append::preview(&root, "ABC-123", &[input], None).unwrap();
        assert_eq!(targets(&preview), [incoming]);
    }
}

#[test]
fn parts_keep_their_own_stem() {
    let t = tempfile::tempdir().unwrap();
    let (root, _) = library(t.path(), &[("ABC-123-CD1.mp4", b"one"), ("ABC-123-CD2.mp4", b"two")]);
    let input = t.path().join("ABC-123-CD1.mp4");
    fs::write(&input, b"better one").unwrap();
    let p = append::preview(&root, "ABC-123", &[input], None).unwrap();
    assert_eq!(targets(&p), ["ABC-123-CD1 - v2.mp4"]);
}

#[test]
fn import_plans_new_versions_unselected_with_a_notice() {
    use kiroku_core::{code::parse_code, organize::PlanOpts, pipeline};
    use std::collections::HashMap;
    let t = tempfile::tempdir().unwrap();
    let (root, dir) = library(t.path(), &[("ABC-123.mp4", b"original")]);
    let incoming = t.path().join("in");
    fs::create_dir_all(&incoming).unwrap();
    fs::write(incoming.join("ABC-123-C.mp4"), b"subtitled").unwrap();
    let scan = pipeline::scan(&[incoming.clone()], Some(&root), &kiroku_core::video_filter::VideoFilter::none(), &CancellationToken::new(), &mut |_| {});
    let item = &scan.items[0];
    let c = parse_code("ABC-123-C.mp4").unwrap();
    let meta = Metadata { code: "ABC-123".into(), ..Default::default() };
    let plans = pipeline::build_plans(&[(item, &c)], &HashMap::from([(meta.code.clone(), meta)]), &root, "{code}", PlanOpts::default());
    let p = &plans[0];
    assert_eq!(p.conflict, None);
    assert!(!p.selected, "新版本默认不勾选");
    assert_eq!(p.to, dir.join("ABC-123 - 中字.mp4"));
    assert!(p.notices.iter().any(|n| n.contains("新版本")), "{:?}", p.notices);
    assert!(matches!(&p.ops[..], [Op::MoveFile { .. }]));
}

#[test]
fn appended_ltx_with_subtitles_is_queryable_by_both_badges_until_rollback() {
    use kiroku_core::library::{FacetFilter, FacetKind, Library, Query};
    let temp = tempfile::tempdir().unwrap();
    let (root, dir) = library(temp.path(), &[("ABC-123.mp4", b"first edition")]);
    // Use the same root spelling as the canonical target returned by append.
    let root = root.canonicalize().unwrap();
    let index = Library::open(&root).unwrap();
    assert_eq!(index.reindex_dir(&dir).unwrap().as_deref(), Some("ABC-123"));
    let query = Query {
        filters: vec![
            FacetFilter { kind: FacetKind::Badge, value: "ltx".into() },
            FacetFilter { kind: FacetKind::Badge, value: "subtitle".into() },
            FacetFilter { kind: FacetKind::MultiVersion, value: "yes".into() },
        ],
        ..Default::default()
    };
    let source = temp.path().join("ABC-123-LTX-C.mkv");
    fs::write(&source, b"second edition").unwrap();
    let preview = append::preview(&root, "ABC-123", std::slice::from_ref(&source), None).unwrap();
    assert_eq!(targets(&preview), ["ABC-123 - 中字 LTX.mkv"]);
    assert_eq!(index.list(&query).unwrap().total, 0);
    let result = append::apply(&preview, &CancellationToken::new()).unwrap();
    assert!(result.failed.is_empty());
    assert_eq!(index.reindex_dir(&dir).unwrap().as_deref(), Some("ABC-123"));
    assert_eq!(index.list(&query).unwrap().total, 1);
    assert_eq!(index.get("ABC-123").unwrap().unwrap().files.len(), 2);
    let path = root.join(".kiroku").join(format!("journal-{}.json", result.journal_id));
    assert!(Journal::load(&path).unwrap().rollback().is_empty());
    assert!(!dir.join("ABC-123 - 中字 LTX.mkv").exists());
    assert!(source.exists());
    assert_eq!(index.reindex_dir(&dir).unwrap().as_deref(), Some("ABC-123"));
    assert_eq!(index.list(&query).unwrap().total, 0);
    assert_eq!(index.get("ABC-123").unwrap().unwrap().files.len(), 1);
    assert_eq!(fs::read(source).unwrap(), b"second edition");
    assert_eq!(fs::read(dir.join("ABC-123.mp4")).unwrap(), b"first edition");
}
