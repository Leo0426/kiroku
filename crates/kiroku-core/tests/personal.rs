use kiroku_core::{
    batch_edit::BatchEdit,
    library::{CsvColumn, CsvOptions, FacetFilter, FacetKind, Library, Query},
    revision, Metadata,
};
use serde_json::json;
use std::fs;

#[test]
fn watch_status_rating_and_notes_survive_reindex_and_undo_without_touching_nfo() {
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path()).unwrap();
    for code in ["SMPL-201", "SMPL-202"] {
        let dir = root.path().join(code);
        fs::create_dir(&dir).unwrap();
        let mut m = Metadata {
            code: code.into(),
            ..Default::default()
        };
        m.fields.title = Some("Sample".into());
        let original = serde_json::to_vec(&m).unwrap();
        assert!(!String::from_utf8_lossy(&original).contains("personal"));
        fs::write(dir.join("kiroku.json"), original).unwrap();
        fs::write(dir.join(format!("{code}.mp4")), b"video").unwrap();
        library.reindex_dir(&dir).unwrap();
    }
    let query = |kind, value: &str| Query {
        filters: vec![FacetFilter {
            kind,
            value: value.into(),
        }],
        ..Default::default()
    };
    let unwatched = query(FacetKind::Watched, "no");
    assert_eq!(library.list(&unwatched).unwrap().total, 2);
    let code = "SMPL-201";
    let dir = root.path().join(code);
    let patch =
        |rating: i32| json!({"personal":{"watched":true,"rating":rating,"note":"Local note"}});
    for invalid in [
        patch(0),
        patch(11),
        json!({"personal":{"note":"x".repeat(4097)}}),
    ] {
        assert!(revision::preview(root.path(), &dir, code, invalid).is_err());
    }
    let preview = revision::preview(root.path(), &dir, code, patch(8)).unwrap();
    assert_eq!(preview.changes.len(), 1);
    assert_eq!(preview.changes[0].field, "personal");
    let mut saved = revision::apply(&preview).unwrap();
    assert!(saved.error.is_none());
    assert!(!preview.nfo_path.exists(), "no NFO should be created");
    library.reindex_dir(&dir).unwrap();
    let detail = library.get(code).unwrap().unwrap();
    assert!(detail.card.watched);
    assert_eq!(detail.card.personal_rating, Some(8));
    assert_eq!(detail.card.score, None);
    assert!(!kiroku_core::nfo::to_nfo(&detail.meta).contains("Local note"));
    assert_eq!(library.list(&unwatched).unwrap().total, 1);
    assert_eq!(
        library
            .list(&query(FacetKind::PersonalRating, "8"))
            .unwrap()
            .total,
        1
    );
    assert_eq!(
        library
            .overview(&query(FacetKind::Watched, "yes"))
            .unwrap()
            .movies,
        1
    );
    let export = |options: CsvOptions| {
        let mut out = Vec::new();
        let cancel = tokio_util::sync::CancellationToken::new();
        library
            .export_csv_with(
                &Query::default(),
                &options,
                &mut out,
                &cancel,
                &mut |_, _| {},
            )
            .unwrap();
        String::from_utf8(out).unwrap()
    };
    let standard = export(CsvOptions::default());
    assert!(!standard.contains("观看状态") && !standard.contains("个人评分"));
    assert!(!standard.contains("Local note"));
    let selected = export(CsvOptions {
        columns: vec![
            CsvColumn::Code,
            CsvColumn::Watched,
            CsvColumn::PersonalRating,
        ],
        codes: None,
    });
    assert!(selected.contains(r#""SMPL-201","已看","8""#), "{selected}");
    assert!(selected.contains(r#""SMPL-202","未看","""#), "{selected}");
    assert!(!selected.contains("Local note"));
    let clear = BatchEdit::Watched { watched: false }
        .apply_to(&detail.meta)
        .unwrap();
    assert_eq!(clear.personal.note, "Local note");
    assert_eq!(clear.personal.rating, Some(8));
    assert!(!clear.personal.watched);
    assert!(saved.journal.rollback().is_empty());
    library.reindex_dir(&dir).unwrap();
    assert_eq!(library.list(&unwatched).unwrap().total, 2);
    let nfo = dir.join("movie.nfo");
    let bytes = b"<movie><title>Unrelated</title><custom>keep</custom></movie>";
    fs::write(&nfo, bytes).unwrap();
    let p = revision::preview(root.path(), &dir, code, patch(8)).unwrap();
    assert!(revision::apply(&p).unwrap().error.is_none());
    assert_eq!(fs::read(&nfo).unwrap(), bytes);
    let clear = revision::preview(
        root.path(),
        &dir,
        code,
        json!({"personal":{"watched":false,"rating":null,"note":""}}),
    )
    .unwrap();
    assert!(revision::apply(&clear).unwrap().error.is_none());
    assert!(!fs::read_to_string(dir.join("kiroku.json"))
        .unwrap()
        .contains("personal"));
}
