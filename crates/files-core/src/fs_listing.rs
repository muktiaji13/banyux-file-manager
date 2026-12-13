// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::{SortKey, SortOrder};
use crate::error::FilesResult;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryCategory {
    Directory,
    BrokenSymlink,
    Image,
    TextCode,
    Pdf,
    Audio,
    Video,
    Archive,
    Executable,
    SpecialDevice,
    RegularFile,
}

impl EntryCategory {
    pub fn type_label(self) -> &'static str {
        match self {
            Self::Directory => "Folder",
            Self::BrokenSymlink => "Broken Link",
            Self::Image => "Image",
            Self::TextCode => "Text / Code",
            Self::Pdf => "PDF Document",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Archive => "Archive",
            Self::Executable => "Executable",
            Self::SpecialDevice => "Special / Device",
            Self::RegularFile => "File",
        }
    }

    pub fn symbolic_icon_name(self) -> &'static str {
        match self {
            Self::Directory => "folder-symbolic",
            Self::BrokenSymlink => "dialog-warning-symbolic",
            Self::Image => "image-x-generic-symbolic",
            Self::TextCode => "text-x-generic-symbolic",
            Self::Pdf => "x-office-document-symbolic",
            Self::Audio => "audio-x-generic-symbolic",
            Self::Video => "video-x-generic-symbolic",
            Self::Archive => "package-x-generic-symbolic",
            Self::Executable => "application-x-executable-symbolic",
            Self::SpecialDevice => "drive-harddisk-symbolic",
            Self::RegularFile => "text-x-generic-symbolic",
        }
    }

    pub fn themed_icon_name(self) -> &'static str {
        match self {
            Self::Directory => "folder",
            Self::BrokenSymlink => "dialog-warning",
            Self::Image => "image-x-generic",
            Self::TextCode => "text-x-generic",
            Self::Pdf => "application-pdf",
            Self::Audio => "audio-x-generic",
            Self::Video => "video-x-generic",
            Self::Archive => "package-x-generic",
            Self::Executable => "application-x-executable",
            Self::SpecialDevice => "drive-harddisk",
            Self::RegularFile => "text-x-generic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub category: EntryCategory,
    pub mime_type: String,
    pub size_bytes: u64,
    pub folder_item_count: Option<usize>,
    pub modified_epoch: i64,
    pub accessed_epoch: i64,
    pub created_epoch: Option<i64>,
    pub mode_raw: u32,
    pub permissions_rwx: String,
    pub owner_uid: u32,
    pub group_gid: u32,
    pub owner_name: String,
    pub group_name: String,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_symlink: bool,
    pub is_broken_symlink: bool,
    pub symlink_target: Option<PathBuf>,
    pub is_special_file: bool,
    pub trash_id: Option<String>,
    pub trash_original_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiskSpaceInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct DirectorySnapshot {
    pub path: PathBuf,
    pub entries: Vec<FileEntry>,
    pub total_unfiltered: usize,
    pub hidden_omitted: usize,
    pub disk_space: Option<DiskSpaceInfo>,
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut unit_idx = 0usize;
    while val >= 1024.0 && unit_idx + 1 < UNITS.len() {
        val /= 1024.0;
        unit_idx += 1;
    }
    format!("{val:.1} {}", UNITS[unit_idx])
}

pub fn format_mode_rwx(mode: u32, is_dir: bool, is_symlink: bool) -> String {
    let prefix = if is_symlink {
        'l'
    } else if is_dir {
        'd'
    } else {
        '-'
    };
    let bit = |mask: u32, ch: char| if (mode & mask) != 0 { ch } else { '-' };
    let mut out = String::with_capacity(10);
    out.push(prefix);
    out.push(bit(0o400, 'r'));
    out.push(bit(0o200, 'w'));
    out.push(bit(0o100, 'x'));
    out.push(bit(0o040, 'r'));
    out.push(bit(0o020, 'w'));
    out.push(bit(0o010, 'x'));
    out.push(bit(0o004, 'r'));
    out.push(bit(0o002, 'w'));
    out.push(bit(0o001, 'x'));
    out
}

pub fn format_timestamp_local(epoch_secs: i64) -> String {
    if epoch_secs <= 0 {
        return "-".to_string();
    }
    let t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `localtime_r` is thread-safe and writes into stack-allocated `tm`.
    let ptr = unsafe { libc::localtime_r(&t, &mut tm) };
    if ptr.is_null() {
        return epoch_secs.to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

fn lookup_uid_name(uid: u32) -> String {
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0u8; 4096];
    // SAFETY: `getpwuid_r` writes into caller-owned `pwd` and `buf`.
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !pwd.pw_name.is_null() {
        // SAFETY: `pw_name` points into `buf` and is NUL-terminated on rc == 0.
        unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned()
    } else {
        uid.to_string()
    }
}

fn lookup_gid_name(gid: u32) -> String {
    let mut grp: libc::group = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::group = std::ptr::null_mut();
    let mut buf = vec![0u8; 4096];
    // SAFETY: `getgrgid_r` writes into caller-owned `grp` and `buf`.
    let rc = unsafe {
        libc::getgrgid_r(
            gid,
            &mut grp,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !grp.gr_name.is_null() {
        // SAFETY: `gr_name` points into `buf` and is NUL-terminated on rc == 0.
        unsafe { CStr::from_ptr(grp.gr_name) }
            .to_string_lossy()
            .into_owned()
    } else {
        gid.to_string()
    }
}

pub fn query_disk_space(path: &Path) -> Option<DiskSpaceInfo> {
    let raw = path.as_os_str().to_string_lossy();
    let c_path = CString::new(raw.as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `statvfs` reads NUL-terminated `c_path` and populates `st`.
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut st) };
    if rc != 0 {
        return None;
    }
    let frsize = if st.f_frsize > 0 {
        st.f_frsize
    } else {
        st.f_bsize
    };
    let total = st.f_blocks.saturating_mul(frsize);
    let avail = st.f_bavail.saturating_mul(frsize);
    let free_all = st.f_bfree.saturating_mul(frsize);
    let used = total.saturating_sub(free_all);
    Some(DiskSpaceInfo {
        total_bytes: total,
        available_bytes: avail,
        used_bytes: used,
    })
}

pub fn classify_mime_and_category(
    filename: &str,
    is_dir: bool,
    is_broken_symlink: bool,
    is_special: bool,
    mode_raw: u32,
) -> (String, EntryCategory) {
    if is_broken_symlink {
        return ("inode/symlink".to_string(), EntryCategory::BrokenSymlink);
    }
    if is_dir {
        return ("inode/directory".to_string(), EntryCategory::Directory);
    }
    if is_special {
        return ("inode/chardevice".to_string(), EntryCategory::SpecialDevice);
    }

    let lower = filename.to_ascii_lowercase();
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");

    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return ("application/gzip".to_string(), EntryCategory::Archive);
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        return ("application/x-xz".to_string(), EntryCategory::Archive);
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        return ("application/zstd".to_string(), EntryCategory::Archive);
    }
    if matches!(ext, "zip" | "tar" | "7z" | "rar") {
        let ar_mime = match ext {
            "zip" => "application/zip",
            "tar" => "application/x-tar",
            "7z" => "application/x-7z-compressed",
            _ => "application/vnd.rar",
        };
        return (ar_mime.to_string(), EntryCategory::Archive);
    }

    let fast_mime = match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/vnd.microsoft.icon"),
        "pdf" => Some("application/pdf"),
        "rs" => Some("text/rust"),
        "md" => Some("text/markdown"),
        "toml" => Some("application/toml"),
        "json" => Some("application/json"),
        "yaml" | "yml" => Some("application/yaml"),
        "txt" | "log" | "conf" | "ini" | "cfg" => Some("text/plain"),
        "csv" => Some("text/csv"),
        "sh" | "bash" | "zsh" => Some("application/x-shellscript"),
        "py" => Some("text/x-python"),
        "js" | "mjs" | "cjs" => Some("text/javascript"),
        "ts" | "tsx" => Some("text/typescript"),
        "css" => Some("text/css"),
        "html" | "htm" => Some("text/html"),
        "xml" => Some("application/xml"),
        "c" | "h" => Some("text/x-csrc"),
        "cpp" | "hpp" | "cc" => Some("text/x-c++src"),
        "go" => Some("text/x-go"),
        "java" => Some("text/x-java"),
        "sql" => Some("application/sql"),
        "mp3" => Some("audio/mpeg"),
        "flac" => Some("audio/flac"),
        "ogg" | "opus" => Some("audio/ogg"),
        "wav" => Some("audio/wav"),
        "m4a" | "aac" => Some("audio/mp4"),
        "mp4" | "m4v" => Some("video/mp4"),
        "mkv" => Some("video/x-matroska"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        "avi" => Some("video/x-msvideo"),
        "deb" => Some("application/vnd.debian.binary-package"),
        "rpm" => Some("application/x-rpm"),
        "iso" => Some("application/x-cd-image"),
        "appimage" => Some("application/x-executable"),
        "doc" | "docx" => {
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        }
        "xls" | "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "ppt" | "pptx" => {
            Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
        }
        "bin" => Some("application/octet-stream"),
        _ => None,
    };

    let mime = if let Some(m) = fast_mime {
        m.to_string()
    } else {
        let (guessed, _) = gio::content_type_guess(Some(filename), &[]);
        let raw_mime = guessed.to_string();
        if raw_mime == "application/x-zerosize" || raw_mime == "application/octet-stream" {
            "application/octet-stream".to_string()
        } else {
            raw_mime
        }
    };

    let category = if mime.starts_with("image/")
        || matches!(
            ext,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico"
        ) {
        EntryCategory::Image
    } else if mime == "application/pdf" || ext == "pdf" {
        EntryCategory::Pdf
    } else if mime.starts_with("audio/")
        || matches!(ext, "mp3" | "flac" | "ogg" | "wav" | "m4a" | "opus")
    {
        EntryCategory::Audio
    } else if mime.starts_with("video/") || matches!(ext, "mp4" | "mkv" | "webm" | "mov" | "avi") {
        EntryCategory::Video
    } else if mime.starts_with("text/")
        || matches!(
            ext,
            "rs" | "toml"
                | "json"
                | "yaml"
                | "yml"
                | "md"
                | "txt"
                | "sh"
                | "py"
                | "js"
                | "ts"
                | "tsx"
                | "css"
                | "html"
                | "xml"
                | "c"
                | "h"
                | "cpp"
                | "hpp"
                | "go"
                | "sql"
                | "ini"
                | "conf"
                | "log"
        )
    {
        EntryCategory::TextCode
    } else if (mode_raw & 0o111) != 0 {
        EntryCategory::Executable
    } else {
        EntryCategory::RegularFile
    };

    (mime, category)
}

pub fn inspect_path(path: &Path, include_owner_names: bool) -> FilesResult<FileEntry> {
    let lmeta = fs::symlink_metadata(path)?;
    let ltype = lmeta.file_type();
    let is_symlink = ltype.is_symlink();
    let symlink_target = if is_symlink {
        fs::read_link(path).ok()
    } else {
        None
    };

    let (effective_meta, is_broken_symlink) = if is_symlink {
        match fs::metadata(path) {
            Ok(target_meta) => (target_meta, false),
            Err(_) => (lmeta.clone(), true),
        }
    } else {
        (lmeta.clone(), false)
    };

    let etype = effective_meta.file_type();
    let is_dir = !is_broken_symlink && etype.is_dir();
    let is_special = !is_broken_symlink
        && (etype.is_fifo()
            || etype.is_char_device()
            || etype.is_block_device()
            || etype.is_socket());

    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let is_hidden = name.starts_with('.') && name != "." && name != "..";

    let mode_raw = effective_meta.mode();
    let permissions_rwx = format_mode_rwx(mode_raw, is_dir, is_symlink);
    let modified_epoch = effective_meta.mtime();
    let accessed_epoch = effective_meta.atime();
    let created_epoch = effective_meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    let owner_uid = lmeta.uid();
    let group_gid = lmeta.gid();
    let (owner_name, group_name) = if include_owner_names {
        (lookup_uid_name(owner_uid), lookup_gid_name(group_gid))
    } else {
        (owner_uid.to_string(), group_gid.to_string())
    };

    let (mime_type, category) =
        classify_mime_and_category(&name, is_dir, is_broken_symlink, is_special, mode_raw);

    let size_bytes = if is_dir { 0 } else { effective_meta.len() };

    Ok(FileEntry {
        name,
        path: path.to_path_buf(),
        category,
        mime_type,
        size_bytes,
        folder_item_count: None,
        modified_epoch,
        accessed_epoch,
        created_epoch,
        mode_raw,
        permissions_rwx,
        owner_uid,
        group_gid,
        owner_name,
        group_name,
        is_dir,
        is_hidden,
        is_symlink,
        is_broken_symlink,
        symlink_target,
        is_special_file: is_special,
        trash_id: None,
        trash_original_path: None,
    })
}

pub fn sort_entries(
    entries: &mut [FileEntry],
    sort_key: SortKey,
    sort_order: SortOrder,
    folders_first: bool,
) {
    entries.sort_by(|a, b| {
        if folders_first && a.is_dir != b.is_dir {
            return if a.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }

        let base_cmp = match sort_key {
            SortKey::Name => a
                .name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.name.cmp(&b.name)),
            SortKey::Size => a.size_bytes.cmp(&b.size_bytes).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
            SortKey::Type => a
                .category
                .type_label()
                .cmp(b.category.type_label())
                .then_with(|| a.mime_type.cmp(&b.mime_type))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                }),
            SortKey::Modified => a.modified_epoch.cmp(&b.modified_epoch).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
        };

        match sort_order {
            SortOrder::Ascending => base_cmp,
            SortOrder::Descending => base_cmp.reverse(),
        }
    });
}

