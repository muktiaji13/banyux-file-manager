// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::ensure_dir_no_symlink;
use crate::error::{FilesError, FilesResult};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const MAX_ARCHIVE_PREVIEW_ENTRIES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarZst,
    SevenZip,
}

impl ArchiveFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP Archive",
            Self::Tar => "TAR Archive",
            Self::TarGz => "TAR.GZ Compressed Archive",
            Self::TarXz => "TAR.XZ Compressed Archive",
            Self::TarZst => "TAR.ZST Zstandard Archive",
            Self::SevenZip => "7-Zip Archive",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarXz => "tar.xz",
            Self::TarZst => "tar.zst",
            Self::SevenZip => "7z",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveEntrySummary {
    pub path: String,
    pub size_bytes: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub format: ArchiveFormat,
    pub total_entries: usize,
    pub total_uncompressed_bytes: u64,
    pub entries: Vec<ArchiveEntrySummary>,
}

pub fn detect_archive_format(path: &Path) -> Option<ArchiveFormat> {
    let lower = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some(ArchiveFormat::TarGz)
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        Some(ArchiveFormat::TarXz)
    } else if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        Some(ArchiveFormat::TarZst)
    } else if lower.ends_with(".tar") {
        Some(ArchiveFormat::Tar)
    } else if lower.ends_with(".zip") {
        Some(ArchiveFormat::Zip)
    } else if lower.ends_with(".7z") {
        Some(ArchiveFormat::SevenZip)
    } else {
        None
    }
}

/// Validates an untrusted archive member path against Zip-Slip / Tar-Slip attacks.
pub fn validate_safe_archive_relpath(raw: &str) -> FilesResult<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(FilesError::UnsafePath(
            "Archive member path is empty or contains NUL".into(),
        ));
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains('\\') {
        return Err(FilesError::UnsafePath(format!(
            "Archive member '{raw}' contains absolute or backslash path separator"
        )));
    }
    if raw.len() >= 2 && raw.as_bytes()[1] == b':' {
        return Err(FilesError::UnsafePath(format!(
            "Archive member '{raw}' contains drive prefix"
        )));
    }

    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(seg) => {
                let seg_str = seg.to_string_lossy();
                if seg_str.is_empty() || seg_str == "." || seg_str == ".." {
                    return Err(FilesError::UnsafePath(format!(
                        "Unsafe path segment in archive member '{raw}'"
                    )));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(FilesError::UnsafePath(format!(
                    "Archive path traversal blocked in member '{raw}'"
                )));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(FilesError::UnsafePath(
            "Archive member resolved to empty relative path".into(),
        ));
    }
    Ok(clean)
}

/// Validates that a symlink/hardlink target inside an archive stays strictly within the archive root.
pub fn validate_safe_archive_link_target(member_rel: &Path, link_target: &Path) -> FilesResult<()> {
    let raw = link_target.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') || link_target.is_absolute() || raw.contains('\\') {
        return Err(FilesError::UnsafePath(format!(
            "Unsafe absolute or malformed link target '{}' in archive",
            link_target.display()
        )));
    }
    let mut depth_stack: Vec<String> = member_rel
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    for comp in link_target.components() {
        match comp {
            Component::Normal(s) => depth_stack.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                if depth_stack.pop().is_none() {
                    return Err(FilesError::UnsafePath(format!(
                        "Archive link target '{}' escapes extraction directory",
                        link_target.display()
                    )));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(FilesError::UnsafePath(format!(
                    "Archive link target '{}' uses root prefix",
                    link_target.display()
                )));
            }
        }
    }
    Ok(())
}

fn ensure_extraction_dir_chain_no_symlink(
    dest_root: &Path,
    rel_dir: &Path,
) -> FilesResult<PathBuf> {
    ensure_dir_no_symlink(dest_root, 0o755)?;
    let mut cur = dest_root.to_path_buf();
    for comp in rel_dir.components() {
        if let Component::Normal(seg) = comp {
            cur.push(seg);
            ensure_dir_no_symlink(&cur, 0o755)?;
        }
    }
    Ok(cur)
}

