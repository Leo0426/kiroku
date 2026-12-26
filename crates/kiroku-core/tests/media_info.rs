use kiroku_core::media_info;
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};
use tokio_util::sync::CancellationToken;

const MP4: &[u8] = include_bytes!("fixtures/media/sample.mp4");
const MKV: &[u8] = include_bytes!("fixtures/media/sample.mkv");

#[test]
fn real_streams_are_independent_of_filename_and_unreadable_files_stay_unknown() {
    let root = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::new();
    for (file, bytes, dimensions, fps) in [
        ("SMPL-301-4K-LTX.mp4", MP4, (640, 360), 24.0),
        ("SMPL-301-8K.mkv", MKV, (1280, 720), 25.0),
    ] {
        let path = root.path().join(file);
        fs::write(&path, bytes).unwrap();
        let info = media_info::probe(&path, &cancel).unwrap();
        let video = &info.video[0];
        assert_eq!((video.width, video.height), dimensions);
        assert_eq!(video.codec, "AVC");
        assert_eq!(video.fps, Some(fps));
        assert_eq!(info.audio[0].channels, Some(2));
        assert_eq!(info.audio[0].sample_rate, Some(48000));
        assert_eq!(info.audio[0].language.as_deref(), Some("en"));
        assert_eq!(info.subtitles[0].language.as_deref(), Some("zh"));
        assert!((2950..=3100).contains(&info.duration_ms.unwrap()));
        assert_eq!(bytes, fs::read(path).unwrap());
    }
    let broken = root.path().join("SMPL-302-4K.mp4");
    fs::write(&broken, b"incomplete").unwrap();
    assert!(media_info::probe(&broken, &cancel).is_err());
    cancel.cancel();
    assert_eq!(
        media_info::probe(&broken, &cancel).unwrap_err().kind(),
        std::io::ErrorKind::Interrupted
    );
}

#[test]
fn a_large_sparse_file_with_metadata_at_the_end_does_not_require_reading_video_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.mp4");
    let at = |tag: &[u8]| MP4.windows(4).position(|b| b == tag).unwrap() - 4;
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(&MP4[..at(b"mdat")]).unwrap();
    let size = 5_u64 << 30;
    file.write_all(&1_u32.to_be_bytes()).unwrap();
    file.write_all(b"mdat").unwrap();
    file.write_all(&size.to_be_bytes()).unwrap();
    file.seek(SeekFrom::Start(at(b"mdat") as u64 + size))
        .unwrap();
    file.write_all(&MP4[at(b"moov")..]).unwrap();
    drop(file);
    let info = media_info::probe(&path, &CancellationToken::new()).unwrap();
    assert_eq!(info.video[0].width, 640);
    assert_eq!(info.audio[0].codec, "AAC");
    assert_eq!(info.subtitles.len(), 1);

    let path = dir.path().join("large.mkv");
    let mut buf = MKV.to_vec();
    let segment = buf
        .windows(4)
        .position(|b| b == b"\x18\x53\x80\x67")
        .unwrap()
        + 4;
    buf[segment..segment + 8]
        .copy_from_slice(&((1_u64 << 56) + size - segment as u64 - 8).to_be_bytes());
    fs::write(&path, buf).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(size)
        .unwrap();
    let info = media_info::probe(&path, &CancellationToken::new()).unwrap();
    assert_eq!(info.video[0].height, 720);
    assert_eq!(info.subtitles.len(), 1);
}

