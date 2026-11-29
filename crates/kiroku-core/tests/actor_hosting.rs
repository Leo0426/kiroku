use kiroku_core::{actor_hosting::{self, Config}, metadata::{Actor, Gender}, nfo, revision, settings::Settings, Metadata};
use std::{fs, io::{Cursor, Read, Write}};
use tokio_util::sync::CancellationToken;

fn fixture() -> (tempfile::TempDir, tempfile::TempDir, Metadata, Settings) {
    let root = tempfile::tempdir().unwrap(); let cache = tempfile::tempdir().unwrap();
    let dir = root.path().join("SMPL-001"); fs::create_dir(&dir).unwrap();
    let mut meta = Metadata { code: "SMPL-001".into(), ..Default::default() };
    meta.fields.actors = vec![Actor::new("Performer A", Gender::Female).with_thumb("http://127.0.0.1:1/image.jpg")];
    let settings = Settings { actor_hosting: Config { enabled:true, directory:cache.path().to_str().unwrap().into(), base_url:"http://nas.home.arpa:8088/actors".into() }, ..Default::default() };
    (root, cache, meta, settings)
}
fn write_meta(root: &std::path::Path, meta:&Metadata) {
    let dir=root.join(&meta.code);
    fs::write(dir.join("kiroku.json"),serde_json::to_vec(meta).unwrap()).unwrap();
    fs::write(dir.join("movie.nfo"),nfo::to_nfo(meta).replace("</movie>","<custom>untouched</custom></movie>")).unwrap();
}
fn server() -> (String, std::thread::JoinHandle<()>) {
    let l=std::net::TcpListener::bind("127.0.0.1:0").unwrap();let addr=l.local_addr().unwrap();
    let thread=std::thread::spawn(move||{
        let(mut s,_)=l.accept().unwrap();s.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut req=[0;4096];let n=s.read(&mut req).unwrap();assert!(String::from_utf8_lossy(&req[..n]).to_lowercase().contains("referer: http://127.0.0.1/"));
        let mut png=Cursor::new(Vec::new());image::DynamicImage::new_rgb8(3,3).write_to(&mut png,image::ImageFormat::Png).unwrap();let bytes=png.into_inner();
        write!(s,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();s.write_all(&bytes).unwrap();
    });(format!("http://{addr}/image.jpg"),thread)
}

#[tokio::test]
async fn preview_publish_rehost_and_rollback_preserve_sources_and_shared_cache() {
    let(root,cache,mut meta,mut settings)=fixture();let(url,thread)=server();meta.fields.actors[0].thumb=Some(url.clone());
    write_meta(root.path(),&meta);let dir=root.path().join(&meta.code);let old_nfo=fs::read(dir.join("movie.nfo")).unwrap();let old_side=fs::read(dir.join("kiroku.json")).unwrap();
    let capture=revision::capture(root.path(),&dir,&meta.code).unwrap();
    let(after,plan,warnings)=actor_hosting::prepare(&meta,&settings,&CancellationToken::new()).await.unwrap();thread.join().unwrap();
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(),0,"preview must not write");
    assert_eq!(after.fields.actors,meta.fields.actors,"source URL remains intact");
    let hosted=&after.hosted_actor_images[&url];assert!(hosted.url.starts_with("http://nas.home.arpa:8088/actors/"));
    let preview=capture.prepare_after(after.clone()).unwrap().with_actor_cache(plan,warnings).unwrap();
    let prepared_png = preview.cached_avatar(&url).unwrap();
    assert!(image::load_from_memory(prepared_png).is_ok());
    assert!(actor_hosting::cached_avatar(&after,&url,&settings.actor_hosting).unwrap().is_none());
    let mut out=revision::apply(&preview).unwrap();assert!(out.error.is_none());
    assert!(cache.path().join(&hosted.file).exists());let xml=fs::read_to_string(dir.join("movie.nfo")).unwrap();assert!(xml.contains(&hosted.url));assert!(xml.contains("<custom>untouched</custom>"));
    assert_eq!(actor_hosting::cached_avatar(&after,&url,&settings.actor_hosting).unwrap().as_deref(),Some(prepared_png));
    // Origin server is gone: changing the hostname must reuse the verified local cache.
    settings.actor_hosting.base_url="http://new-nas.home.arpa/images/".into();
    let(rehosted,_,_)=actor_hosting::prepare(&after,&settings,&CancellationToken::new()).await.unwrap();
    assert!(rehosted.hosted_actor_images[&url].url.starts_with("http://new-nas.home.arpa/images/"));
    assert!(out.journal.rollback().is_empty());assert_eq!(fs::read(dir.join("movie.nfo")).unwrap(),old_nfo);assert_eq!(fs::read(dir.join("kiroku.json")).unwrap(),old_side);
    assert!(cache.path().join(&hosted.file).exists(),"rollback must retain shared cache");
}

