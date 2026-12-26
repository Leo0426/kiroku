//! The current container reader identifies Windows Media without exposing its tracks.
//! Read only the ASF Header Object and its direct children, never media packets.
//! Microsoft ASF Specification 01.20.05, §§3, 9 and 10.
//! https://learn.microsoft.com/en-us/windows/win32/medfound/asf-file-structure
use super::{Audio, MediaInfo, Video};

// GUIDs in their on-disk (mixed endian) order.
const FILE: &[u8; 16] = b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\x00\xc0\x0c\x20\x53\x65";
const STREAM: &[u8; 16] = b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\x00\xc0\x0c\x20\x53\x65";
const VIDEO: &[u8; 16] = b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b";
const AUDIO: &[u8; 16] = b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b";

fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}
fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn qword(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

pub(super) fn tracks(bytes: &[u8], info: &mut MediaInfo) -> Option<()> {
    let end = usize::try_from(qword(bytes, 16)?).ok()?;
    let mut objects = bytes.get(30..end)?;
    let count = dword(bytes, 24)?;
    if count > 1024 {
        return None;
    }
    for _ in 0..count {
        let len = usize::try_from(qword(objects, 16)?).ok()?;
        if len < 24 {
            return None;
        }
        let object = objects.get(..len)?;
        objects = objects.get(len..)?;
        match object.get(..16)? {
            id if id == FILE => {
                // Play duration includes preroll. Broadcast durations are undefined.
                if dword(object, 88)? & 1 == 0 {
                    let ms = qword(object, 64)? / 10_000;
                    info.duration_ms = ms.checked_sub(qword(object, 80)?).filter(|t| *t > 0);
                }
            }
            id if id == STREAM => {
                let size = usize::try_from(dword(object, 64)?).ok()?;
                let data = object.get(78..)?.get(..size)?;
                if info.video.len() + info.audio.len() >= 127 {
                    return None;
                }
                match object.get(24..40)? {
                    kind if kind == VIDEO => {
                        let width = dword(data, 0)?;
                        let height = dword(data, 4)?;
                        // The video-specific block contains a BITMAPINFOHEADER at byte 11.
                        let format = data.get(11..)?.get(..usize::from(word(data, 9)?))?;
                        let fourcc = format.get(16..20)?;
                        if width == 0 || height == 0 || !fourcc.iter().all(u8::is_ascii_graphic) {
                            continue;
                        }
                        info.video.push(Video {
                            codec: std::str::from_utf8(fourcc).ok()?.to_string(),
                            width,
                            height,
                            fps: None,
                            bit_depth: None,
                            hdr: None,
                        });
                    }
                    kind if kind == AUDIO => {
                        // WAVEFORMATEX format tag, channel count and sample rate.
                        let codec = match word(data, 0)? {
                            0x0160 => "WMA1".to_owned(),
                            0x0161 => "WMA2".to_owned(),
                            0x0162 => "WMA Pro".to_owned(),
                            0x0163 => "WMA Lossless".to_owned(),
                            0x0055 => "MP3".to_owned(),
                            tag => format!("0x{tag:04X}"),
                        };
                        info.audio.push(Audio {
                            codec,
                            channels: word(data, 2).filter(|n| *n > 0),
                            sample_rate: dword(data, 4).filter(|n| *n > 0),
                            language: None,
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Some(())
}