pub fn preview_archive(path: &Path) -> FilesResult<ArchiveManifest> {
    let format = detect_archive_format(path).ok_or_else(|| {
        FilesError::Unsupported(format!("Unsupported archive format '{}'", path.display()))
    })?;

    match format {
        ArchiveFormat::Zip => {
            let file = File::open(path)?;
            let mut archive = zip::ZipArchive::new(file)
                .map_err(|e| FilesError::Archive(format!("Invalid ZIP archive: {e}")))?;
            let total_entries = archive.len();
            let mut total_bytes = 0u64;
            let mut entries = Vec::with_capacity(total_entries.min(MAX_ARCHIVE_PREVIEW_ENTRIES));
            for i in 0..total_entries {
                let member = archive
                    .by_index(i)
                    .map_err(|e| FilesError::Archive(format!("Corrupt ZIP entry #{i}: {e}")))?;
                total_bytes = total_bytes.saturating_add(member.size());
                if entries.len() < MAX_ARCHIVE_PREVIEW_ENTRIES {
                    entries.push(ArchiveEntrySummary {
                        path: member.name().to_string(),
                        size_bytes: member.size(),
                        is_dir: member.is_dir(),
                    });
                }
            }
            Ok(ArchiveManifest {
                format,
                total_entries,
                total_uncompressed_bytes: total_bytes,
                entries,
            })
        }
        ArchiveFormat::Tar => preview_tar_reader(File::open(path)?, format),
        ArchiveFormat::TarGz => preview_tar_reader(GzDecoder::new(File::open(path)?), format),
        ArchiveFormat::TarXz | ArchiveFormat::TarZst => preview_external_bsdtar(path, format),
        ArchiveFormat::SevenZip => preview_external_7z(path),
    }
}

fn preview_tar_reader<R: Read>(reader: R, format: ArchiveFormat) -> FilesResult<ArchiveManifest> {
    let mut ar = tar::Archive::new(reader);
    let mut total_entries = 0usize;
    let mut total_bytes = 0u64;
    let mut entries = Vec::new();

    let iter = ar
        .entries()
        .map_err(|e| FilesError::Archive(format!("Invalid TAR header: {e}")))?;
    for item_res in iter {
        let item = item_res.map_err(|e| FilesError::Archive(format!("Corrupt TAR entry: {e}")))?;
        let raw_path = item
            .path()
            .map_err(|e| FilesError::Archive(format!("Invalid TAR path: {e}")))?
            .to_string_lossy()
            .into_owned();
        let sz = item.header().size().unwrap_or(0);
        let is_dir = item.header().entry_type().is_dir();
        total_entries += 1;
        total_bytes = total_bytes.saturating_add(sz);
        if entries.len() < MAX_ARCHIVE_PREVIEW_ENTRIES {
            entries.push(ArchiveEntrySummary {
                path: raw_path,
                size_bytes: sz,
                is_dir,
            });
        }
    }

    Ok(ArchiveManifest {
        format,
        total_entries,
        total_uncompressed_bytes: total_bytes,
        entries,
    })
}

