// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Safe bounded preview & metadata inspector supporting Images, Text/Code,
// PDF documents (header + rendered Page 1 thumbnail), Video/Audio (`ffprobe`
// codec/duration/resolution + video frame thumbnail), Archives, and Directories.
// Refuses FIFO/device/socket nodes before `open()`.

use crate::archive::{preview_archive, ArchiveManifest};
use crate::fs_listing::{inspect_path, EntryCategory, FileEntry};
use crate::thumbnails::ThumbnailCache;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub enum PreviewPayload {
    SpecialFileBlocked {
        description: String,
    },
    Directory {
        total_items: usize,
        folders: usize,
        files: usize,
    },
    Image {
        width: i32,
        height: i32,
        thumbnail_path: Option<PathBuf>,
    },
    Text {
        snippet: String,
        line_count: usize,
        truncated: bool,
    },
    Pdf {
        version: String,
        estimated_pages: usize,
        thumbnail_path: Option<PathBuf>,
    },
    Media {
        format_summary: String,
        duration_seconds: Option<u64>,
        resolution: Option<(u32, u32)>,
        thumbnail_path: Option<PathBuf>,
    },
    Archive(ArchiveManifest),
    Unsupported {
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub struct SelectionInformation {
    pub entry: FileEntry,
    pub preview: Option<PreviewPayload>,
}

pub fn build_selection_information(
    path: &Path,
    enable_preview: bool,
    enable_thumbnails: bool,
    max_text_kib: u32,
    max_thumb_source_mib: u32,
    cache_limit_mib: u32,
    thumb_cache: Option<&ThumbnailCache>,
) -> Option<SelectionInformation> {
    let entry = inspect_path(path, true).ok()?;
    let preview = if enable_preview {
        Some(generate_safe_preview(
            &entry,
            enable_thumbnails,
            max_text_kib,
            max_thumb_source_mib,
            cache_limit_mib,
            thumb_cache,
        ))
    } else {
        None
    };
    Some(SelectionInformation { entry, preview })
}

pub fn generate_safe_preview(
    entry: &FileEntry,
    enable_thumbnails: bool,
    max_text_kib: u32,
    max_thumb_source_mib: u32,
    cache_limit_mib: u32,
    thumb_cache: Option<&ThumbnailCache>,
) -> PreviewPayload {
    if entry.is_broken_symlink {
        return PreviewPayload::Unsupported {
            reason: "Symbolic link target does not exist".into(),
        };
    }

    let Ok(meta) = fs::metadata(&entry.path) else {
        return PreviewPayload::Unsupported {
            reason: "Metadata unavailable".into(),
        };
    };
    let ft = meta.file_type();
    if ft.is_fifo() || ft.is_char_device() || ft.is_block_device() || ft.is_socket() {
        return PreviewPayload::SpecialFileBlocked {
            description: "Special device/FIFO/socket file is never opened for preview".into(),
        };
    }

    if entry.is_dir {
        let mut folders = 0usize;
        let mut files = 0usize;
        if let Ok(rd) = fs::read_dir(&entry.path) {
            for item in rd.take(5_000).flatten() {
                if item.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    folders += 1;
                } else {
                    files += 1;
                }
            }
        }
        return PreviewPayload::Directory {
            total_items: folders + files,
            folders,
            files,
        };
    }

    match entry.category {
        EntryCategory::Image => preview_image(
            &entry.path,
            enable_thumbnails,
            max_thumb_source_mib,
            cache_limit_mib,
            thumb_cache,
        ),
        EntryCategory::Archive => match preview_archive(&entry.path) {
            Ok(manifest) => PreviewPayload::Archive(manifest),
            Err(err) => PreviewPayload::Unsupported {
                reason: err.to_string(),
            },
        },
        EntryCategory::Pdf => preview_pdf(
            &entry.path,
            enable_thumbnails,
            max_thumb_source_mib,
            cache_limit_mib,
            thumb_cache,
        ),
        EntryCategory::Audio | EntryCategory::Video => preview_media(
            entry,
            enable_thumbnails,
            max_thumb_source_mib,
            cache_limit_mib,
            thumb_cache,
        ),
        EntryCategory::TextCode | EntryCategory::RegularFile | EntryCategory::Executable => {
            preview_bounded_text(&entry.path, max_text_kib)
        }
        EntryCategory::Directory | EntryCategory::BrokenSymlink | EntryCategory::SpecialDevice => {
            PreviewPayload::Unsupported {
                reason: "Preview not applicable".into(),
            }
        }
    }
}

fn preview_image(
    path: &Path,
    enable_thumbnails: bool,
    max_thumb_source_mib: u32,
    cache_limit_mib: u32,
    thumb_cache: Option<&ThumbnailCache>,
) -> PreviewPayload {
    let Some((_fmt, width, height)) = gdk_pixbuf::Pixbuf::file_info(path) else {
        return PreviewPayload::Unsupported {
            reason: "Unrecognized or malformed image header".into(),
        };
    };
    let thumb_opt = if enable_thumbnails {
        thumb_cache.and_then(|tc| {
            tc.get_or_generate_for_category(
                path,
                EntryCategory::Image,
                220,
                max_thumb_source_mib,
                cache_limit_mib,
            )
            .ok()
        })
    } else {
        None
    };
    PreviewPayload::Image {
        width,
        height,
        thumbnail_path: thumb_opt,
    }
}

fn preview_bounded_text(path: &Path, max_text_kib: u32) -> PreviewPayload {
    let cap = (max_text_kib.clamp(4, 512) as usize) * 1024;
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    else {
        return PreviewPayload::Unsupported {
            reason: "Unable to read file".into(),
        };
    };

    let mut buf = vec![0u8; cap + 1];
    let mut total_read = 0usize;
    while total_read < buf.len() {
        match file.read(&mut buf[total_read..]) {
            Ok(0) => break,
            Ok(n) => total_read += n,
            Err(_) => break,
        }
    }
    if total_read == 0 {
        return PreviewPayload::Text {
            snippet: "(Empty file)".into(),
            line_count: 0,
            truncated: false,
        };
    }

    let check_window = &buf[..total_read.min(4096)];
    if check_window.contains(&0) {
        return PreviewPayload::Unsupported {
            reason: "Binary file".into(),
        };
    }

    let truncated = total_read > cap;
    let slice = &buf[..total_read.min(cap)];
    let snippet = String::from_utf8_lossy(slice).into_owned();
    let line_count = snippet.lines().count();
    PreviewPayload::Text {
        snippet,
        line_count,
        truncated,
    }
}

fn preview_pdf(
    path: &Path,
    enable_thumbnails: bool,
    max_thumb_source_mib: u32,
    cache_limit_mib: u32,
    thumb_cache: Option<&ThumbnailCache>,
) -> PreviewPayload {
    let Ok(mut file) = File::open(path) else {
        return PreviewPayload::Unsupported {
            reason: "Cannot open PDF".into(),
        };
    };
    let mut buf = vec![0u8; 512 * 1024];
    let n = file.read(&mut buf).unwrap_or(0);
    if n < 8 || !buf[..8].starts_with(b"%PDF-") {
        return PreviewPayload::Unsupported {
            reason: "Malformed PDF header".into(),
        };
    }
    let version = String::from_utf8_lossy(&buf[5..8.min(n)])
        .trim()
        .to_string();
    let text_lossy = String::from_utf8_lossy(&buf[..n]);
    let page_markers =
        text_lossy.matches("/Type /Page").count() + text_lossy.matches("/Type/Page").count();
    let pages_catalog =
        text_lossy.matches("/Type /Pages").count() + text_lossy.matches("/Type/Pages").count();
    let estimated_pages = page_markers.saturating_sub(pages_catalog).max(1);

    let thumbnail_path = if enable_thumbnails {
        thumb_cache.and_then(|tc| {
            tc.get_or_generate_for_category(
                path,
                EntryCategory::Pdf,
                220,
                max_thumb_source_mib,
                cache_limit_mib,
            )
            .ok()
        })
    } else {
        None
    };

    PreviewPayload::Pdf {
        version,
        estimated_pages,
        thumbnail_path,
    }
}

fn find_ffprobe() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join("ffprobe");
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

type MediaProbeTuple = (String, Option<u64>, Option<(u32, u32)>);

fn run_command_timeout(
    mut cmd: Command,
    max_wait: std::time::Duration,
) -> Option<std::process::Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + max_wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
}

