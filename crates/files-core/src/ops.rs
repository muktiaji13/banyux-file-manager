// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::{FilesError, FilesResult};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{symlink, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionPolicy {
    Fail,
    Skip,
    Replace,
    AutoRename,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BulkRenameMode {
    /// Replaces `#` in `template` with padded numbers starting at `start_index` (e.g. `doc_#.txt` -> `doc_01.txt`),
    /// preserving original file extension when `preserve_extension` is true.
    PatternWithCounter {
        template: String,
        start_index: usize,
        preserve_extension: bool,
    },
    FindReplace {
        find: String,
        replace_with: String,
    },
}

pub fn validate_single_filename(name: &str) -> FilesResult<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(FilesError::InvalidInput("Filename cannot be empty".into()));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(FilesError::UnsafePath(format!(
            "Reserved filename '{trimmed}' is not allowed"
        )));
    }
    if trimmed.contains('/') || trimmed.contains('\0') {
        return Err(FilesError::UnsafePath(
            "Filename must not contain '/' or NUL characters".into(),
        ));
    }
    if trimmed.len() > 255 {
        return Err(FilesError::InvalidInput(
            "Filename exceeds 255 bytes".into(),
        ));
    }
    Ok(trimmed)
}

pub fn next_available_destination(dest: &Path) -> FilesResult<PathBuf> {
    if fs::symlink_metadata(dest).is_err() {
        return Ok(dest.to_path_buf());
    }
    let parent = dest
        .parent()
        .ok_or_else(|| FilesError::UnsafePath("Destination has no parent directory".into()))?;
    let file_name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string());

    let (stem, ext_opt) = match file_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !s.starts_with('.') => {
            (s.to_string(), Some(e.to_string()))
        }
        _ => (file_name, None),
    };

    for idx in 1..10_000u32 {
        let candidate_name = match &ext_opt {
            Some(ext) => format!("{stem} ({idx}).{ext}"),
            None => format!("{stem} ({idx})"),
        };
        let candidate = parent.join(candidate_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err(FilesError::AlreadyExists(format!(
        "Unable to allocate unique name for '{}'",
        dest.display()
    )))
}

pub fn create_folder(parent_dir: &Path, name: &str) -> FilesResult<PathBuf> {
    let clean = validate_single_filename(name)?;
    let target = parent_dir.join(clean);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(FilesError::AlreadyExists(target.display().to_string()));
    }
    fs::create_dir(&target)?;
    Ok(target)
}

pub fn create_empty_file(parent_dir: &Path, name: &str) -> FilesResult<PathBuf> {
    let clean = validate_single_filename(name)?;
    let target = parent_dir.join(clean);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(FilesError::AlreadyExists(target.display().to_string()));
    }
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&target)?;
    f.flush()?;
    Ok(target)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileTemplateKind {
    Empty,
    ShellScript,
    PythonScript,
    Markdown,
    Json,
    MukutistWorkflow,
}

impl FileTemplateKind {
    pub fn default_extension(self) -> Option<&'static str> {
        match self {
            Self::Empty => None,
            Self::ShellScript => Some("sh"),
            Self::PythonScript => Some("py"),
            Self::Markdown => Some("md"),
            Self::Json => Some("json"),
            Self::MukutistWorkflow => Some("mkti"),
        }
    }

    pub fn initial_contents(self, stem: &str) -> String {
        match self {
            Self::Empty => String::new(),
            Self::ShellScript => format!(
                "#!/usr/bin/env bash\nset -euo pipefail\n\n# {stem}\necho \"Running {stem}...\"\n"
            ),
            Self::PythonScript => format!(
                "#!/usr/bin/env python3\n\n\"\"\"{stem} script.\"\"\"\n\n\ndef main() -> int:\n    return 0\n\n\nif __name__ == \"__main__\":\n    raise SystemExit(main())\n"
            ),
            Self::Markdown => format!("# {stem}\n\n"),
            Self::Json => "{\n  \n}\n".to_string(),
            Self::MukutistWorkflow => format!("# {stem} (MukutistSh Workflow)\n\n"),
        }
    }

    pub fn is_executable_by_default(self) -> bool {
        matches!(self, Self::ShellScript | Self::PythonScript)
    }
}