fn find_executable_in_path(bin_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(bin_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn preview_external_bsdtar(path: &Path, format: ArchiveFormat) -> FilesResult<ArchiveManifest> {
    let bin = find_executable_in_path("bsdtar")
        .or_else(|| find_executable_in_path("tar"))
        .ok_or_else(|| {
            FilesError::Unsupported("Neither bsdtar nor tar is installed on this system".into())
        })?;
    let out = Command::new(bin).arg("-tf").arg(path).output()?;
    if !out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut total_entries = 0usize;
    let mut entries = Vec::new();
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        total_entries += 1;
        if entries.len() < MAX_ARCHIVE_PREVIEW_ENTRIES {
            entries.push(ArchiveEntrySummary {
                path: line.to_string(),
                size_bytes: 0,
                is_dir: line.ends_with('/'),
            });
        }
    }
    Ok(ArchiveManifest {
        format,
        total_entries,
        total_uncompressed_bytes: 0,
        entries,
    })
}

fn preview_external_7z(path: &Path) -> FilesResult<ArchiveManifest> {
    let bin = find_executable_in_path("7z").ok_or_else(|| {
        FilesError::Unsupported("7z utility is not installed on this system".into())
    })?;
    let out = Command::new(bin).arg("l").arg("-slt").arg(path).output()?;
    if !out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    let mut total_entries = 0usize;
    let mut in_items = false;
    for line in stdout.lines() {
        if line.starts_with("----------") {
            in_items = true;
            continue;
        }
        if in_items {
            if let Some(p) = line.strip_prefix("Path = ") {
                total_entries += 1;
                if entries.len() < MAX_ARCHIVE_PREVIEW_ENTRIES {
                    entries.push(ArchiveEntrySummary {
                        path: p.to_string(),
                        size_bytes: 0,
                        is_dir: false,
                    });
                }
            }
        }
    }
    Ok(ArchiveManifest {
        format: ArchiveFormat::SevenZip,
        total_entries,
        total_uncompressed_bytes: 0,
        entries,
    })
}

pub fn extract_archive(archive_path: &Path, destination_dir: &Path) -> FilesResult<usize> {
    let format = detect_archive_format(archive_path).ok_or_else(|| {
        FilesError::Unsupported(format!(
            "Unsupported archive format '{}'",
            archive_path.display()
        ))
    })?;
    ensure_dir_no_symlink(destination_dir, 0o755)?;

    match format {
        ArchiveFormat::Zip => extract_zip_safe(archive_path, destination_dir),
        ArchiveFormat::Tar => extract_tar_reader_safe(File::open(archive_path)?, destination_dir),
        ArchiveFormat::TarGz => {
            extract_tar_reader_safe(GzDecoder::new(File::open(archive_path)?), destination_dir)
        }
        ArchiveFormat::TarXz | ArchiveFormat::TarZst => {
            extract_bsdtar_validated(archive_path, destination_dir)
        }
        ArchiveFormat::SevenZip => extract_7z_validated(archive_path, destination_dir),
    }
}

fn extract_zip_safe(archive_path: &Path, destination_dir: &Path) -> FilesResult<usize> {
    let file = File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| FilesError::Archive(format!("Corrupt ZIP archive: {e}")))?;

    // Pass 1: Pre-validate EVERY entry path before writing any files to disk!
    for i in 0..zip.len() {
        let entry = zip
            .by_index(i)
            .map_err(|e| FilesError::Archive(format!("Corrupt ZIP entry #{i}: {e}")))?;
        let trimmed = entry.name().trim_end_matches('/');
        if !trimmed.is_empty() {
            let _ = validate_safe_archive_relpath(trimmed)?;
        }
        if entry.is_symlink() {
            return Err(FilesError::UnsafePath(format!(
                "Symbolic link member '{}' in ZIP archive rejected by policy",
                entry.name()
            )));
        }
    }

    // Pass 2: Extract safely without following symlinks
    let mut extracted = 0usize;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| FilesError::Archive(format!("Corrupt ZIP entry #{i}: {e}")))?;
        let raw_name = entry.name().to_string();
        let trimmed = raw_name.trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let rel = validate_safe_archive_relpath(trimmed)?;
        if entry.is_dir() || raw_name.ends_with('/') {
            let _ = ensure_extraction_dir_chain_no_symlink(destination_dir, &rel)?;
        } else {
            if let Some(parent_rel) = rel.parent() {
                if !parent_rel.as_os_str().is_empty() {
                    let _ = ensure_extraction_dir_chain_no_symlink(destination_dir, parent_rel)?;
                }
            }
            let out_path = destination_dir.join(&rel);
            if let Ok(meta) = fs::symlink_metadata(&out_path) {
                if meta.file_type().is_symlink() {
                    return Err(FilesError::UnsafePath(format!(
                        "Refusing to overwrite symlink '{}'",
                        out_path.display()
                    )));
                }
            }
            let mode = entry.unix_mode().unwrap_or(0o644) & 0o755;
            let mut out_file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(mode.max(0o600))
                .custom_flags(libc::O_NOFOLLOW)
                .open(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;
            out_file.flush()?;
        }
        extracted += 1;
    }
    Ok(extracted)
}

