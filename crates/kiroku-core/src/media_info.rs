//! Bounded, read-only stream analysis. File names and scraped runtimes are not
//! evidence of a file's technical properties.
mod asf;
use crate::append::check_cancel;
use revelo::revelo_core::stream::{Stream, StreamKind};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::UNIX_EPOCH,
};
use tokio_util::sync::CancellationToken;

const PREFIX: u64 = 1024 * 1024;
const MAX_BOX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BOXES: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub size: u64,
    pub modified_ms: Option<u64>,
    pub container: String,
    pub duration_ms: Option<u64>,
    pub bit_rate: Option<u64>,
    pub video: Vec<Video>,
    pub audio: Vec<Audio>,
    pub subtitles: Vec<Subtitle>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: Option<f64>,
    pub bit_depth: Option<u16>,
    pub hdr: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Audio {
    pub codec: String,
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
    pub language: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subtitle {
    pub codec: String,
    pub language: Option<String>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn modified_ms(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

impl MediaInfo {
    pub fn matches(&self, meta: &fs::Metadata) -> bool {
        meta.is_file() && self.size == meta.len() && self.modified_ms == modified_ms(meta)
    }
}

fn read_bytes(file: &mut File, length: u64, cancel: &CancellationToken) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; length as usize];
    for part in bytes.chunks_mut(64 * 1024) {
        check_cancel(cancel)?;
        file.read_exact(part)?;
    }
    Ok(bytes)
}

/// ISO BMFF can put the movie header after gigabytes of media. Seek between
/// checked top-level boxes and give the parser only the file and movie headers.
fn movie_header(file: &mut File, size: u64, cancel: &CancellationToken) -> io::Result<Vec<u8>> {
    let mut sample = vec![];
    let mut offset = 0_u64;
    for _ in 0..MAX_BOXES {
        check_cancel(cancel)?;
        if size - offset < 8 {
            break;
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut head = [0_u8; 8];
        file.read_exact(&mut head)?;
        let (length, header) = match u32::from_be_bytes(head[..4].try_into().unwrap()) {
            0 => (size - offset, 8),
            1 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended)?;
                (u64::from_be_bytes(extended), 16)
            }
            n => (u64::from(n), 8),
        };
        if length < header || length > size - offset {
            return Err(invalid("视频容器长度无效"));
        }
        match &head[4..] {
            b"ftyp" | b"moov" => {
                if length > MAX_BOX_BYTES - sample.len() as u64 {
                    return Err(invalid("媒体头超过 16 MiB"));
                }
                file.seek(SeekFrom::Start(offset))?;
                sample.append(&mut read_bytes(file, length, cancel)?);
                if &head[4..] == b"moov" {
                    return Ok(sample);
                }
            }
            b"mdat" if sample.len() <= MAX_BOX_BYTES as usize - 8 => {
                sample.extend_from_slice(b"\0\0\0\x08mdat")
            }
            _ => {}
        }
        offset += length;
    }
    Err(invalid("未找到可读取的 MP4 轨道信息"))
}

/// Some readers require a complete EBML Segment even when all Tracks are
/// already present. Narrow its declared extent in the in-memory sample only.
fn bound_matroska(bytes: &mut [u8]) -> io::Result<()> {
    let start = bytes
        .windows(4)
        .take(4096)
        .position(|w| w == b"\x18\x53\x80\x67")
        .ok_or_else(|| invalid("未找到 Matroska 段"))?
        + 4;
    let n = bytes
        .get(start)
        .ok_or_else(|| invalid("段长度缺失"))?
        .leading_zeros() as usize
        + 1;
    if n > 8 || start + n > bytes.len() {
        return Err(invalid("无效的段长度"));
    }
    let bound = (1_u64 << (7 * n)) + (bytes.len() - start - n) as u64;
    if bound >= (2_u64 << (7 * n)) {
        return Err(invalid("段长度超出范围"));
    }
    bytes[start..start + n].copy_from_slice(&bound.to_be_bytes()[8 - n..]);
    Ok(())
}

