// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Bounded lazy PNG thumbnail cache supporting:
// 1. Raster & SVG images via `gdk-pixbuf`
// 2. PDF first-page rendering via `pdftoppm` (Poppler)
// 3. Video frame extraction via `ffmpeg`
// Backed by WAL SQLite LRU byte-budget accounting.

use crate::config::{ensure_dir_no_symlink, write_atomic_no_follow};
use crate::db::{now_unix_secs, Database, ThumbnailCacheRow};
use crate::error::{FilesError, FilesResult};
use crate::fs_listing::EntryCategory;
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct ThumbnailCache {
    db: Database,
    cache_dir: PathBuf,
}

impl ThumbnailCache {
    pub fn new(db: Database, cache_dir: PathBuf) -> FilesResult<Self> {
        ensure_dir_no_symlink(&cache_dir, 0o700)?;
        Ok(Self { db, cache_dir })
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn compute_cache_key(path: &Path, target_px: u32) -> String {
        let mut hasher = Sha256::new();
        hasher.update(path.as_os_str().to_string_lossy().as_bytes());
        hasher.update(b":");
        hasher.update(target_px.to_le_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            let hi = char::from_digit((b >> 4) as u32, 16).unwrap_or('0');
            let lo = char::from_digit((b & 0x0f) as u32, 16).unwrap_or('0');
            hex.push(hi);
            hex.push(lo);
        }
        hex
    }

    pub fn get_or_generate(
        &self,
        source_path: &Path,
        target_px: u32,
        max_source_mib: u32,
        cache_limit_mib: u32,
    ) -> FilesResult<PathBuf> {
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let cat = if ext == "pdf" {
            EntryCategory::Pdf
        } else if matches!(ext.as_str(), "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v") {
            EntryCategory::Video
        } else {
            EntryCategory::Image
        };
        self.get_or_generate_for_category(
            source_path,
            cat,
            target_px,
            max_source_mib,
            cache_limit_mib,
        )
    }

    pub fn get_or_generate_for_category(
        &self,
        source_path: &Path,
        category: EntryCategory,
        target_px: u32,
        max_source_mib: u32,
        cache_limit_mib: u32,
    ) -> FilesResult<PathBuf> {
        if !matches!(
            category,
            EntryCategory::Image | EntryCategory::Pdf | EntryCategory::Video
        ) {
            return Err(FilesError::Unsupported(
                "Thumbnails are only supported for Image, PDF, and Video files".into(),
            ));
        }

        let lmeta = fs::symlink_metadata(source_path)?;
        let meta = if lmeta.file_type().is_symlink() {
            fs::metadata(source_path)?
        } else {
            lmeta
        };
        let ftype = meta.file_type();
        if ftype.is_fifo()
            || ftype.is_char_device()
            || ftype.is_block_device()
            || ftype.is_socket()
            || !ftype.is_file()
        {
            return Err(FilesError::Unsupported(
                "Thumbnails are refused for non-regular / device nodes".into(),
            ));
        }

        let max_source_bytes = match category {
            EntryCategory::Image => (max_source_mib as u64).saturating_mul(1024 * 1024),
            EntryCategory::Pdf => (max_source_mib as u64).saturating_mul(4 * 1024 * 1024),
            EntryCategory::Video => 4096u64 * 1024 * 1024,
            _ => 0,
        };
        if meta.len() == 0 || meta.len() > max_source_bytes {
            return Err(FilesError::Unsupported(format!(
                "Source file size {} exceeds thumbnail source limit",
                meta.len()
            )));
        }

        let source_mtime = meta.mtime();
        let source_size = meta.len();
        let clamped_px = target_px.clamp(32, 320);
        let key = Self::compute_cache_key(source_path, clamped_px);

        if let Some(existing) = self.db.lookup_thumbnail(&key)? {
            let cached_file = PathBuf::from(&existing.thumb_path);
            if existing.source_mtime == source_mtime
                && existing.source_size == source_size
                && cached_file.is_file()
            {
                return Ok(cached_file);
            }
            let _ = fs::remove_file(&cached_file);
            let _ = self.db.remove_thumbnail_row(&key);
        }

        ensure_dir_no_symlink(&self.cache_dir, 0o700)?;

        let png_bytes = match category {
            EntryCategory::Image => decode_image_to_png(source_path, clamped_px)?,
            EntryCategory::Pdf => {
                render_pdf_first_page_to_png(&self.cache_dir, source_path, clamped_px)?
            }
            EntryCategory::Video => {
                extract_video_frame_to_png(&self.cache_dir, source_path, clamped_px)?
            }
            _ => {
                return Err(FilesError::Unsupported(
                    "Unsupported thumbnail category".into(),
                ));
            }
        };

        let thumb_path = self.cache_dir.join(format!("{key}.png"));
        write_atomic_no_follow(&thumb_path, &png_bytes, 0o600)?;

        let row = ThumbnailCacheRow {
            cache_key: key,
            source_path: source_path.to_string_lossy().into_owned(),
            source_mtime,
            source_size,
            thumb_path: thumb_path.to_string_lossy().into_owned(),
            thumb_bytes: png_bytes.len() as u64,
            last_used_at: now_unix_secs(),
        };
        self.db.upsert_thumbnail(&row)?;

        let max_cache_bytes = (cache_limit_mib as u64).saturating_mul(1024 * 1024);
        self.enforce_cache_limit_bytes(max_cache_bytes)?;

        Ok(thumb_path)
    }

    pub fn enforce_cache_limit_bytes(&self, max_cache_bytes: u64) -> FilesResult<usize> {
        let evicted = self.db.evict_lru_thumbnails_over(max_cache_bytes)?;
        let count = evicted.len();
        for p in evicted {
            let _ = fs::remove_file(p);
        }
        Ok(count)
    }

    pub fn total_cached_bytes(&self) -> FilesResult<u64> {
        self.db.total_thumbnail_bytes()
    }

    pub fn clear_all(&self) -> FilesResult<usize> {
        let paths = self.db.clear_all_thumbnails()?;
        let count = paths.len();
        for p in paths {
            let _ = fs::remove_file(p);
        }
        Ok(count)
    }
}

fn find_tool_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(name);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

fn decode_image_to_png(source_path: &Path, clamped_px: u32) -> FilesResult<Vec<u8>> {
    let pixbuf = gdk_pixbuf::Pixbuf::from_file_at_scale(
        source_path,
        clamped_px as i32,
        clamped_px as i32,
        true,
    )
    .map_err(|e| FilesError::Unsupported(format!("Image decode failed: {e}")))?;

    pixbuf
        .save_to_bufferv("png", &[])
        .map_err(|e| FilesError::Io(format!("PNG thumbnail encode failed: {e}")))
}

fn render_pdf_first_page_to_png(
    cache_dir: &Path,
    source_path: &Path,
    clamped_px: u32,
) -> FilesResult<Vec<u8>> {
    let pdftoppm = find_tool_in_path("pdftoppm").ok_or_else(|| {
        FilesError::Unsupported("pdftoppm (poppler) is not installed for PDF thumbnails".into())
    })?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_prefix = cache_dir.join(format!(".pdf_tmp_{pid}_{seq}"));
    let tmp_png = cache_dir.join(format!(".pdf_tmp_{pid}_{seq}.png"));

    let status = Command::new(pdftoppm)
        .args([
            "-png",
            "-f",
            "1",
            "-l",
            "1",
            "-singlefile",
            "-scale-to",
            &clamped_px.to_string(),
        ])
        .arg(source_path)
        .arg(&tmp_prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let result = match status {
        Ok(st) if st.success() && tmp_png.is_file() => fs::read(&tmp_png).map_err(FilesError::from),
        _ => Err(FilesError::Unsupported(
            "PDF page rendering failed via pdftoppm".into(),
        )),
    };
    let _ = fs::remove_file(&tmp_png);
    result
}

fn extract_video_frame_to_png(
    cache_dir: &Path,
    source_path: &Path,
    clamped_px: u32,
) -> FilesResult<Vec<u8>> {
    let ffmpeg = find_tool_in_path("ffmpeg").ok_or_else(|| {
        FilesError::Unsupported("ffmpeg is not installed for video thumbnails".into())
    })?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_png = cache_dir.join(format!(".vid_tmp_{pid}_{seq}.png"));
    let scale_arg = format!("scale={clamped_px}:-2");

    for seek_pos in ["00:00:01", "00:00:00"] {
        let mut cmd = Command::new(&ffmpeg);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-protocol_whitelist",
            "file",
            "-ss",
            seek_pos,
            "-i",
        ])
        .arg(source_path)
        .args(["-frames:v", "1", "-vf", &scale_arg])
        .arg(&tmp_png)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        if let Ok(mut child) = cmd.spawn() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut ok = false;
            loop {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        ok = st.success();
                        break;
                    }
                    Ok(None) if std::time::Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
                    Err(_) => break,
                }
            }
            if ok && tmp_png.is_file() {
                let bytes = fs::read(&tmp_png);
                let _ = fs::remove_file(&tmp_png);
                return bytes.map_err(FilesError::from);
            }
        }
    }

    let _ = fs::remove_file(&tmp_png);
    Err(FilesError::Unsupported(
        "Unable to decode video frame via ffmpeg".into(),
    ))
}