fn extract_tar_reader_safe<R: Read>(reader: R, destination_dir: &Path) -> FilesResult<usize> {
    let mut ar = tar::Archive::new(reader);
    let mut extracted = 0usize;

    let entries = ar
        .entries()
        .map_err(|e| FilesError::Archive(format!("Invalid TAR stream: {e}")))?;

    for item_res in entries {
        let mut item =
            item_res.map_err(|e| FilesError::Archive(format!("Corrupt TAR entry: {e}")))?;
        let raw_bytes = item.path_bytes();
        let raw_str = std::str::from_utf8(&raw_bytes)
            .map_err(|_| FilesError::Archive("Non-UTF8 TAR member path rejected".into()))?;
        let trimmed = raw_str.trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        let rel = validate_safe_archive_relpath(trimmed)?;
        let entry_type = item.header().entry_type();

        if entry_type.is_dir() {
            let _ = ensure_extraction_dir_chain_no_symlink(destination_dir, &rel)?;
            extracted += 1;
            continue;
        }

        if let Some(parent_rel) = rel.parent() {
            if !parent_rel.as_os_str().is_empty() {
                let _ = ensure_extraction_dir_chain_no_symlink(destination_dir, parent_rel)?;
            }
        }
        let out_path = destination_dir.join(&rel);

        if entry_type.is_symlink() {
            let link_target = item
                .link_name()
                .map_err(|e| FilesError::Archive(format!("Invalid symlink in TAR: {e}")))?
                .ok_or_else(|| FilesError::Archive("Missing symlink target in TAR".into()))?;
            validate_safe_archive_link_target(&rel, &link_target)?;
            if fs::symlink_metadata(&out_path).is_ok() {
                fs::remove_file(&out_path)?;
            }
            symlink(&link_target, &out_path)?;
            extracted += 1;
        } else if entry_type.is_file() {
            let mode = item.header().mode().unwrap_or(0o644) & 0o755;
            let mut out_file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(mode.max(0o600))
                .custom_flags(libc::O_NOFOLLOW)
                .open(&out_path)?;
            io::copy(&mut item, &mut out_file)?;
            out_file.flush()?;
            extracted += 1;
        } else {
            return Err(FilesError::UnsafePath(format!(
                "Refusing unsupported TAR entry type {:?} for '{}'",
                entry_type,
                rel.display()
            )));
        }
    }

    Ok(extracted)
}

fn extract_bsdtar_validated(archive_path: &Path, destination_dir: &Path) -> FilesResult<usize> {
    let bin = find_executable_in_path("bsdtar")
        .or_else(|| find_executable_in_path("tar"))
        .ok_or_else(|| FilesError::Unsupported("bsdtar / tar not found".into()))?;

    let list_out = Command::new(&bin).arg("-tvf").arg(archive_path).output()?;
    if !list_out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&list_out.stderr).trim().to_string(),
        ));
    }
    let verbose = String::from_utf8_lossy(&list_out.stdout);
    for line in verbose.lines() {
        if line.starts_with('l')
            || line.starts_with('h')
            || line.starts_with('c')
            || line.starts_with('b')
        {
            return Err(FilesError::UnsafePath(format!(
                "Archive contains link or device entry rejected for external tar extractor: {line}"
            )));
        }
    }

    let names_out = Command::new(&bin).arg("-tf").arg(archive_path).output()?;
    if !names_out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&names_out.stderr)
                .trim()
                .to_string(),
        ));
    }
    let mut count = 0usize;
    for raw_line in String::from_utf8_lossy(&names_out.stdout).lines() {
        let trimmed = raw_line.trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        let _ = validate_safe_archive_relpath(trimmed)?;
        count += 1;
    }

    let ext_out = Command::new(&bin)
        .arg("--no-same-owner")
        .arg("--no-same-permissions")
        .arg("-xf")
        .arg(archive_path)
        .arg("-C")
        .arg(destination_dir)
        .output()?;
    if !ext_out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&ext_out.stderr).trim().to_string(),
        ));
    }
    Ok(count)
}