fn field(stream: &Stream, key: &str) -> Option<String> {
    let value = stream.get(key)?.to_string();
    let text = value.trim();
    (!text.is_empty() && text != "und" && text.len() <= 160 && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}
fn number<T: std::str::FromStr>(stream: &Stream, key: &str) -> Option<T> {
    field(stream, key)?.parse().ok()
}

fn decode(bytes: &[u8], file: &fs::Metadata, complete: bool) -> Option<MediaInfo> {
    let parsed = revelo::Metadata::from_bytes(bytes)?;
    let mut info = MediaInfo {
        size: file.len(),
        modified_ms: modified_ms(file),
        container: String::new(),
        duration_ms: None,
        bit_rate: None,
        video: vec![],
        audio: vec![],
        subtitles: vec![],
    };
    for (kind, index, stream) in parsed.streams().iter() {
        if index >= 256 {
            return None;
        }
        let Some(codec) = field(stream, "Format") else {
            continue;
        };
        match kind {
            StreamKind::General => {
                info.container = codec;
                // Truncated transport streams can report only the duration of
                // the sample. Use durations from complete files or header tables.
                if complete
                    || matches!(
                        info.container.as_str(),
                        "Matroska" | "WebM" | "MPEG-4" | "QuickTime"
                    )
                {
                    // The transport-stream parser reports fractional seconds.
                    // Other container parsers expose integer milliseconds.
                    info.duration_ms = match info.container.as_str() {
                        "MPEG-TS" | "BDAV" => number::<f64>(stream, "Duration")
                            .and_then(|secs| std::time::Duration::try_from_secs_f64(secs).ok())
                            .and_then(|d| u64::try_from(d.as_millis()).ok()),
                        _ => number::<u64>(stream, "Duration"),
                    }
                    .filter(|n| *n > 0);
                }
            }
            StreamKind::Video => {
                let (Some(width), Some(height)) =
                    (number(stream, "Width"), number(stream, "Height"))
                else {
                    continue;
                };
                if width == 0 || height == 0 {
                    continue;
                }
                info.video.push(Video {
                    codec,
                    width,
                    height,
                    fps: number::<f64>(stream, "FrameRate").filter(|n| n.is_finite() && *n > 0.0),
                    bit_depth: number(stream, "BitDepth"),
                    hdr: field(stream, "HDR_Format"),
                });
            }
            StreamKind::Audio => info.audio.push(Audio {
                codec,
                channels: number(stream, "Channels"),
                sample_rate: number(stream, "SamplingRate"),
                language: field(stream, "Language"),
            }),
            StreamKind::Text => info.subtitles.push(Subtitle {
                codec,
                language: field(stream, "Language"),
            }),
            _ => {}
        }
    }
    if info.container == "Windows Media" && info.video.is_empty() {
        asf::tracks(bytes, &mut info)?;
    }
    if info.video.is_empty() {
        return None;
    }
    info.bit_rate = info.duration_ms.and_then(|ms| {
        (u128::from(info.size) * 8000 / u128::from(ms))
            .try_into()
            .ok()
    });
    Some(info)
}

/// Inspect a regular local file. Library callers must resolve managed links
/// through placement first. Never execute external programs or read remote URLs.
pub fn probe(path: &Path, cancel: &CancellationToken) -> io::Result<MediaInfo> {
    check_cancel(cancel)?;
    crate::append::regular(path)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let meta = file.metadata()?;
    let size = meta.len();
    if !meta.is_file() || size < 8 {
        return Err(invalid("缺少可读取的视频轨道"));
    }
    let mut head = [0; 8];
    file.read_exact(&mut head)?;
    file.rewind()?;
    let complete = size <= PREFIX;
    let bytes = if !complete && matches!(&head[4..], b"ftyp" | b"wide" | b"moov" | b"mdat") {
        movie_header(&mut file, size, cancel)?
    } else {
        let mut bytes = read_bytes(&mut file, size.min(PREFIX), cancel)?;
        if !complete && head[..4] == *b"\x1a\x45\xdf\xa3" {
            bound_matroska(&mut bytes)?;
        }
        bytes
    };
    check_cancel(cancel)?;
    let info = std::panic::catch_unwind(|| decode(&bytes, &meta, complete))
        .ok()
        .flatten()
        .ok_or_else(|| invalid("未读到有效视频轨道，格式暂不支持或文件不完整"))?;
    check_cancel(cancel)?;
    if !info.matches(&file.metadata()?) || !info.matches(&fs::symlink_metadata(path)?) {
        return Err(io::Error::other("分析时视频已变化，请重试"));
    }
    Ok(info)
}

/// Prepare an undoable update for the videos actually present in this movie
/// directory. A broken version should not prevent inspecting the other files.
pub fn analyze(
    captured: &crate::revision::Preview,
    export_nfo: bool,
    cancel: &CancellationToken,
) -> io::Result<crate::revision::Preview> {
    check_cancel(cancel)?;
    captured.verify_location()?;
    let mut after = captured.before.clone();
    after.media_info.clear();
    let mut warnings = vec![];
    let mut videos = Vec::new();
    for entry in fs::read_dir(&captured.dir)? {
        check_cancel(cancel)?;
        let entry = entry?;
        let path = entry.path();
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if !crate::pipeline::VIDEO_EXT
            .iter()
            .any(|ext| ext.eq_ignore_ascii_case(extension))
        {
            continue;
        }
        let kind = entry.file_type()?;
        if !kind.is_file() && !kind.is_symlink() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("视频文件名不是有效的 UTF-8"))?;
        videos.push(name.clone());
        let result = crate::placement::resolve_media_cancellable(
            &captured.root,
            &captured.dir,
            &path,
            &captured.before,
            cancel,
        )
        .and_then(|path| probe(&path, cancel));
        check_cancel(cancel)?;
        match result {
            Ok(info) => {
                after.media_info.insert(name, info);
            }
            Err(e) => warnings.push(format!("{name}：{e}")),
        }
    }
    if after.media_info.is_empty() {
        return Err(io::Error::other(
            warnings
                .first()
                .cloned()
                .unwrap_or_else(|| "没有可分析的视频文件".into()),
        ));
    }
    let mut preview = captured.prepare_after(after)?;
    preview.warnings.extend(warnings);
    if export_nfo {
        let stem = preview.after.asset_stem.as_deref().or_else(|| {
            preview
                .nfo_path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| *s != "movie")
        });
        let candidates: Vec<_> = videos
            .iter()
            .filter(|name| {
                stem.map_or(videos.len() == 1, |s| {
                    Path::new(name).file_stem().is_some_and(|v| v == s)
                })
            })
            .collect();
        match candidates.as_slice() {
            [name] if preview.after.media_info.contains_key(*name) => {
                preview.fill_stream_details(name)?
            }
            _ => preview
                .warnings
                .push("无法唯一确定主视频的轨道，已跳过 NFO".into()),
        }
    }
    check_cancel(cancel)?;
    Ok(preview)
}

pub(crate) fn verify_files(preview: &crate::revision::Preview) -> io::Result<()> {
    for (name, info) in &preview.after.media_info {
        if Path::new(name)
            .file_name()
            .is_none_or(|value| value != name.as_str())
        {
            return Err(invalid("视频文件名不合法"));
        }
        let file = preview.dir.join(name);
        let path =
            crate::placement::resolve_media(&preview.root, &preview.dir, &file, &preview.before)?;
        if !info.matches(&fs::symlink_metadata(path)?) {
            return Err(io::Error::other(format!(
                "{name} 在分析后已变化，请重新分析"
            )));
        }
    }
    Ok(())
}