#[test]
fn inspect_two_versions_preview_then_save_or_undo_and_keep_unknown_xml() {
    use kiroku_core::{
        library::{FacetFilter, FacetKind, Library, Query},
        revision, Metadata,
    };
    let root = tempfile::tempdir().unwrap();
    let library = Library::open(root.path()).unwrap();
    let code = "SMPL-315";
    let dir = root.path().join(code);
    fs::create_dir(&dir).unwrap();
    let mut meta = Metadata {
        code: code.into(),
        asset_stem: Some(code.into()),
        ..Default::default()
    };
    meta.fields.runtime_min = Some(100);
    let original = serde_json::to_vec(&meta).unwrap();
    fs::write(dir.join("kiroku.json"), &original).unwrap();
    let xml =
        "<movie><custom>keep this</custom><fileinfo note=\"test\"><extra/></fileinfo></movie>";
    let nfo = dir.join("SMPL-315.nfo");
    fs::write(&nfo, xml).unwrap();
    let primary = dir.join("SMPL-315.mp4");
    let version = dir.join("SMPL-315-LTX.mkv");
    fs::write(&primary, MP4).unwrap();
    fs::write(&version, MKV).unwrap();
    fs::write(dir.join("SMPL-315-U.mp4"), b"bad").unwrap();
    let cancel = CancellationToken::new();
    let draft = || revision::capture(root.path(), &dir, code).unwrap();
    let preview = media_info::analyze(&draft(), false, &cancel).unwrap();
    assert_eq!(preview.after.media_info.len(), 2);
    assert_eq!(
        preview.after.media_info["SMPL-315-LTX.mkv"].video[0].height,
        720
    );
    assert_eq!(preview.after.fields.runtime_min, Some(100));
    assert!(preview
        .warnings
        .iter()
        .any(|s| s.contains("SMPL-315-U.mp4")));
    assert_eq!(fs::read(dir.join("kiroku.json")).unwrap(), original);
    let mut save = revision::apply(&preview).unwrap();
    assert!(save.error.is_none());
    assert_eq!(fs::read_to_string(&nfo).unwrap(), xml);
    library.reindex_dir(&dir).unwrap();
    let detail = library.get(code).unwrap().unwrap();
    assert_eq!(
        detail
            .files
            .iter()
            .filter(|f| f.media_info.is_some())
            .count(),
        2
    );
    for (kind, value) in [
        (FacetKind::Resolution, "1280×720"),
        (FacetKind::VideoCodec, "AVC"),
        (FacetKind::AudioCodec, "AAC"),
        (FacetKind::SubtitleTrack, "zh"),
    ] {
        assert_eq!(
            library
                .list(&Query {
                    filters: vec![FacetFilter {
                        kind,
                        value: value.into()
                    }],
                    ..Default::default()
                })
                .unwrap()
                .total,
            1
        );
    }
    // A second, NFO-only operation must not reserialize an externally formatted sidecar.
    let sidecar = dir.join("kiroku.json");
    let saved = fs::read(&sidecar).unwrap();
    let compact =
        serde_json::to_vec(&serde_json::from_slice::<serde_json::Value>(&saved).unwrap()).unwrap();
    fs::write(&sidecar, &compact).unwrap();
    let with_nfo = media_info::analyze(&draft(), true, &cancel).unwrap();
    assert!(with_nfo.changes.iter().any(|c| c.field == "streamdetails"));
    let mut nfo_save = revision::apply(&with_nfo).unwrap();
    assert!(nfo_save.error.is_none());
    assert_eq!(fs::read(&sidecar).unwrap(), compact);
    let written = fs::read_to_string(&nfo).unwrap();
    for text in [
        "<custom>keep this</custom>",
        "<fileinfo note=\"test\"><extra/>",
        "<width>640</width>",
        "<channels>2</channels>",
        "<language>zh</language>",
    ] {
        assert!(written.contains(text), "{written}");
    }
    assert!(!written.contains("<width>1280</width>"));
    let again = media_info::analyze(&draft(), true, &cancel).unwrap();
    assert!(again.changes.is_empty());
    assert!(nfo_save.journal.rollback().is_empty());
    assert_eq!(fs::read(&sidecar).unwrap(), compact);
    fs::write(&sidecar, &saved).unwrap();
    fs::write(&version, b"changed version").unwrap();
    library.reindex_dir(&dir).unwrap();
    let stale = library.get(code).unwrap().unwrap();
    assert_eq!(
        stale
            .files
            .iter()
            .filter(|f| f.media_info.is_some())
            .count(),
        1
    );
    let query = Query {
        filters: vec![FacetFilter {
            kind: FacetKind::Resolution,
            value: "1280×720".into(),
        }],
        ..Default::default()
    };
    assert_eq!(library.list(&query).unwrap().total, 0);
    assert!(save.journal.rollback().is_empty());
    fs::write(&version, MKV).unwrap();
    assert_eq!(fs::read_to_string(&nfo).unwrap(), xml);
    assert_eq!(fs::read(dir.join("kiroku.json")).unwrap(), original);
    let stale = media_info::analyze(&draft(), true, &cancel).unwrap();
    fs::write(version, b"replaced").unwrap();
    assert!(revision::apply(&stale).is_err());
    assert_eq!(fs::read_to_string(&nfo).unwrap(), xml);
}