pub fn create_file_from_template(
    parent_dir: &Path,
    name: &str,
    kind: FileTemplateKind,
) -> FilesResult<PathBuf> {
    let clean = validate_single_filename(name)?;
    let final_name = match kind.default_extension() {
        Some(ext) if !clean.to_ascii_lowercase().ends_with(&format!(".{ext}")) => {
            format!("{clean}.{ext}")
        }
        _ => clean.to_string(),
    };
    let clean_final = validate_single_filename(&final_name)?;
    let target = parent_dir.join(clean_final);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(FilesError::AlreadyExists(target.display().to_string()));
    }
    let stem = Path::new(clean_final)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| clean_final.to_string());
    let mode = if kind.is_executable_by_default() {
        0o755
    } else {
        0o644
    };
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&target)?;
    let body = kind.initial_contents(&stem);
    if !body.is_empty() {
        f.write_all(body.as_bytes())?;
    }
    f.flush()?;
    Ok(target)
}

pub fn toggle_executable_bit(path: &Path, make_exec: bool) -> FilesResult<u32> {
    let lmeta = fs::symlink_metadata(path)?;
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
        return Err(FilesError::Unsupported(
            "Executable flag can only be toggled on regular files".into(),
        ));
    }
    let current = lmeta.mode() & 0o7777;
    let next = if make_exec {
        current | ((current & 0o444) >> 2) | 0o100
    } else {
        current & !0o111
    };
    set_unix_permissions(path, next)?;
    Ok(next)
}

pub fn rename_item(source: &Path, new_name: &str) -> FilesResult<PathBuf> {
    let clean = validate_single_filename(new_name)?;
    let parent = source
        .parent()
        .ok_or_else(|| FilesError::InvalidInput("Cannot rename root directory".into()))?;
    let target = parent.join(clean);
    if target == source {
        return Ok(target);
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(FilesError::AlreadyExists(target.display().to_string()));
    }
    fs::rename(source, &target)?;
    Ok(target)
}

pub fn preview_bulk_rename(
    sources: &[PathBuf],
    mode: &BulkRenameMode,
) -> FilesResult<Vec<(PathBuf, PathBuf)>> {
    let width = sources.len().to_string().len().max(2);
    let mut plan = Vec::with_capacity(sources.len());

    for (offset, src) in sources.iter().enumerate() {
        let parent = src
            .parent()
            .ok_or_else(|| FilesError::InvalidInput("Source has no parent".into()))?;
        let orig_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| FilesError::InvalidInput("Source has no filename".into()))?;

        let next_name = match mode {
            BulkRenameMode::PatternWithCounter {
                template,
                start_index,
                preserve_extension,
            } => {
                let num_str = format!("{:0width$}", start_index + offset, width = width);
                let base = if template.contains('#') {
                    template.replace('#', &num_str)
                } else {
                    format!("{template}_{num_str}")
                };
                if *preserve_extension {
                    if let Some((stem, ext)) = orig_name.rsplit_once('.') {
                        if !stem.is_empty() && !base.ends_with(&format!(".{ext}")) {
                            format!("{base}.{ext}")
                        } else {
                            base
                        }
                    } else {
                        base
                    }
                } else {
                    base
                }
            }
            BulkRenameMode::FindReplace { find, replace_with } => {
                if find.is_empty() {
                    orig_name.clone()
                } else {
                    orig_name.replace(find, replace_with)
                }
            }
        };

        let validated = validate_single_filename(&next_name)?;
        plan.push((src.clone(), parent.join(validated)));
    }
    Ok(plan)
}