fn validate_all_external_7z_entries(path: &Path) -> FilesResult<usize> {
    const MAX_7Z_ENTRIES: usize = 100_000;
    let bin = find_executable_in_path("7z")
        .or_else(|| find_executable_in_path("7zz"))
        .ok_or_else(|| FilesError::Unsupported("7z utility is not installed".into()))?;
    let out = Command::new(bin)
        .arg("l")
        .arg("-slt")
        .arg("--")
        .arg(path)
        .output()?;
    if !out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut total_entries = 0usize;
    let mut in_items = false;
    for line in stdout.lines() {
        if line.starts_with("----------") {
            in_items = true;
            continue;
        }
        if !in_items {
            continue;
        }
        if let Some(p) = line.strip_prefix("Path = ") {
            total_entries += 1;
            if total_entries > MAX_7Z_ENTRIES {
                return Err(FilesError::Archive(format!(
                    "7z archive exceeds safety limit of {MAX_7Z_ENTRIES} entries"
                )));
            }
            let trimmed = p.trim_end_matches('/');
            if !trimmed.is_empty() {
                let _ = validate_safe_archive_relpath(trimmed)?;
            }
        } else if let Some(sym) = line.strip_prefix("Symbolic Link = ") {
            if !sym.trim().is_empty() {
                return Err(FilesError::UnsafePath(format!(
                    "Symbolic link entry '{}' in 7z archive rejected by policy",
                    sym.trim()
                )));
            }
        } else if let Some(attrs) = line.strip_prefix("Attributes = ") {
            if attrs.contains('L') {
                return Err(FilesError::UnsafePath(
                    "Symbolic link attribute in 7z archive rejected by policy".into(),
                ));
            }
        }
    }
    Ok(total_entries)
}

fn extract_7z_validated(archive_path: &Path, destination_dir: &Path) -> FilesResult<usize> {
    let total_entries = validate_all_external_7z_entries(archive_path)?;
    let bin = find_executable_in_path("7z")
        .or_else(|| find_executable_in_path("7zz"))
        .ok_or_else(|| FilesError::Unsupported("7z not found".into()))?;
    let out_arg = format!("-o{}", destination_dir.display());
    let ext = Command::new(bin)
        .arg("x")
        .arg("-y")
        .arg("-snl-")
        .arg(out_arg)
        .arg("--")
        .arg(archive_path)
        .output()?;
    if !ext.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&ext.stderr).trim().to_string(),
        ));
    }
    Ok(total_entries)
}

pub fn create_archive(
    sources: &[PathBuf],
    output_archive: &Path,
    format: ArchiveFormat,
) -> FilesResult<()> {
    if sources.is_empty() {
        return Err(FilesError::InvalidInput(
            "Select at least one file or folder to compress".into(),
        ));
    }
    for src in sources {
        if fs::symlink_metadata(src).is_err() {
            return Err(FilesError::NotFound(src.display().to_string()));
        }
    }

    match format {
        ArchiveFormat::Zip => create_zip_archive(sources, output_archive),
        ArchiveFormat::Tar => {
            let f = File::create(output_archive)?;
            write_tar_sources(sources, f)
        }
        ArchiveFormat::TarGz => {
            let f = File::create(output_archive)?;
            let enc = GzEncoder::new(f, Compression::default());
            write_tar_sources(sources, enc)
        }
        ArchiveFormat::TarXz => create_tar_compressed_external(sources, output_archive, "--xz"),
        ArchiveFormat::TarZst => create_tar_compressed_external(sources, output_archive, "--zstd"),
        ArchiveFormat::SevenZip => create_7z_external(sources, output_archive),
    }
}