#[tokio::test]
#[ignore = "requires explicit NAS SSH host/local/remote test root variables"]
async fn publish_and_undo_on_mapped_nas() {
    use kiroku_core::nas_ops;
    use std::path::PathBuf;

    let local = PathBuf::from(std::env::var_os("KIROKU_NAS_TEST_ROOT").unwrap());
    let remote = PathBuf::from(std::env::var_os("KIROKU_NAS_REMOTE_ROOT").unwrap());
    let test = tempfile::Builder::new().prefix(".kiroku-avatar-test-").tempdir_in(local).unwrap();
    nas_ops::configure(Some(nas_ops::Config {
        host: std::env::var("KIROKU_NAS_SSH_HOST").unwrap(),
        local_root: test.path().into(),
        remote_root: remote.join(test.path().file_name().unwrap()),
    })).unwrap();
    let (_root, _cache, mut meta, mut settings) = fixture();
    let library = test.path().join("library");
    let cache = test.path().join("avatars");
    let dir = library.join(&meta.code);
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(&cache).unwrap();
    settings.actor_hosting.directory = cache.to_str().unwrap().into();
    let (url, server) = server();
    meta.fields.actors[0].thumb = Some(url.clone());
    write_meta(&library, &meta);
    let original = fs::read(dir.join("movie.nfo")).unwrap();

    let mut batch = actor_hosting::Batch::new(settings, false).unwrap();
    let capture = revision::capture(&library, &dir, &meta.code).unwrap();
    let (_, preview) = batch.prepare(capture, &CancellationToken::new()).await.unwrap();
    let preview = preview.unwrap();
    server.join().unwrap();
    let cached = &preview.after.hosted_actor_images[&url];
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    let mut outcome = revision::apply(&preview).unwrap();
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(fs::read(cache.join(&cached.file)).unwrap(), preview.cached_avatar(&url).unwrap());
    assert!(fs::read_to_string(dir.join("movie.nfo")).unwrap().contains(&cached.url));
    assert!(outcome.journal.rollback().is_empty());
    assert_eq!(fs::read(dir.join("movie.nfo")).unwrap(), original);
    assert_eq!(fs::read_dir(cache).unwrap().count(), 1);
}

#[tokio::test]
async fn stale_metadata_missing_mount_and_corrupt_cache_never_overwrite() {
    let(root,cache,mut meta,settings)=fixture();let(url,thread)=server();meta.fields.actors[0].thumb=Some(url);write_meta(root.path(),&meta);
    let dir=root.path().join(&meta.code);let captured=revision::capture(root.path(),&dir,&meta.code).unwrap();
    let(after,plan,warnings)=actor_hosting::prepare(&meta,&settings,&CancellationToken::new()).await.unwrap();thread.join().unwrap();
    let preview=captured.prepare_after(after.clone()).unwrap().with_actor_cache(plan.clone(),warnings).unwrap();
    fs::write(dir.join("movie.nfo"),b"external edit").unwrap();assert!(revision::apply(&preview).is_err());assert_eq!(fs::read_dir(cache.path()).unwrap().count(),0);
    let file=&after.hosted_actor_images.values().next().unwrap().file;fs::write(cache.path().join(file),b"corrupt").unwrap();assert!(plan.publish().is_err());assert_eq!(fs::read(cache.path().join(file)).unwrap(),b"corrupt");
    fs::remove_file(cache.path().join(file)).unwrap();fs::remove_dir(cache.path()).unwrap();assert!(plan.publish().is_err());assert!(!cache.path().exists());
    assert!(actor_hosting::prepare(&meta,&settings,&CancellationToken::new()).await.is_err());assert!(!cache.path().exists());
}

#[test]
fn config_rejects_credentials_queries_and_non_http_urls_and_old_settings_load() {
    let(_,_,_,mut settings)=fixture();
    for url in ["file:///tmp/images", "http://user:secret@nas/images", "http://nas/images?token=x", "http://nas/#x"] {settings.actor_hosting.base_url=url.into();assert!(settings.validate().is_err());}
    let mut json=serde_json::to_value(Settings::default()).unwrap();json.as_object_mut().unwrap().remove("actor_hosting");let old:Settings=serde_json::from_value(json).unwrap();assert!(!old.actor_hosting.enabled);
}