fn probe_media_with_ffprobe(path: &Path) -> Option<MediaProbeTuple> {
    let bin = find_ffprobe()?;
    let mut cmd = Command::new(bin);
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-show_entries",
        "format=duration:stream=codec_type,codec_name,width,height,sample_rate,channels",
        "-of",
        "json",
    ])
    .arg(path);
    let out = run_command_timeout(cmd, std::time::Duration::from_secs(5))?;
    if !out.status.success() {
        return None;
    }

    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let duration_seconds = json
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .map(|secs| secs.round().max(0.0) as u64);

    let mut codecs = Vec::new();
    let mut resolution = None;
    let mut audio_extra = None;

    if let Some(streams) = json.get("streams").and_then(|s| s.as_array()) {
        for st in streams {
            let ctype = st.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            let cname = st
                .get("codec_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_uppercase();
            if !cname.is_empty() && !codecs.contains(&cname) {
                codecs.push(cname);
            }
            if ctype == "video" && resolution.is_none() {
                let w = st.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let h = st.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                if w > 0 && h > 0 {
                    resolution = Some((w, h));
                }
            } else if ctype == "audio" && audio_extra.is_none() {
                let sr = st.get("sample_rate").and_then(|v| v.as_str()).unwrap_or("");
                let ch = st.get("channels").and_then(|v| v.as_u64()).unwrap_or(0);
                if !sr.is_empty() && ch > 0 {
                    audio_extra = Some(format!("{sr} Hz, {ch} ch"));
                }
            }
        }
    }

    if codecs.is_empty() {
        return None;
    }
    let mut summary = codecs.join(" / ");
    if let Some(extra) = audio_extra {
        if resolution.is_none() {
            summary.push_str(&format!(" ({extra})"));
        }
    }
    Some((summary, duration_seconds, resolution))
}

