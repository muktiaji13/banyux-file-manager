// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::{ensure_dir_no_symlink, read_text_no_follow, write_atomic_no_follow};
use crate::db::now_unix_secs;
use crate::error::{FilesError, FilesResult};
use crate::fs_listing::{inspect_path, FileEntry};
use crate::ops::{delete_permanent_no_follow_symlinks, move_path_safe, CollisionPolicy};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn percent_encode_trash_path(path: &Path) -> String {
    let raw = path.as_os_str().to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 16);
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let hi = char::from_digit((b >> 4) as u32, 16)
                .unwrap_or('0')
                .to_ascii_uppercase();
            let lo = char::from_digit((b & 0x0f) as u32, 16)
                .unwrap_or('0')
                .to_ascii_uppercase();
            out.push('%');
            out.push(hi);
            out.push(lo);
        }
    }
    out
}

fn percent_decode_trash_path(encoded: &str) -> PathBuf {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                let b = ((h << 4) | l) as u8;
                if b != 0 {
                    out.push(b);
                }
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

fn format_iso8601_local(epoch_secs: i64) -> String {
    let t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&t, &mut tm) };
    if ptr.is_null() {
        return "1970-01-01T00:00:00".to_string();
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

pub fn move_to_trash(trash_root: &Path, source: &Path) -> FilesResult<String> {
    if !source.is_absolute() {
        return Err(FilesError::InvalidInput(
            "Trash source path must be absolute".into(),
        ));
    }
    let _ = fs::symlink_metadata(source)?;
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    ensure_dir_no_symlink(&files_dir, 0o700)?;
    ensure_dir_no_symlink(&info_dir, 0o700)?;

    let base_name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| FilesError::InvalidInput("Cannot trash root directory".into()))?;

    let mut trash_id = base_name.clone();
    let mut counter = 1u32;
    while files_dir.join(&trash_id).exists()
        || fs::symlink_metadata(files_dir.join(&trash_id)).is_ok()
        || info_dir.join(format!("{trash_id}.trashinfo")).exists()
    {
        if let Some((stem, ext)) = base_name.rsplit_once('.') {
            if !stem.is_empty() {
                trash_id = format!("{stem}.{counter}.{ext}");
            } else {
                trash_id = format!("{base_name}.{counter}");
            }
        } else {
            trash_id = format!("{base_name}.{counter}");
        }
        counter += 1;
    }

    let info_path = info_dir.join(format!("{trash_id}.trashinfo"));
    let info_contents = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode_trash_path(source),
        format_iso8601_local(now_unix_secs())
    );
    write_atomic_no_follow(&info_path, info_contents.as_bytes(), 0o600)?;

    let dest_file = files_dir.join(&trash_id);
    let cancel = AtomicBool::new(false);
    if let Err(err) = move_path_safe(
        source,
        &dest_file,
        CollisionPolicy::Fail,
        &cancel,
        &mut |_| {},
    ) {
        let _ = fs::remove_file(&info_path);
        return Err(err);
    }

    Ok(trash_id)
}

pub fn parse_trashinfo_original_path(raw: &str) -> Option<PathBuf> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Path=") {
            let decoded = percent_decode_trash_path(rest.trim());
            if decoded.is_absolute() {
                return Some(decoded);
            }
        }
    }
    None
}

pub fn list_trash_entries(trash_root: &Path) -> FilesResult<Vec<FileEntry>> {
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    if !files_dir.is_dir() {
        return Ok(Vec::new());
    }
    let rd = fs::read_dir(&files_dir)?;
    let mut entries = Vec::new();
    for item_res in rd {
        let Ok(item) = item_res else {
            continue;
        };
        let path = item.path();
        let Ok(mut entry) = inspect_path(&path, false) else {
            continue;
        };
        let trash_id = entry.name.clone();
        let info_file = info_dir.join(format!("{trash_id}.trashinfo"));
        let orig = read_text_no_follow(&info_file, 16 * 1024)
            .ok()
            .and_then(|txt| parse_trashinfo_original_path(&txt));
        if let Some(orig_p) = &orig {
            if let Some(orig_name) = orig_p.file_name().map(|n| n.to_string_lossy().into_owned()) {
                entry.name = orig_name;
            }
        }
        entry.trash_id = Some(trash_id);
        entry.trash_original_path = orig;
        entries.push(entry);
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.modified_epoch));
    Ok(entries)
}

pub fn restore_from_trash(
    trash_root: &Path,
    trash_id: &str,
    collision: CollisionPolicy,
) -> FilesResult<PathBuf> {
    if trash_id.is_empty() || trash_id.contains('/') || trash_id.contains('\0') || trash_id == ".."
    {
        return Err(FilesError::UnsafePath(format!(
            "Invalid trash item identifier '{trash_id}'"
        )));
    }
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    let trashed_path = files_dir.join(trash_id);
    let info_path = info_dir.join(format!("{trash_id}.trashinfo"));

    let info_raw = read_text_no_follow(&info_path, 16 * 1024)?;
    let orig_path = parse_trashinfo_original_path(&info_raw).ok_or_else(|| {
        FilesError::InvalidInput(format!(
            "Missing original Path= in '{}'",
            info_path.display()
        ))
    })?;

    if let Some(parent) = orig_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let cancel = AtomicBool::new(false);
    let restored_dest = move_path_safe(&trashed_path, &orig_path, collision, &cancel, &mut |_| {})?;
    let _ = fs::remove_file(&info_path);
    Ok(restored_dest)
}

pub fn delete_trash_item_permanently(
    trash_root: &Path,
    trash_id: &str,
    confirmed: bool,
) -> FilesResult<()> {
    if !confirmed {
        return Err(FilesError::InvalidInput(
            "Permanent trash deletion requires explicit confirmation".into(),
        ));
    }
    if trash_id.is_empty() || trash_id.contains('/') || trash_id.contains('\0') || trash_id == ".."
    {
        return Err(FilesError::UnsafePath(format!(
            "Invalid trash identifier '{trash_id}'"
        )));
    }
    let trashed_path = trash_root.join("files").join(trash_id);
    let info_path = trash_root
        .join("info")
        .join(format!("{trash_id}.trashinfo"));
    let cancel = AtomicBool::new(false);
    if fs::symlink_metadata(&trashed_path).is_ok() {
        delete_permanent_no_follow_symlinks(&trashed_path, true, &cancel)?;
    }
    let _ = fs::remove_file(&info_path);
    Ok(())
}

pub fn empty_trash(trash_root: &Path, confirmed: bool) -> FilesResult<usize> {
    if !confirmed {
        return Err(FilesError::InvalidInput(
            "Emptying Trash requires explicit confirmation".into(),
        ));
    }
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    let mut removed = 0usize;
    let cancel = AtomicBool::new(false);
    if files_dir.is_dir() {
        for item in fs::read_dir(&files_dir)?.flatten() {
            delete_permanent_no_follow_symlinks(&item.path(), true, &cancel)?;
            removed += 1;
        }
    }
    if info_dir.is_dir() {
        for item in fs::read_dir(&info_dir)?.flatten() {
            let _ = fs::remove_file(item.path());
        }
    }
    Ok(removed)
}
