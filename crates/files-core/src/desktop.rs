// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Linux Desktop & Storage Integration Backends:
// - XDG user-dirs.dirs & Places discovery (with full-color Freedesktop icon names)
// - Storage partitions (`/proc/mounts` + `statvfs` disk usage) + GIO/UDisks2 removable volumes
// - GVFS Remote Network backend (`sftp://`, `smb://`, `ftp://`, `ftps://`, `dav://`, `davs://`)
// - Freedesktop `~/.local/share/recently-used.xbel` recent files parser
// - GIO MIME application associations & shell-free `execve` terminal/custom-action spawner.

use crate::config::CustomActionSpec;
use crate::error::{FilesError, FilesResult};
use crate::fs_listing::query_disk_space;
use crate::navigation::VirtualLocation;
use gio::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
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
    pub device_node: Option<String>,
    pub fs_type: Option<String>,
    pub uuid_or_id: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub can_unmount: bool,
    pub can_eject: bool,
    pub is_mounted: bool,
    pub is_system_partition: bool,
    pub is_network_mount: bool,
}

impl MountedDeviceInfo {
    pub fn used_fraction(&self) -> f64 {
        if self.total_bytes > 0 {
            (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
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
        icon_name: "user-home".to_string(),
        location: VirtualLocation::Filesystem(home_dir.to_path_buf()),
        is_bookmark: false,
        bookmark_id: None,
    }];

    let candidates: &[(&str, &str, &str, &str)] = &[
        ("XDG_DESKTOP_DIR", "Desktop", "Desktop", "user-desktop"),
        (
            "XDG_DOCUMENTS_DIR",
            "Documents",
            "Documents",
            "folder-documents",
        ),
        (
            "XDG_DOWNLOAD_DIR",
            "Downloads",
            "Downloads",
            "folder-download",
        ),
        ("XDG_MUSIC_DIR", "Music", "Music", "folder-music"),
        (
            "XDG_PICTURES_DIR",
            "Pictures",
            "Pictures",
            "folder-pictures",
        ),
        ("XDG_VIDEOS_DIR", "Videos", "Videos", "folder-videos"),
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

    let projects_dir = home_dir.join("Projects");
    if projects_dir.is_dir() {
        out.push(PlacesEntry {
            label: "Projects".to_string(),
            icon_name: "folder-development".to_string(),
            location: VirtualLocation::Filesystem(projects_dir),
            is_bookmark: false,
            bookmark_id: None,
        });
    }

    out.push(PlacesEntry {
        label: "Trash".to_string(),
        icon_name: "user-trash".to_string(),
        location: VirtualLocation::Trash,
        is_bookmark: false,
        bookmark_id: None,
    });

    out
}

fn unescape_proc_mounts_field(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn friendly_partition_label(mount_point: &Path, dev_node: &str) -> String {
    let mp_str = mount_point.to_string_lossy();
    if mp_str == "/" {
        return "root".to_string();
    }
    if let Some(name) = mount_point
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    {
        if !name.is_empty() {
            return name;
        }
    }
    Path::new(dev_node)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| mp_str.into_owned())
}

fn is_relevant_block_mount(dev: &str, mp: &str, fs_type: &str) -> bool {
    if mp.starts_with("/proc")
        || mp.starts_with("/sys")
        || mp.starts_with("/dev")
        || mp.starts_with("/run/credentials")
        || mp.starts_with("/var/lib/docker")
        || mp.starts_with("/snap/")
        || fs_type == "squashfs"
        || fs_type == "tmpfs"
        || fs_type == "devtmpfs"
        || fs_type == "overlay"
    {
        return false;
    }
    dev.starts_with("/dev/sd")
        || dev.starts_with("/dev/nvme")
        || dev.starts_with("/dev/vd")
        || dev.starts_with("/dev/mmcblk")
        || dev.starts_with("/dev/mapper/")
        || dev.starts_with("/dev/dm-")
        || dev.starts_with("/dev/sr")
}

pub fn gvfs_runtime_root() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")))
        .join("gvfs")
}

pub fn list_active_gvfs_mounts() -> Vec<MountedDeviceInfo> {
    let mut out = Vec::new();
    let root = gvfs_runtime_root();
    let Ok(rd) = fs::read_dir(&root) else {
        return out;
    };
    for item in rd.flatten() {
        let p = item.path();
        if !p.is_dir() {
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        let ds = query_disk_space(&p).unwrap_or_default();
        out.push(MountedDeviceInfo {
            name: name.clone(),
            mount_path: Some(p),
            device_node: None,
            fs_type: Some("gvfs".to_string()),
            uuid_or_id: name,
            total_bytes: ds.total_bytes,
            used_bytes: ds.used_bytes,
            available_bytes: ds.available_bytes,
            can_unmount: true,
            can_eject: false,
            is_mounted: true,
            is_system_partition: false,
            is_network_mount: true,
        });
    }
    out
}

pub fn list_mounted_and_removable_devices() -> Vec<MountedDeviceInfo> {
    let mut list = Vec::new();
    let mut seen_mount_paths: HashSet<PathBuf> = HashSet::new();
    let mut seen_dev_nodes: HashSet<String> = HashSet::new();

    // 1. GIO removable & user mounts
    let monitor = gio::VolumeMonitor::get();
    for mount in monitor.mounts() {
        let root = mount.root();
        let path_opt = root.path();
        let name = mount.name().to_string();
        let uuid = mount
            .uuid()
            .map(|u| u.to_string())
            .unwrap_or_else(|| name.clone());
        let ds = path_opt
            .as_deref()
            .and_then(query_disk_space)
            .unwrap_or_default();
        let is_net = path_opt
            .as_ref()
            .is_some_and(|p| p.starts_with(gvfs_runtime_root()));
        if let Some(ref p) = path_opt {
            seen_mount_paths.insert(p.clone());
        }
        list.push(MountedDeviceInfo {
            name,
            mount_path: path_opt,
            device_node: None,
            fs_type: None,
            uuid_or_id: uuid,
            total_bytes: ds.total_bytes,
            used_bytes: ds.used_bytes,
            available_bytes: ds.available_bytes,
            can_unmount: mount.can_unmount(),
            can_eject: mount.can_eject(),
            is_mounted: true,
            is_system_partition: false,
            is_network_mount: is_net,
        });
    }

    // 2. Real Linux block partitions from `/proc/mounts` (e.g. `root`, `boot`, `efi`, external drives)
    if let Ok(proc_mounts) = fs::read_to_string("/proc/mounts") {
        for line in proc_mounts.lines() {
            let mut parts = line.split_whitespace();
            let (Some(dev_raw), Some(mp_raw), Some(fstype)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let dev = unescape_proc_mounts_field(dev_raw);
            let mp_str = unescape_proc_mounts_field(mp_raw);
            if !is_relevant_block_mount(&dev, &mp_str, fstype) {
                continue;
            }
            let mp = PathBuf::from(&mp_str);
            if seen_mount_paths.contains(&mp) || !seen_dev_nodes.insert(dev.clone()) {
                continue;
            }
            seen_mount_paths.insert(mp.clone());

            let is_sys = matches!(
                mp_str.as_str(),
                "/" | "/boot" | "/efi" | "/boot/efi" | "/home"
            );
            let ds = query_disk_space(&mp).unwrap_or_default();
            let label = friendly_partition_label(&mp, &dev);

            list.push(MountedDeviceInfo {
                name: label,
                mount_path: Some(mp),
                device_node: Some(dev.clone()),
                fs_type: Some(fstype.to_string()),
                uuid_or_id: dev,
                total_bytes: ds.total_bytes,
                used_bytes: ds.used_bytes,
                available_bytes: ds.available_bytes,
                can_unmount: !is_sys,
                can_eject: false,
                is_mounted: true,
                is_system_partition: is_sys,
                is_network_mount: false,
            });
        }
    }

    // 3. Active GVFS network shares not already in VolumeMonitor
    for net in list_active_gvfs_mounts() {
        if let Some(ref mp) = net.mount_path {
            if !seen_mount_paths.contains(mp) {
                seen_mount_paths.insert(mp.clone());
                list.push(net);
            }
        }
    }

    // 4. Unmounted removable GIO volumes
    for vol in monitor.volumes() {
        if vol.get_mount().is_some() {
            continue;
        }
        let dev_node = vol.identifier("unix-device").map(|s| s.to_string());
        if let Some(ref dn) = dev_node {
            if seen_dev_nodes.contains(dn) {
                continue;
            }
        }
        let name = vol.name().to_string();
        let uuid = vol
            .uuid()
            .map(|u| u.to_string())
            .or_else(|| dev_node.clone())
            .unwrap_or_else(|| name.clone());
        list.push(MountedDeviceInfo {
            name,
            mount_path: None,
            device_node: dev_node,
            fs_type: None,
            uuid_or_id: uuid,
            total_bytes: 0,
            used_bytes: 0,
            available_bytes: 0,
            can_unmount: false,
            can_eject: vol.can_eject(),
            is_mounted: false,
            is_system_partition: false,
            is_network_mount: false,
        });
    }

    list
}

pub fn unmount_device_by_path(mount_path: &Path) -> FilesResult<()> {
    if matches!(
        mount_path.to_string_lossy().as_ref(),
        "/" | "/boot" | "/efi" | "/boot/efi" | "/home"
    ) {
        return Err(FilesError::Unsupported(
            "Refusing to unmount active core system partition".into(),
        ));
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
    }

    if let Some(udisks) = find_in_path("udisksctl") {
        // Resolve underlying block device from /proc/mounts if available
        if let Ok(proc_mounts) = fs::read_to_string("/proc/mounts") {
            for line in proc_mounts.lines() {
                let mut parts = line.split_whitespace();
                if let (Some(dev_raw), Some(mp_raw)) = (parts.next(), parts.next()) {
                    let mp = PathBuf::from(unescape_proc_mounts_field(mp_raw));
                    if mp == mount_path {
                        let dev = unescape_proc_mounts_field(dev_raw);
                        let out = Command::new(&udisks)
                            .args(["unmount", "-b", &dev, "--no-user-interaction"])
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
    }

    Err(FilesError::NotFound(format!(
        "Unable to unmount '{}'",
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
    let mut target_dev = if uuid_or_id.starts_with("/dev/") {
        Some(uuid_or_id.to_string())
    } else {
        None
    };

    if target_dev.is_none() {
        for vol in monitor.volumes() {
            let id = vol
                .uuid()
                .map(|u| u.to_string())
                .unwrap_or_else(|| vol.name().to_string());
            if id == uuid_or_id {
                target_dev = vol.identifier("unix-device").map(|s| s.to_string());
                break;
            }
        }
    }

    if let Some(dev) = target_dev {
        if let Some(udisks) = find_in_path("udisksctl") {
            let out = Command::new(udisks)
                .args(["mount", "-b", &dev, "--no-user-interaction"])
                .output()?;
            if out.status.success() {
                return Ok(());
            }
        }
        if let Some(gio_bin) = find_in_path("gio") {
            let out = Command::new(gio_bin).args(["mount", "-d", &dev]).output()?;
            if out.status.success() {
                return Ok(());
            }
            return Err(FilesError::Io(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
    }

    Err(FilesError::Unsupported(format!(
        "Unable to mount volume '{uuid_or_id}'"
    )))
}

/// Mounts a remote GVFS URI (`sftp://`, `smb://`, `ftp://`, `ftps://`, `dav://`, `davs://`)
/// via `gio mount` (direct `execve`, no shell) and returns the mounted GVFS path if available.
pub fn connect_remote_gvfs_uri(raw_uri: &str) -> FilesResult<Option<PathBuf>> {
    let uri = raw_uri.trim();
    if uri.is_empty() || uri.contains('\0') {
        return Err(FilesError::InvalidInput(
            "Remote URI cannot be empty".into(),
        ));
    }
    let allowed_schemes = [
        "sftp://", "smb://", "ftp://", "ftps://", "dav://", "davs://",
    ];
    if !allowed_schemes.iter().any(|s| uri.starts_with(s)) {
        return Err(FilesError::Unsupported(
            "Supported remote schemes: sftp://, smb://, ftp://, ftps://, dav://, davs://".into(),
        ));
    }

    let gfile = gio::File::for_uri(uri);
    if let Some(existing_path) = gfile.path() {
        if existing_path.is_dir() {
            return Ok(Some(existing_path));
        }
    }

    let gio_bin = find_in_path("gio")
        .ok_or_else(|| FilesError::Unsupported("gio CLI utility is not installed".into()))?;
    let out = Command::new(gio_bin)
        .arg("mount")
        .arg(uri)
        .stdin(Stdio::null())
        .output()?;

    if let Some(mounted_path) = gio::File::for_uri(uri).path() {
        if mounted_path.is_dir() {
            return Ok(Some(mounted_path));
        }
    }
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.contains("Already mounted") {
            return Err(FilesError::Io(if stderr.is_empty() {
                format!("Failed mounting remote URI '{uri}'")
            } else {
                stderr
            }));
        }
    }
    Ok(gio::File::for_uri(uri).path())
}

fn percent_decode_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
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
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses Freedesktop `~/.local/share/recently-used.xbel` in reverse chronological order.
pub fn parse_freedesktop_recently_used_xbel(data_root: &Path, limit: usize) -> Vec<PathBuf> {
    let xbel_path = data_root.join("recently-used.xbel");
    let Ok(raw) = fs::read_to_string(xbel_path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();

    for chunk in raw.rsplit("<bookmark ") {
        if found.len() >= limit {
            break;
        }
        let Some(href_pos) = chunk.find("href=\"file://") else {
            continue;
        };
        let after = &chunk[href_pos + "href=\"file://".len()..];
        let Some(end_q) = after.find('"') else {
            continue;
        };
        let encoded_path = &after[..end_q];
        let decoded = percent_decode_simple(encoded_path)
            .replace("&amp;", "&")
            .replace("&apos;", "'")
            .replace("&quot;", "\"");
        let path = PathBuf::from(decoded);
        if path.is_absolute() && seen.insert(path.clone()) && fs::symlink_metadata(&path).is_ok() {
            found.push(path);
        }
    }
    found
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
        "banyux-terminal",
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

    Command::new(&term_bin)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(term_bin)
}

pub fn open_executable_in_terminal(
    executable: &Path,
    configured_terminal: Option<&str>,
) -> FilesResult<PathBuf> {
    let meta = fs::metadata(executable)?;
    if !meta.is_file() {
        return Err(FilesError::InvalidInput(format!(
            "'{}' is not a regular file",
            executable.display()
        )));
    }
    let work_dir = executable
        .parent()
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| Path::new("/"));
    let term_bin = resolve_terminal_executable(configured_terminal).ok_or_else(|| {
        FilesError::Unsupported(
            "No terminal emulator found. Configure a terminal executable in Settings -> Advanced."
                .into(),
        )
    })?;
    let term_name = term_bin
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let exec_flag = match term_name {
        "gnome-terminal" | "ptyxis" => "--",
        _ => "-e",
    };

    Command::new(&term_bin)
        .current_dir(work_dir)
        .arg(exec_flag)
        .arg("/bin/sh")
        .arg("-c")
        .arg("\"$1\"; rc=$?; printf '\\n[Exited with code %d] Press Enter to close... ' \"$rc\"; read -r _")
        .arg("banyux-run")
        .arg(executable)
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
