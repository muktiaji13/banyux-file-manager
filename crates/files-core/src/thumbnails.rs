// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::ensure_dir_no_symlink;
use crate::db::{now_unix_secs, Database, ThumbnailCacheRow};
use crate::error::{FilesError, FilesResult};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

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
                "Thumbnails are only supported for regular image files".into(),
            ));
        }

        let max_source_bytes = (max_source_mib as u64).saturating_mul(1024 * 1024);
        if meta.len() == 0 || meta.len() > max_source_bytes {
            return Err(FilesError::Unsupported(format!(
                "Image size {} exceeds thumbnail source limit",
                meta.len()
            )));
        }

        let source_mtime = meta.mtime();
        let source_size = meta.len();
        let clamped_px = target_px.clamp(32, 256);
        let key = Self::compute_cache_key(source_path, clamped_px);

        if let Some(existing) = self.db.lookup_thumbnail(&key)? {
            let cached_file = PathBuf::from(&existing.thumb_path);
            if existing.source_mtime == source_mtime
                && existing.source_size == source_size
                && cached_file.is_file()
            {
                return Ok(cached_file);
            }
            // Stale entry detected: remove outdated PNG file and regenerate
            let _ = fs::remove_file(&cached_file);
            let _ = self.db.remove_thumbnail_row(&key);
        }

        ensure_dir_no_symlink(&self.cache_dir, 0o700)?;
        let pixbuf = gdk_pixbuf::Pixbuf::from_file_at_scale(
            source_path,
            clamped_px as i32,
            clamped_px as i32,
            true,
        )
        .map_err(|e| FilesError::Unsupported(format!("Image decode failed: {e}")))?;

        let png_bytes = pixbuf
            .save_to_bufferv("png", &[])
            .map_err(|e| FilesError::Io(format!("PNG thumbnail encode failed: {e}")))?;

        let thumb_path = self.cache_dir.join(format!("{key}.png"));
        crate::config::write_atomic_no_follow(&thumb_path, &png_bytes, 0o600)?;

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