pub fn bulk_rename_items(
    sources: &[PathBuf],
    mode: &BulkRenameMode,
) -> FilesResult<Vec<(PathBuf, PathBuf)>> {
    let plan = preview_bulk_rename(sources, mode)?;
    let mut seen_destinations = std::collections::HashSet::with_capacity(plan.len());
    for (src, dst) in &plan {
        if !seen_destinations.insert(dst.clone()) {
            return Err(FilesError::AlreadyExists(format!(
                "Duplicate bulk rename destination '{}'",
                dst.display()
            )));
        }
        if src != dst && fs::symlink_metadata(dst).is_ok() {
            return Err(FilesError::AlreadyExists(format!(
                "Bulk rename collision at '{}'",
                dst.display()
            )));
        }
    }
    let mut applied = Vec::with_capacity(plan.len());
    for (src, dst) in plan {
        if src != dst {
            fs::rename(&src, &dst)?;
        }
        applied.push((src, dst));
    }
    Ok(applied)
}

pub fn create_symbolic_link(target_to_point_to: &Path, link_location: &Path) -> FilesResult<()> {
    if let Some(name) = link_location.file_name().and_then(|n| n.to_str()) {
        validate_single_filename(name)?;
    }
    if fs::symlink_metadata(link_location).is_ok() {
        return Err(FilesError::AlreadyExists(
            link_location.display().to_string(),
        ));
    }
    symlink(target_to_point_to, link_location)?;
    Ok(())
}

pub fn set_unix_permissions(path: &Path, mode_bits: u32) -> FilesResult<()> {
    let lmeta = fs::symlink_metadata(path)?;
    if lmeta.file_type().is_symlink() {
        return Err(FilesError::Unsupported(
            "Cannot change permissions directly on a symbolic link".into(),
        ));
    }
    let clean_bits = mode_bits & 0o7777;
    fs::set_permissions(path, fs::Permissions::from_mode(clean_bits))?;
    Ok(())
}

pub fn delete_permanent_no_follow_symlinks(
    path: &Path,
    confirmed: bool,
    cancel: &AtomicBool,
) -> FilesResult<()> {
    if !confirmed {
        return Err(FilesError::InvalidInput(
            "Permanent delete requires explicit user confirmation".into(),
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(FilesError::Cancelled);
    }
    let lmeta = fs::symlink_metadata(path)?;
    let ftype = lmeta.file_type();
    // Critical safety rule: NEVER follow symbolic links during recursive deletion!
    if ftype.is_symlink() || !ftype.is_dir() {
        fs::remove_file(path)?;
        return Ok(());
    }

    for child_res in fs::read_dir(path)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(FilesError::Cancelled);
        }
        let child = child_res?;
        delete_permanent_no_follow_symlinks(&child.path(), true, cancel)?;
    }
    fs::remove_dir(path)?;
    Ok(())
}

pub fn estimate_tree_bytes_and_items(path: &Path) -> (u64, usize) {
    let Ok(lmeta) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_dir() {
        return (lmeta.len(), 1);
    }
    let mut bytes = 0u64;
    let mut items = 1usize;
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            let (cb, ci) = estimate_tree_bytes_and_items(&entry.path());
            bytes = bytes.saturating_add(cb);
            items = items.saturating_add(ci);
        }
    }
    (bytes, items)
}