#[test]
fn measured_filename_tokens_are_opt_in_and_do_not_change_ltx_or_directory_grouping() {
    use kiroku_core::{pipeline, settings::Settings, template, Metadata};
    let root = tempfile::tempdir().unwrap();
    let library = root.path().join("library");
    fs::create_dir(&library).unwrap();
    let source = root.path().join("incoming");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("SMPL-801-LTX.mp4"), MP4).unwrap();
    fs::write(source.join("SMPL-802.mp4"), b"incomplete").unwrap();
    let mut settings = Settings::default();
    settings.scan.min_video_mb = 0;
    let scan = pipeline::scan(
        &[source],
        Some(&library),
        &settings.video_filter(),
        &CancellationToken::new(),
        &mut |_| {},
    );
    let pairs = scan
        .items
        .iter()
        .map(|it| (it, it.code.as_ref().unwrap()))
        .collect::<Vec<_>>();
    let metas = pairs
        .iter()
        .map(|(_, c)| {
            (
                c.id.clone(),
                Metadata {
                    code: c.id.clone(),
                    ..Default::default()
                },
            )
        })
        .collect();
    let file = "{code}[-{version?}][ - {resolution?}][ - {vcodec?|AVC=H264}][ - {acodec?}]";
    assert!(template::validate_template(file, true).is_ok());
    assert!(template::validate_template(file, false).is_err());
    let mut opts = settings.plan_opts();
    opts.file_template = file.into();
    let planned = pipeline::build_plans(&pairs, &metas, &library, "{code}", opts);
    assert!(planned.iter().all(|p| p.selected));
    assert!(planned
        .iter()
        .any(|p| p.to.ends_with("SMPL-801-LTX - 640x360 - H264 - AAC.mp4")));
    let bad = planned.iter().find(|p| p.code == "SMPL-802").unwrap();
    assert!(bad.to.ends_with("SMPL-802.mp4"));
    assert!(bad.notices.iter().any(|s| s.contains("实测参数")));
    let regular = pipeline::build_plans(&pairs, &metas, &library, "{code}", settings.plan_opts());
    assert!(regular
        .iter()
        .all(|p| p.notices.iter().all(|s| !s.contains("实测参数"))));
}

#[test]
fn transport_duration_is_in_seconds_and_only_valid_for_a_complete_recording() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("SMPL-401.ts");
    let ts = include_bytes!("fixtures/media/sample.ts");
    fs::write(&path, ts).unwrap();
    let cancel = CancellationToken::new();
    let info = media_info::probe(&path, &cancel).unwrap();
    assert_eq!(info.container, "MPEG-TS");
    assert!((1900..=2150).contains(&info.duration_ms.unwrap()));
    // Repeated samples only simulate a long transport stream. Its prefix
    // cannot establish the total playback time.
    fs::write(&path, ts.repeat(64)).unwrap();
    let large = media_info::probe(&path, &cancel).unwrap();
    assert_eq!(large.video[0].width, 320);
    assert_eq!(large.duration_ms, None);
    assert_eq!(large.bit_rate, None);
}

#[test]
fn windows_media_reads_only_bounded_header_objects_and_subtracts_preroll() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("SMPL-402.wmv");
    let sample = include_bytes!("fixtures/media/sample.wmv");
    fs::write(&path, sample).unwrap();
    let cancel = CancellationToken::new();
    let info = media_info::probe(&path, &cancel).unwrap();
    assert_eq!(info.container, "Windows Media");
    assert_eq!(info.video[0].codec, "WMV2");
    assert_eq!((info.video[0].width, info.video[0].height), (320, 240));
    assert_eq!(info.audio[0].codec, "WMA2");
    assert_eq!(info.audio[0].channels, Some(2));
    assert_eq!(info.audio[0].sample_rate, Some(48000));
    assert!((1000..=1100).contains(&info.duration_ms.unwrap()));
    for offset in [16, 46] {
        let mut corrupt = sample.to_vec();
        corrupt[offset..offset + 8].fill(255);
        fs::write(&path, corrupt).unwrap();
        assert!(media_info::probe(&path, &cancel).is_err());
    }
    fs::write(&path, &sample[..300]).unwrap();
    assert!(media_info::probe(&path, &cancel).is_err());
}
