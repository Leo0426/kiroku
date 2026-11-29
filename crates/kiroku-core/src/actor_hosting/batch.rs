use super::{CachePlan, HostedImage, download_picture, existing};
use crate::{
    Metadata, actor_image,
    journal::replacement::digest,
    metadata::Actor,
    pipeline::{RootGuard, Scraper},
    revision,
    settings::Settings,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use unicode_normalization::UnicodeNormalization;

const SOURCES: &[&str] = &["javbus", "avbase"];

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieSummary {
    pub code: String,
    pub local: usize,
    pub hosted: usize,
    pub ready: usize,
    pub missing: usize,
    pub needs_cast: bool,
    pub new_cast: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct Image {
    hosted: HostedImage,
    bytes: Arc<[u8]>,
}

/// One shareable download result per source URL for the lifetime of a preview.
pub struct Batch {
    settings: Settings,
    directory: PathBuf,
    guard: RootGuard,
    downloads: BTreeMap<String, Result<Image, String>>,
    scraper: Option<Scraper>,
}

impl Batch {
    pub fn new(settings: Settings, find_sources: bool) -> io::Result<Self> {
        if !settings.actor_hosting.enabled {
            return Err(io::Error::other(
                "请先在设置 → 媒体服务器中启用演员头像托管",
            ));
        }
        settings
            .actor_hosting
            .validate()
            .map_err(io::Error::other)?;
        let directory = PathBuf::from(&settings.actor_hosting.directory);
        let guard = RootGuard::capture(&directory, false)
            .map_err(|e| io::Error::other(format!("头像保存目录不可用：{e}")))?;
        let scraper = if find_sources {
            let mut selected = settings.clone();
            selected
                .sources
                .retain(|source| SOURCES.contains(&source.id.as_str()));
            selected.ai = Default::default();
            Some(Scraper::new(selected).map_err(io::Error::other)?)
        } else {
            None
        };
        Ok(Self {
            settings,
            directory,
            guard,
            downloads: BTreeMap::new(),
            scraper,
        })
    }

    pub async fn prepare(
        &mut self,
        captured: revision::Preview,
        cancel: &CancellationToken,
    ) -> io::Result<(MovieSummary, Option<revision::Preview>)> {
        self.guard.verify()?;
        let mut after = captured.before.clone();
        let mut summary = MovieSummary {
            code: captured.code.clone(),
            ..Default::default()
        };
        summary.needs_cast = after.fields.actors.is_empty();
        let local_names = after
            .fields
            .actors
            .iter()
            .filter(|actor| {
                crate::supplement::local_avatar_path(&captured.dir, &actor.name)
                    .ok()
                    .flatten()
                    .is_some()
            })
            .map(|actor| actor.name.clone())
            .collect::<BTreeSet<_>>();
        if let Some(scraper) = &self.scraper {
            if !after.locked_fields.contains("actors")
                && (summary.needs_cast
                    || after.fields.actors.iter().any(|actor| {
                        usable_url(actor).is_none() && !local_names.contains(&actor.name)
                    }))
            {
                self.find_missing(scraper, &mut after, &local_names, &mut summary, cancel)
                    .await;
            }
        }
        let mut files = BTreeMap::new();
        for (index, actor) in after.fields.actors.iter_mut().enumerate() {
            crate::append::check_cancel(cancel)?;
            let local = local_names.contains(&actor.name);
            summary.local += usize::from(local);
            let Some(source) = usable_url(actor) else {
                summary.missing += usize::from(!local);
                continue;
            };
            let original = captured
                .before
                .fields
                .actors
                .get(index)
                .and_then(|a| a.thumb.as_ref());
            if let Some(record) = after.hosted_actor_images.get(source) {
                match existing(&self.directory, &record.file) {
                    Ok(Some(bytes)) => {
                        let public_url = self.settings.actor_hosting.public_url(&record.file)?;
                        let image = Image {
                            hosted: HostedImage {
                                file: record.file.clone(),
                                url: public_url.clone(),
                            },
                            bytes: bytes.into(),
                        };
                        if !self.downloads.get(source).is_some_and(Result::is_ok) {
                            self.downloads.insert(source.into(), Ok(image.clone()));
                        }
                        if public_url == record.url {
                            summary.hosted += 1;
                        } else {
                            files.insert(image.hosted.file.clone(), image.bytes);
                            after
                                .hosted_actor_images
                                .insert(source.into(), image.hosted);
                            summary.ready += 1;
                        }
                        continue;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        summary.warnings.push(format!("{}：{error}", actor.name));
                        summary.missing += usize::from(!local);
                        actor.thumb = original.cloned();
                        continue;
                    }
                }
            }
            if !self.downloads.contains_key(source) {
                let loaded = self
                    .download(source, cancel)
                    .await
                    .map_err(|e| e.to_string());
                crate::append::check_cancel(cancel)?;
                self.downloads.insert(source.into(), loaded);
            }
            match &self.downloads[source] {
                Ok(image) => {
                    after
                        .hosted_actor_images
                        .insert(source.into(), image.hosted.clone());
                    files.insert(image.hosted.file.clone(), image.bytes.clone());
                    summary.ready += 1;
                }
                Err(error) => {
                    summary.warnings.push(format!("{}：{error}", actor.name));
                    summary.missing += usize::from(!local);
                    actor.thumb = original.cloned();
                }
            }
        }
        crate::append::check_cancel(cancel)?;
        if files.is_empty() && captured.before.fields.actors == after.fields.actors {
            return Ok((summary, None));
        }
        if summary.needs_cast && !after.fields.actors.is_empty() {
            let projection =
                crate::names::project_fields(&after, &self.settings.name_rules, &["actors"])
                    .map_err(io::Error::other)?;
            after = projection.metadata;
            summary.new_cast = after.fields.actors.iter().map(|a| a.name.clone()).collect();
        } else {
            update_name_projection(&captured.before, &mut after, &self.settings)?;
        }
        let has_files = !files.is_empty();
        let cache = CachePlan {
            directory: self.directory.clone(),
            guard: self.guard.clone(),
            files,
        };
        let preview = tokio::task::spawn_blocking(move || {
            let preview = captured.prepare_after(after)?;
            if has_files {
                preview.with_actor_cache(cache, Vec::new())
            } else {
                Ok(preview)
            }
        })
        .await
        .map_err(io::Error::other)??;
        Ok((summary, Some(preview)))
    }

    async fn download(&self, source: &str, cancel: &CancellationToken) -> io::Result<Image> {
        let bytes = tokio::time::timeout(
            Duration::from_secs(20),
            download_picture(&self.settings, source, cancel),
        )
        .await
        .map_err(|_| io::Error::other("头像下载超时"))??;
        let file = format!("{}.png", digest(&bytes));
        let url = self.settings.actor_hosting.public_url(&file)?;
        Ok(Image {
            hosted: HostedImage { file, url },
            bytes: bytes.into(),
        })
    }

    async fn find_missing(
        &self,
        scraper: &Scraper,
        after: &mut Metadata,
        local: &BTreeSet<String>,
        summary: &mut MovieSummary,
        cancel: &CancellationToken,
    ) {
        let Some(code) = crate::parse_code(&after.code) else {
            summary
                .warnings
                .push("无法识别番号，请手动核对演员来源".into());
            return;
        };
        let cached = after
            .raw_sources
            .iter()
            .filter(|(site, snapshot)| {
                SOURCES.contains(&site.as_str())
                    && snapshot
                        .fields
                        .actors
                        .iter()
                        .any(|a| usable_url(a).is_some())
            })
            .map(|(site, snapshot)| (site.clone(), snapshot.clone()))
            .collect();
        let raw = match scraper
            .scrape_cached(&code, &cached, false, cancel, &|_| {})
            .await
        {
            Ok(raw) => raw,
            Err(_) => {
                summary
                    .warnings
                    .push("没有取得适用的演员来源，请检查数据源或稍后重试".into());
                return;
            }
        };
        let route = self.settings.chains_for(code.content_type).route;
        let leads = route.iter().filter_map(|site| {
            let snapshot = raw.raw_sources.get(site)?;
            if raw.scrape_notes.iter().any(|note| note.contains(site))
                || (site == "javbus" && !snapshot.fields.source_url.as_deref().is_some_and(|url| {
                    reqwest::Url::parse(url).ok()
                        .and_then(|u| u.path_segments()?.filter(|part| !part.is_empty()).next_back().map(str::to_owned))
                        .is_some_and(|id| crate::code::search_key(&id).eq_ignore_ascii_case(&code.search_key()))
                }))
                || matches!((&after.fields.release_date, &snapshot.fields.release_date), (Some(a), Some(b)) if a != b) {
                return None;
            }
            Some((site, snapshot))
        }).collect::<Vec<_>>();
        if leads.is_empty() {
            summary
                .warnings
                .push("来源番号或发行日期无法确认，请手动核对".into());
            return;
        }
        if after.fields.actors.is_empty() {
            for (site, snapshot) in leads {
                let mut actors = snapshot.fields.actors.clone();
                let mut seen = BTreeSet::new();
                if actors.is_empty()
                    || actors.iter().any(|a| {
                        a.name.trim().is_empty() || !seen.insert(actor_key(&a.name, &self.settings))
                    })
                {
                    continue;
                }
                for actor in &mut actors {
                    if usable_url(actor).is_none() {
                        actor.thumb = None;
                    }
                }
                after.fields.actors = actors;
                after.provenance.insert("actors".into(), site.clone());
                return;
            }
            summary.warnings.push("没有可确认的演员名单".into());
            return;
        }
        let keys = after
            .fields
            .actors
            .iter()
            .map(|a| actor_key(&a.name, &self.settings))
            .collect::<Vec<_>>();
        for (actor, key) in after.fields.actors.iter_mut().zip(&keys) {
            if usable_url(actor).is_some() || local.contains(&actor.name) {
                continue;
            }
            let mut urls = BTreeSet::new();
            let mut ambiguous = keys.iter().filter(|k| *k == key).count() != 1;
            for (_, snapshot) in &leads {
                let mut matches = snapshot
                    .fields
                    .actors
                    .iter()
                    .filter(|a| actor_key(&a.name, &self.settings) == *key);
                if let Some(candidate) = matches.next() {
                    ambiguous |= matches.next().is_some();
                    urls.extend(usable_url(candidate));
                }
            }
            if ambiguous || urls.len() > 1 {
                summary
                    .warnings
                    .push(format!("{}：同名或头像来源不一致，请手动核对", actor.name));
            } else if let Some(url) = urls.into_iter().next() {
                actor.thumb = Some(url.into());
            }
        }
    }
}

fn usable_url(actor: &Actor) -> Option<&str> {
    actor
        .thumb
        .as_deref()
        .filter(|u| Actor::real_thumb(u) && actor_image::validate_url(u).is_ok())
}

fn actor_key(name: &str, settings: &Settings) -> String {
    let key = |s: &str| s.trim().nfc().collect::<String>();
    let name = key(name);
    settings
        .name_rules
        .actors
        .iter()
        .find(|rule| rule.aliases.iter().any(|a| key(a) == name))
        .map_or(name, |rule| key(&rule.canonical))
}

fn update_name_projection(
    before: &Metadata,
    after: &mut Metadata,
    settings: &Settings,
) -> io::Result<()> {
    let Some(record) = after.name_projection.get_mut("actors") else {
        return Ok(());
    };
    if record.applied != serde_json::to_value(&before.fields.actors)?
        || before.fields.actors == after.fields.actors
    {
        return Ok(());
    }
    let mut original: Vec<Actor> = serde_json::from_value(record.original.clone())?;
    for actor in &mut original {
        if usable_url(actor).is_none() {
            let key = actor_key(&actor.name, settings);
            actor.thumb = after
                .fields
                .actors
                .iter()
                .find(|a| actor_key(&a.name, settings) == key)
                .and_then(|a| a.thumb.clone());
        }
    }
    record.original = serde_json::to_value(original)?;
    record.applied = serde_json::to_value(&after.fields.actors)?;
    Ok(())
}