fn preview_media(
    entry: &FileEntry,
    enable_thumbnails: bool,
    max_thumb_source_mib: u32,
    cache_limit_mib: u32,
    thumb_cache: Option<&ThumbnailCache>,
) -> PreviewPayload {
    let thumbnail_path = if enable_thumbnails && entry.category == EntryCategory::Video {
        thumb_cache.and_then(|tc| {
            tc.get_or_generate_for_category(
                &entry.path,
                EntryCategory::Video,
                220,
                max_thumb_source_mib,
                cache_limit_mib,
            )
            .ok()
        })
    } else {
        None
    };

    if let Some((summary, dur, res)) = probe_media_with_ffprobe(&entry.path) {
        return PreviewPayload::Media {
            format_summary: summary,
            duration_seconds: dur,
            resolution: res,
            thumbnail_path,
        };
    }

    if let Ok(mut file) = File::open(&entry.path) {
        let mut hdr = [0u8; 64];
        let n = file.read(&mut hdr).unwrap_or(0);
        if n >= 44 && &hdr[0..4] == b"RIFF" && &hdr[8..12] == b"WAVE" {
            let channels = u16::from_le_bytes([hdr[22], hdr[23]]);
            let sample_rate = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]);
            let byte_rate = u32::from_le_bytes([hdr[28], hdr[29], hdr[30], hdr[31]]);
            let dur = (byte_rate > 0).then(|| entry.size_bytes / (byte_rate as u64));
            return PreviewPayload::Media {
                format_summary: format!("WAV PCM ({sample_rate} Hz, {channels} ch)"),
                duration_seconds: dur,
                resolution: None,
                thumbnail_path: None,
            };
        }
    }

    PreviewPayload::Media {
        format_summary: format!("{} ({})", entry.category.type_label(), entry.mime_type),
        duration_seconds: None,
        resolution: None,
        thumbnail_path,
    }
}