fn create_zip_archive(sources: &[PathBuf], output_archive: &Path) -> FilesResult<()> {
    let out_file = File::create(output_archive)?;
    let mut writer = zip::ZipWriter::new(out_file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    for src in sources {
        let base_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| FilesError::InvalidInput("Source has no filename".into()))?;
        append_path_to_zip(&mut writer, src, Path::new(&base_name), opts)?;
    }

    writer
        .finish()
        .map_err(|e| FilesError::Archive(format!("Failed finalizing ZIP: {e}")))?;
    Ok(())
}

fn append_path_to_zip(
    writer: &mut zip::ZipWriter<File>,
    disk_path: &Path,
    rel_path: &Path,
    opts: zip::write::SimpleFileOptions,
) -> FilesResult<()> {
    let lmeta = fs::symlink_metadata(disk_path)?;
    if lmeta.file_type().is_symlink() {
        return Ok(());
    }
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
    if lmeta.is_dir() {
        writer
            .add_directory(format!("{rel_str}/"), opts)
            .map_err(|e| FilesError::Archive(e.to_string()))?;
        for child_res in fs::read_dir(disk_path)? {
            let child = child_res?;
            append_path_to_zip(
                writer,
                &child.path(),
                &rel_path.join(child.file_name()),
                opts,
            )?;
        }
    } else if lmeta.is_file() {
        let file_opts = opts.unix_permissions(lmeta.permissions().mode() & 0o755);
        writer
            .start_file(rel_str, file_opts)
            .map_err(|e| FilesError::Archive(e.to_string()))?;
        let mut f = File::open(disk_path)?;
        io::copy(&mut f, writer)?;
    }
    Ok(())
}

fn write_tar_sources<W: Write>(sources: &[PathBuf], writer: W) -> FilesResult<()> {
    let mut builder = tar::Builder::new(writer);
    builder.follow_symlinks(false);
    for src in sources {
        let base_name = src
            .file_name()
            .ok_or_else(|| FilesError::InvalidInput("Source has no filename".into()))?;
        let lmeta = fs::symlink_metadata(src)?;
        if lmeta.is_dir() {
            builder.append_dir_all(base_name, src)?;
        } else {
            builder.append_path_with_name(src, base_name)?;
        }
    }
    builder.finish()?;
    Ok(())
}

fn create_tar_compressed_external(
    sources: &[PathBuf],
    output_archive: &Path,
    compression_flag: &str,
) -> FilesResult<()> {
    let bin = find_executable_in_path("bsdtar")
        .or_else(|| find_executable_in_path("tar"))
        .ok_or_else(|| FilesError::Unsupported("bsdtar / tar not found".into()))?;
    let mut cmd = Command::new(bin);
    cmd.arg("-cf").arg(output_archive).arg(compression_flag);
    for src in sources {
        let parent = src.parent().unwrap_or_else(|| Path::new("/"));
        let name = src
            .file_name()
            .ok_or_else(|| FilesError::InvalidInput("Missing filename".into()))?;
        cmd.arg("-C").arg(parent).arg(name);
    }
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(())
}

fn create_7z_external(sources: &[PathBuf], output_archive: &Path) -> FilesResult<()> {
    let bin = find_executable_in_path("7z")
        .or_else(|| find_executable_in_path("7zz"))
        .ok_or_else(|| FilesError::Unsupported("7z utility is not installed".into()))?;
    if output_archive.exists() {
        let _ = fs::remove_file(output_archive);
    }
    let first_parent = sources[0].parent().map(Path::to_path_buf);
    let same_parent = first_parent.as_ref().is_some_and(|fp| {
        sources
            .iter()
            .all(|s| s.parent() == Some(fp.as_path()) && s.file_name().is_some())
    });

    let mut cmd = Command::new(bin);
    cmd.args(["a", "-bd", "-y", "--"]).arg(output_archive);
    if same_parent {
        if let Some(fp) = first_parent {
            cmd.current_dir(fp);
            for src in sources {
                if let Some(name) = src.file_name() {
                    // Prefix relative names with `./` so `@foo` is never treated as a 7z listfile.
                    cmd.arg(format!("./{}", name.to_string_lossy()));
                }
            }
        }
    } else {
        for src in sources {
            cmd.arg(src);
        }
    }
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(FilesError::Archive(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(())
}