pub fn read_directory(
    dir_path: &Path,
    show_hidden: bool,
    sort_key: SortKey,
    sort_order: SortOrder,
    folders_first: bool,
) -> FilesResult<DirectorySnapshot> {
    let rd = fs::read_dir(dir_path)?;
    let mut entries = Vec::new();
    let mut total_unfiltered = 0usize;
    let mut hidden_omitted = 0usize;

    for item_res in rd {
        let Ok(item) = item_res else {
            continue;
        };
        let child_path = item.path();
        let Ok(entry) = inspect_path(&child_path, false) else {
            continue;
        };
        total_unfiltered += 1;
        if entry.is_hidden && !show_hidden {
            hidden_omitted += 1;
            continue;
        }
        entries.push(entry);
    }

    // Also treat `.deb`, `.zst`, `.bz2` as archives if not already caught above
    let dir_count = entries.iter().filter(|e| e.is_dir).count();
    if entries.len() <= 160 && dir_count <= 24 {
        for entry in &mut entries {
            if entry.is_dir {
                entry.folder_item_count = count_dir_items_fast(&entry.path, show_hidden);
            }
        }
    }

    sort_entries(&mut entries, sort_key, sort_order, folders_first);
    let disk_space = query_disk_space(dir_path);

    Ok(DirectorySnapshot {
        path: dir_path.to_path_buf(),
        entries,
        total_unfiltered,
        hidden_omitted,
        disk_space,
    })
}

pub fn count_dir_items_fast(dir_path: &Path, show_hidden: bool) -> Option<usize> {
    let rd = fs::read_dir(dir_path).ok()?;
    let mut count = 0usize;
    for item in rd.take(2_000).flatten() {
        if !show_hidden {
            let name = item.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
        }
        count += 1;
    }
    Some(count)
}
