// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::CustomActionSpec;
use crate::error::{FilesError, FilesResult};
use crate::navigation::VirtualLocation;
use gio::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacesEntry {
    pub label: String,
    pub icon_name: String,
    pub location: VirtualLocation,
    pub is_bookmark: bool,
    pub bookmark_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountedDeviceInfo {
    pub name: String,
    pub mount_path: Option<PathBuf>,
    pub uuid_or_id: String,
    pub can_unmount: bool,
    pub can_eject: bool,
    pub is_mounted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedAppInfo {
    pub id: String,
    pub name: String,
    pub executable: String,
    pub is_default: bool,
}

fn parse_xdg_user_dirs(config_home: &Path, home_dir: &Path) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let file_path = config_home.join("user-dirs.dirs");
    let Ok(raw) = fs::read_to_string(file_path) else {
        return map;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let clean_val = val.trim().trim_matches('"');
        let resolved = if let Some(after) = clean_val.strip_prefix("$HOME/") {
            home_dir.join(after)
        } else if clean_val == "$HOME" {
            home_dir.to_path_buf()
        } else if Path::new(clean_val).is_absolute() {
            PathBuf::from(clean_val)
        } else {
            continue;
        };
        map.insert(key.trim().to_string(), resolved);
    }
    map
}

pub fn discover_standard_places(home_dir: &Path, config_root: &Path) -> Vec<PlacesEntry> {
    let xdg_map = parse_xdg_user_dirs(config_root, home_dir);
    let mut out = vec![PlacesEntry {
        label: "Home".to_string(),
        icon_name: "user-home-symbolic".to_string(),
        location: VirtualLocation::Filesystem(home_dir.to_path_buf()),
        is_bookmark: false,
        bookmark_id: None,
    }];

    let candidates: &[(&str, &str, &str, &str)] = &[
        (
            "XDG_DESKTOP_DIR",
            "Desktop",
            "Desktop",
            "user-desktop-symbolic",
        ),
        (
            "XDG_DOCUMENTS_DIR",
            "Documents",
            "Documents",
            "folder-documents-symbolic",
        ),
        (
            "XDG_DOWNLOAD_DIR",
            "Downloads",
            "Downloads",
            "folder-download-symbolic",
        ),
        (
            "XDG_PICTURES_DIR",
            "Pictures",
            "Pictures",
            "folder-pictures-symbolic",
        ),
        ("XDG_MUSIC_DIR", "Music", "Music", "folder-music-symbolic"),
        (
            "XDG_VIDEOS_DIR",
            "Videos",
            "Videos",
            "folder-videos-symbolic",
        ),
    ];

    for (xdg_key, fallback_rel, label, icon) in candidates {
        let dir = xdg_map
            .get(*xdg_key)
            .cloned()
            .unwrap_or_else(|| home_dir.join(fallback_rel));
        if dir != home_dir && dir.is_dir() {
            out.push(PlacesEntry {
                label: (*label).to_string(),
                icon_name: (*icon).to_string(),
                location: VirtualLocation::Filesystem(dir),
                is_bookmark: false,
                bookmark_id: None,
            });
        }
    }

    out.push(PlacesEntry {
        label: "Recent Files".to_string(),
        icon_name: "document-open-recent-symbolic".to_string(),
        location: VirtualLocation::Recent,
        is_bookmark: false,
        bookmark_id: None,
    });
    out.push(PlacesEntry {
        label: "Trash".to_string(),
        icon_name: "user-trash-symbolic".to_string(),
        location: VirtualLocation::Trash,
        is_bookmark: false,
        bookmark_id: None,
    });

    out
}

pub fn list_mounted_and_removable_devices() -> Vec<MountedDeviceInfo> {
    let monitor = gio::VolumeMonitor::get();
    let mut list = Vec::new();

    for mount in monitor.mounts() {
        let root = mount.root();
        let path_opt = root.path();
        let name = mount.name().to_string();
        let uuid = mount
            .uuid()
            .map(|u| u.to_string())
            .unwrap_or_else(|| name.clone());
        list.push(MountedDeviceInfo {
            name,
            mount_path: path_opt,
            uuid_or_id: uuid,
            can_unmount: mount.can_unmount(),
            can_eject: mount.can_eject(),
            is_mounted: true,
        });
    }

    for vol in monitor.volumes() {
        if vol.get_mount().is_some() {
            continue;
        }
        let name = vol.name().to_string();
        let uuid = vol
            .uuid()
            .map(|u| u.to_string())
            .unwrap_or_else(|| name.clone());
        list.push(MountedDeviceInfo {
            name,
            mount_path: None,
            uuid_or_id: uuid,
            can_unmount: false,
            can_eject: vol.can_eject(),
            is_mounted: false,
        });
    }

    list
}

pub fn unmount_device_by_path(mount_path: &Path) -> FilesResult<()> {
    let monitor = gio::VolumeMonitor::get();
    for mount in monitor.mounts() {
        if mount.root().path().as_deref() == Some(mount_path) {
            if !mount.can_unmount() {
                return Err(FilesError::Unsupported(format!(
                    "Mount '{}' does not permit unmounting",
                    mount.name()
                )));
            }
            if let Some(gio_bin) = find_in_path("gio") {
                let out = Command::new(gio_bin)
                    .arg("mount")
                    .arg("-u")
                    .arg(mount_path)
                    .output()?;
                if out.status.success() {
                    return Ok(());
                }
                return Err(FilesError::Io(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ));
            }
        }
    }
    Err(FilesError::NotFound(format!(
        "Active mount not found for '{}'",
        mount_path.display()
    )))
}

pub fn eject_device_by_name_or_uuid(uuid_or_id: &str) -> FilesResult<()> {
    let monitor = gio::VolumeMonitor::get();
    for mount in monitor.mounts() {
        let id = mount
            .uuid()
            .map(|u| u.to_string())
            .unwrap_or_else(|| mount.name().to_string());
        if id == uuid_or_id {
            if let Some(path) = mount.root().path() {
                if let Some(gio_bin) = find_in_path("gio") {
                    let out = Command::new(gio_bin)
                        .arg("mount")
                        .arg("-e")
                        .arg(path)
                        .output()?;
                    if out.status.success() {
                        return Ok(());
                    }
                    return Err(FilesError::Io(
                        String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    ));
                }
            }
        }
    }
    Err(FilesError::Unsupported(format!(
        "Unable to eject device '{uuid_or_id}'"
    )))
}

pub fn mount_unmounted_volume(uuid_or_id: &str) -> FilesResult<()> {
    let monitor = gio::VolumeMonitor::get();
    for vol in monitor.volumes() {
        let id = vol
            .uuid()
            .map(|u| u.to_string())
            .unwrap_or_else(|| vol.name().to_string());
        if id == uuid_or_id {
            if let Some(dev) = vol.identifier("unix-device") {
                if let Some(gio_bin) = find_in_path("gio") {
                    let out = Command::new(gio_bin)
                        .arg("mount")
                        .arg("-d")
                        .arg(dev.as_str())
                        .output()?;
                    if out.status.success() {
                        return Ok(());
                    }
                    return Err(FilesError::Io(
                        String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    ));
                }
            }
        }
    }
    Err(FilesError::Unsupported(format!(
        "Unable to mount volume '{uuid_or_id}'"
    )))
}

pub fn list_applications_for_mime(mime_type: &str) -> Vec<AssociatedAppInfo> {
    let default_id = gio::AppInfo::default_for_type(mime_type, false)
        .and_then(|a| a.id())
        .map(|s| s.to_string());

    let mut apps = Vec::new();
    for app in gio::AppInfo::all_for_type(mime_type) {
        let id = app
            .id()
            .map(|s| s.to_string())
            .unwrap_or_else(|| app.name().to_string());
        let is_default = default_id.as_deref() == Some(id.as_str());
        apps.push(AssociatedAppInfo {
            id,
            name: app.display_name().to_string(),
            executable: app.executable().to_string_lossy().into_owned(),
            is_default,
        });
    }
    apps
}

pub fn set_default_application_for_mime(mime_type: &str, app_id: &str) -> FilesResult<()> {
    for app in gio::AppInfo::all_for_type(mime_type) {
        let id = app
            .id()
            .map(|s| s.to_string())
            .unwrap_or_else(|| app.name().to_string());
        if id == app_id {
            app.set_as_default_for_type(mime_type)
                .map_err(|e| FilesError::Io(e.to_string()))?;
            return Ok(());
        }
    }
    Err(FilesError::NotFound(format!(
        "Application '{app_id}' not registered for MIME '{mime_type}'"
    )))
}

pub fn open_path_with_app_id(path: &Path, mime_type: &str, app_id: &str) -> FilesResult<()> {
    let gfile = gio::File::for_path(path);
    for app in gio::AppInfo::all_for_type(mime_type) {
        let id = app
            .id()
            .map(|s| s.to_string())
            .unwrap_or_else(|| app.name().to_string());
        if id == app_id {
            app.launch(&[gfile], gio::AppLaunchContext::NONE)
                .map_err(|e| FilesError::Io(e.to_string()))?;
            return Ok(());
        }
    }
    Err(FilesError::NotFound(format!(
        "Application '{app_id}' not found"
    )))
}

pub fn open_path_with_default_app(path: &Path) -> FilesResult<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        let _ = fs::metadata(path)?;
    }
    let uri = gio::File::for_path(path).uri();
    if gio::AppInfo::launch_default_for_uri(uri.as_str(), gio::AppLaunchContext::NONE).is_ok() {
        return Ok(());
    }
    let xdg = find_in_path("xdg-open").ok_or_else(|| {
        FilesError::Unsupported("No default handler or xdg-open utility available".into())
    })?;
    Command::new(xdg)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    if name.contains('\0') {
        return None;
    }
    let candidate_path = Path::new(name);
    if candidate_path.is_absolute() {
        return candidate_path
            .is_file()
            .then(|| candidate_path.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(name);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

pub fn resolve_terminal_executable(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(cfg_term) = configured {
        let trimmed = cfg_term.trim();
        if !trimmed.is_empty() {
            if let Some(found) = find_in_path(trimmed) {
                return Some(found);
            }
        }
    }
    if let Ok(env_term) = std::env::var("TERMINAL") {
        let trimmed = env_term.trim();
        if !trimmed.is_empty() {
            if let Some(found) = find_in_path(trimmed) {
                return Some(found);
            }
        }
    }

    const FALLBACKS: &[&str] = &[
        "ptyxis",
        "kitty",
        "alacritty",
        "foot",
        "wezterm",
        "konsole",
        "gnome-terminal",
        "xfce4-terminal",
        "mate-terminal",
        "tilix",
        "lxterminal",
        "xterm",
    ];
    for candidate in FALLBACKS {
        if let Some(found) = find_in_path(candidate) {
            return Some(found);
        }
    }
    None
}

pub fn open_directory_in_terminal(
    directory: &Path,
    configured_terminal: Option<&str>,
) -> FilesResult<PathBuf> {
    if !directory.is_dir() {
        return Err(FilesError::NotFound(format!(
            "Directory '{}' does not exist",
            directory.display()
        )));
    }
    let term_bin = resolve_terminal_executable(configured_terminal).ok_or_else(|| {
        FilesError::Unsupported(
            "No terminal emulator found. Configure a terminal executable in Settings -> Advanced."
                .into(),
        )
    })?;

    // Spawn directly with `current_dir` via `execve` (zero shell command string assembly!)
    Command::new(&term_bin)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(term_bin)
}

/// Builds a safe direct `execve` argument vector for a user-defined Custom Action without invoking a shell.
pub fn build_custom_action_argv(
    spec: &CustomActionSpec,
    selected_paths: &[PathBuf],
    current_dir: &Path,
) -> FilesResult<(PathBuf, Vec<OsString>)> {
    if spec.program.trim().is_empty() || spec.program.contains('\0') {
        return Err(FilesError::InvalidInput(
            "Custom action program cannot be empty".into(),
        ));
    }
    let bin = find_in_path(spec.program.trim()).ok_or_else(|| {
        FilesError::NotFound(format!(
            "Custom action executable '{}' not found",
            spec.program
        ))
    })?;

    let first = selected_paths
        .first()
        .map(PathBuf::as_path)
        .unwrap_or(current_dir);
    let mut argv: Vec<OsString> = Vec::new();

    if spec.args.is_empty() {
        for p in selected_paths {
            argv.push(p.as_os_str().to_os_string());
        }
    } else {
        for token in &spec.args {
            match token.as_str() {
                "%f" => argv.push(first.as_os_str().to_os_string()),
                "%F" => {
                    for p in selected_paths {
                        argv.push(p.as_os_str().to_os_string());
                    }
                }
                "%d" => argv.push(current_dir.as_os_str().to_os_string()),
                "%n" => {
                    if let Some(name) = first.file_name() {
                        argv.push(name.to_os_string());
                    }
                }
                literal => argv.push(OsString::from(literal)),
            }
        }
    }

    Ok((bin, argv))
}

pub fn execute_custom_action(
    spec: &CustomActionSpec,
    selected_paths: &[PathBuf],
    current_dir: &Path,
) -> FilesResult<()> {
    let (bin, argv) = build_custom_action_argv(spec, selected_paths, current_dir)?;
    Command::new(bin)
        .args(argv)
        .current_dir(current_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}