fn ensure_not_copying_into_self(src: &Path, dst: &Path) -> FilesResult<()> {
    if let Ok(canon_src) = fs::canonicalize(src) {
        if canon_src.is_dir() {
            let check_parent = dst.parent().unwrap_or(dst);
            if let Ok(canon_dst_parent) = fs::canonicalize(check_parent) {
                let candidate = match dst.file_name() {
                    Some(name) => canon_dst_parent.join(name),
                    None => canon_dst_parent,
                };
                if candidate == canon_src || candidate.starts_with(&canon_src) {
                    return Err(FilesError::InvalidInput(format!(
                        "Cannot copy or move folder '{}' inside itself",
                        src.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

fn resolve_collision(
    dest: &Path,
    policy: CollisionPolicy,
    cancel: &AtomicBool,
) -> FilesResult<Option<PathBuf>> {
    if fs::symlink_metadata(dest).is_err() {
        return Ok(Some(dest.to_path_buf()));
    }
    match policy {
        CollisionPolicy::Fail => Err(FilesError::AlreadyExists(dest.display().to_string())),
        CollisionPolicy::Skip => Ok(None),
        CollisionPolicy::AutoRename => next_available_destination(dest).map(Some),
        CollisionPolicy::Replace => {
            delete_permanent_no_follow_symlinks(dest, true, cancel)?;
            Ok(Some(dest.to_path_buf()))
        }
    }
}

pub fn copy_path_streaming<F>(
    source: &Path,
    dest: &Path,
    collision: CollisionPolicy,
    cancel: &AtomicBool,
    on_chunk: &mut F,
) -> FilesResult<Option<PathBuf>>
where
    F: FnMut(u64, &Path),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(FilesError::Cancelled);
    }
    ensure_not_copying_into_self(source, dest)?;

    let lmeta = fs::symlink_metadata(source)?;
    let ftype = lmeta.file_type();
    if ftype.is_fifo() || ftype.is_char_device() || ftype.is_block_device() || ftype.is_socket() {
        return Err(FilesError::Unsupported(format!(
            "Refusing to stream special device node '{}'",
            source.display()
        )));
    }

    let Some(final_dest) = resolve_collision(dest, collision, cancel)? else {
        return Ok(None);
    };

    if ftype.is_symlink() {
        let link_target = fs::read_link(source)?;
        symlink(&link_target, &final_dest)?;
        on_chunk(0, source);
        return Ok(Some(final_dest));
    }

    if ftype.is_dir() {
        fs::create_dir_all(&final_dest)?;
        let _ = fs::set_permissions(
            &final_dest,
            fs::Permissions::from_mode(lmeta.mode() & 0o7777),
        );
        for child_res in fs::read_dir(source)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(FilesError::Cancelled);
            }
            let child = child_res?;
            let child_dst = final_dest.join(child.file_name());
            let _ = copy_path_streaming(&child.path(), &child_dst, collision, cancel, on_chunk)?;
        }
        return Ok(Some(final_dest));
    }

    let mut reader = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(source)?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(lmeta.mode() & 0o7777)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&final_dest)?;

    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            let _ = fs::remove_file(&final_dest);
            return Err(FilesError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        on_chunk(n as u64, source);
    }
    writer.flush()?;
    Ok(Some(final_dest))
}

pub fn duplicate_item(source: &Path) -> FilesResult<PathBuf> {
    let cancel = AtomicBool::new(false);
    let dest = next_available_destination(source)?;
    copy_path_streaming(
        source,
        &dest,
        CollisionPolicy::AutoRename,
        &cancel,
        &mut |_, _| {},
    )?
    .ok_or_else(|| FilesError::Io("Duplicate skipped unexpectedly".into()))
}

pub fn move_path_safe<F>(
    source: &Path,
    dest: &Path,
    collision: CollisionPolicy,
    cancel: &AtomicBool,
    on_chunk: &mut F,
) -> FilesResult<PathBuf>
where
    F: FnMut(u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(FilesError::Cancelled);
    }
    ensure_not_copying_into_self(source, dest)?;
    let lmeta = fs::symlink_metadata(source)?;

    let Some(final_dest) = resolve_collision(dest, collision, cancel)? else {
        return Ok(source.to_path_buf());
    };

    match fs::rename(source, &final_dest) {
        Ok(()) => {
            on_chunk(lmeta.len());
            Ok(final_dest)
        }
        Err(err) if err.raw_os_error() == Some(libc::EXDEV) => {
            let copied = copy_path_streaming(
                source,
                &final_dest,
                CollisionPolicy::Fail,
                cancel,
                &mut |bytes, _| on_chunk(bytes),
            )?;
            let actual =
                copied.ok_or_else(|| FilesError::Io("Cross-device copy skipped".into()))?;
            delete_permanent_no_follow_symlinks(source, true, cancel)?;
            Ok(actual)
        }
        Err(err) => Err(FilesError::from(err)),
    }
}