#[tokio::test]
async fn cancelled_preview_does_not_publish() {
    let(root,cache,meta,settings)=fixture();write_meta(root.path(),&meta);
    let cancel=CancellationToken::new();cancel.cancel();
    assert!(actor_hosting::prepare(&meta,&settings,&cancel).await.unwrap_err().to_string().contains("已取消"));
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(),0);
}

#[tokio::test]
async fn batch_reuses_one_download_and_each_movie_can_be_undone() {
    let (root, cache, mut first, settings) = fixture();
    let (url, server) = server();
    first.fields.actors[0].thumb = Some(url.clone());
    let mut second = first.clone();
    second.code = "SMPL-002".into();
    fs::create_dir(root.path().join(&second.code)).unwrap();
    write_meta(root.path(), &first);
    write_meta(root.path(), &second);

    let mut batch = actor_hosting::Batch::new(settings, false).unwrap();
    let cancel = CancellationToken::new();
    let mut previews = vec![];
    for meta in [&first, &second] {
        let dir = root.path().join(&meta.code);
        let captured = revision::capture(root.path(), &dir, &meta.code).unwrap();
        let (summary, preview) = batch.prepare(captured, &cancel).await.unwrap();
        assert_eq!(summary.ready, 1);
        assert!(!fs::read_to_string(dir.join("movie.nfo")).unwrap().contains("nas.home.arpa"));
        previews.push(preview.unwrap());
    }
    server.join().unwrap();
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    let journals: Vec<_> = previews.iter().map(|preview| {
        let result = revision::apply(preview).unwrap();
        assert!(result.error.is_none());
        assert!(fs::read_to_string(&preview.nfo_path).unwrap().contains("nas.home.arpa"));
        result.journal
    }).collect();
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 1);
    for mut journal in journals.into_iter().rev() {
        assert!(journal.rollback().is_empty());
    }
    for meta in [first, second] {
        assert!(fs::read_to_string(root.path().join(meta.code).join("movie.nfo")).unwrap().contains(&url));
    }
}

#[tokio::test]
async fn batch_backfill_adds_only_matched_thumbnails_to_existing_cast() {
    let (root, _cache, mut meta, mut settings) = fixture();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}");
    settings.sources.iter_mut().find(|s| s.id == "javbus").unwrap().base = base.clone();
    settings.min_interval_secs = 0;
    let serve = std::thread::spawn(move || {
        use std::time::{Duration, Instant};
        listener.set_nonblocking(true).unwrap();
        let limit = Instant::now() + Duration::from_secs(7);
        let mut served = 0;
        while served < 2 && Instant::now() < limit {
            let (mut socket, _) = match listener.accept() {
                Ok(value) => value,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut header = [0; 4096];
            let read = socket.read(&mut header).unwrap();
            let request = String::from_utf8_lossy(&header[..read]);
            let mut bytes = Cursor::new(Vec::new());
            if request.starts_with("GET /ABC-001 ") {
                bytes = Cursor::new(include_bytes!("fixtures/javbus/detail_ABC-001.html").to_vec());
            } else if request.starts_with("GET /pics/actress/p1_a.jpg ") {
                image::DynamicImage::new_rgb8(3, 3).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            } else {
                panic!("unexpected request target");
            }
            let content = bytes.into_inner();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",content.len()).unwrap();
            socket.write_all(&content).unwrap();
            served += 1;
        }
        served
    });
    fs::rename(root.path().join(&meta.code), root.path().join("ABC-001")).unwrap();
    meta.code = "ABC-001".into();
    meta.fields.title = Some("Local title".into());
    meta.fields.actors = vec![
        Actor::new("Performer A", Gender::Unknown),
        Actor::new("Only local", Gender::Unknown),
    ];
    write_meta(root.path(), &meta);
    let captured = revision::capture(root.path(), &root.path().join(&meta.code), &meta.code).unwrap();
    let mut batch = actor_hosting::Batch::new(settings, true).unwrap();
    let (summary, preview) = batch.prepare(captured, &CancellationToken::new()).await.unwrap();
    assert_eq!(summary.ready, 1);
    let preview = preview.unwrap();
    assert_eq!(preview.after.fields.title, meta.fields.title);
    assert_eq!(preview.after.fields.actors, vec![
        Actor::new("Performer A", Gender::Unknown).with_thumb(&format!("{base}/pics/actress/p1_a.jpg")),
        Actor::new("Only local", Gender::Unknown),
    ]);
    assert_eq!(serve.join().unwrap(), 2);
}

