// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::archive::{preview_archive, ArchiveManifest};
use crate::fs_listing::{inspect_path, EntryCategory, FileEntry};
use crate::thumbnails::ThumbnailCache;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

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
    },
    Media {
        format_summary: String,
        duration_seconds: Option<u64>,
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
        EntryCategory::Pdf => preview_pdf_header(&entry.path),
        EntryCategory::Audio | EntryCategory::Video => preview_media_header(entry),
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
            tc.get_or_generate(path, 160, max_thumb_source_mib, cache_limit_mib)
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

fn preview_pdf_header(path: &Path) -> PreviewPayload {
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
    PreviewPayload::Pdf {
        version,
        estimated_pages,
    }
}

fn preview_media_header(entry: &FileEntry) -> PreviewPayload {
    let Ok(mut file) = File::open(&entry.path) else {
        return PreviewPayload::Unsupported {
            reason: "Cannot open media file".into(),
        };
    };
    let mut hdr = [0u8; 64];
    let n = file.read(&mut hdr).unwrap_or(0);

    // Safe RIFF/WAVE header duration probe
    if n >= 44 && &hdr[0..4] == b"RIFF" && &hdr[8..12] == b"WAVE" {
        let channels = u16::from_le_bytes([hdr[22], hdr[23]]);
        let sample_rate = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]);
        let byte_rate = u32::from_le_bytes([hdr[28], hdr[29], hdr[30], hdr[31]]);
        let dur = if byte_rate > 0 {
            Some(entry.size_bytes / (byte_rate as u64))
        } else {
            None
        };
        return PreviewPayload::Media {
            format_summary: format!("WAV PCM ({sample_rate} Hz, {channels} ch)"),
            duration_seconds: dur,
        };
    }

    PreviewPayload::Media {
        format_summary: format!("{} ({})", entry.category.type_label(), entry.mime_type),
        duration_seconds: None,
    }
}