#[tokio::test]
async fn batch_backfill_requires_an_unambiguous_cast_and_respects_the_actor_lock() {
    use kiroku_core::metadata::{PartialMetadata, SourceSnapshot};

    let (root, cache, mut meta, settings) = fixture();
    let cfg = settings.sources.iter().find(|s| s.id == "javbus").unwrap();
    let code = kiroku_core::parse_code(&meta.code).unwrap();
    let mut fields = PartialMetadata {
        source_url: Some(format!("{}/{}", cfg.base, code.search_key())),
        actors: vec![
            Actor::new("Performer A", Gender::Unknown).with_thumb("http://127.0.0.1:1/a.png"),
            Actor::new("Performer A", Gender::Unknown).with_thumb("http://127.0.0.1:1/b.png"),
        ],
        ..Default::default()
    };
    meta.fields.actors = vec![Actor::new("Performer A", Gender::Unknown)];
    let snapshot = SourceSnapshot::configured(&code, cfg, settings.proxy_for(cfg), &fields);
    meta.raw_sources.insert("javbus".into(), snapshot);
    write_meta(root.path(), &meta);
    let dir = root.path().join(&meta.code);
    let capture = || revision::capture(root.path(), &dir, &meta.code).unwrap();
    let cancel = CancellationToken::new();
    let mut batch = actor_hosting::Batch::new(settings.clone(), true).unwrap();
    let (summary, preview) = batch.prepare(capture(), &cancel).await.unwrap();
    assert!(preview.is_none());
    assert_eq!(summary.missing, 1);
    assert!(summary.warnings.iter().any(|warning| warning.contains("同名")));

    let (url, server) = server();
    fields.actors = vec![Actor::new("Performer B", Gender::Unknown).with_thumb(url)];
    meta.fields.actors.clear();
    meta.locked_fields.insert("actors".into());
    let snapshot = SourceSnapshot::configured(&code, cfg, settings.proxy_for(cfg), &fields);
    meta.raw_sources.insert("javbus".into(), snapshot);
    write_meta(root.path(), &meta);
    let (summary, preview) = batch.prepare(capture(), &cancel).await.unwrap();
    assert!(summary.needs_cast && preview.is_none());

    meta.locked_fields.remove("actors");
    write_meta(root.path(), &meta);
    let (summary, preview) = batch.prepare(capture(), &cancel).await.unwrap();
    assert_eq!(summary.new_cast, ["Performer B"]);
    assert_eq!(summary.ready, 1);
    let preview = preview.unwrap();
    assert_eq!(preview.after.fields.actors, fields.actors);
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    server.join().unwrap();
}

#[tokio::test]
async fn batch_keeps_a_failed_source_out_of_the_published_images() {
    let (root, cache, mut meta, settings) = fixture();
    let (url, server) = server();
    let unavailable = "http://127.0.0.1:1/missing.png";
    meta.fields.actors = vec![
        Actor::new("Performer A", Gender::Unknown).with_thumb(unavailable),
        Actor::new("Performer B", Gender::Unknown).with_thumb(url.clone()),
    ];
    write_meta(root.path(), &meta);
    let dir = root.path().join(&meta.code);
    let captured = revision::capture(root.path(), &dir, &meta.code).unwrap();
    let mut batch = actor_hosting::Batch::new(settings, false).unwrap();
    let (summary, preview) = batch.prepare(captured, &CancellationToken::new()).await.unwrap();
    server.join().unwrap();
    assert_eq!((summary.ready, summary.missing), (1, 1));
    assert!(summary.warnings.iter().any(|warning| warning.contains("Performer A")));
    let preview = preview.unwrap();
    assert!(!preview.after.hosted_actor_images.contains_key(unavailable));
    assert_eq!(preview.after.fields.actors, meta.fields.actors);
    assert!(revision::apply(&preview).unwrap().error.is_none());
    assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 1);
    let nfo = fs::read_to_string(&preview.nfo_path).unwrap();
    assert!(nfo.contains(unavailable));
    assert!(nfo.contains(&preview.after.hosted_actor_images[&url].url));
}
