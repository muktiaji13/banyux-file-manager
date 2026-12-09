// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::error::{FilesError, FilesResult};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const MAX_CONFIG_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    Icons,
    Compact,
    Details,
}

impl ViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
            Self::Compact => "Compact",
            Self::Details => "Details",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    Name,
    Size,
    Type,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    Ascending,
    Descending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickActivation {
    DoubleClick,
    SingleClick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderOpenBehavior {
    SameTab,
    NewTab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveBackendPreference {
    Auto,
    Internal,
    Bsdtar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutsConfig {
    pub focus_location: String,
    pub go_back: String,
    pub go_forward: String,
    pub go_up: String,
    pub reload: String,
    pub new_tab: String,
    pub close_tab: String,
    pub reopen_tab: String,
    pub next_tab: String,
    pub prev_tab: String,
    pub toggle_split: String,
    pub toggle_sidebar: String,
    pub toggle_info_panel: String,
    pub toggle_hidden: String,
    pub find_files: String,
    pub new_folder: String,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            focus_location: "<Control>l".to_string(),
            go_back: "<Alt>Left".to_string(),
            go_forward: "<Alt>Right".to_string(),
            go_up: "<Alt>Up".to_string(),
            reload: "<Control>r".to_string(),
            new_tab: "<Control>t".to_string(),
            close_tab: "<Control>w".to_string(),
            reopen_tab: "<Control><Shift>t".to_string(),
            next_tab: "<Control>Tab".to_string(),
            prev_tab: "<Control><Shift>Tab".to_string(),
            toggle_split: "F3".to_string(),
            toggle_sidebar: "F9".to_string(),
            toggle_info_panel: "F11".to_string(),
            toggle_hidden: "<Control>h".to_string(),
            find_files: "<Control>f".to_string(),
            new_folder: "<Control><Shift>n".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomActionSpec {
    pub id: String,
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
    pub for_directories: bool,
    pub for_files: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // General
    pub startup_location: Option<String>,
    pub restore_session_tabs: bool,
    pub default_view_mode: ViewMode,
    pub default_sort_key: SortKey,
    pub default_sort_order: SortOrder,
    pub folders_first: bool,

    // Appearance
    pub theme: ThemePreference,
    pub icon_size_px: u32,
    pub show_sidebar: bool,
    pub show_toolbar: bool,
    pub show_preview_panel: bool,
    pub show_info_panel: bool,

    // Behavior
    pub click_activation: ClickActivation,
    pub show_hidden_files: bool,
    pub confirm_trash: bool,
    pub confirm_permanent_delete: bool,
    pub folder_open_behavior: FolderOpenBehavior,

    // Performance
    pub enable_thumbnails: bool,
    pub enable_media_pdf_thumbnails: bool,
    pub thumbnail_cache_limit_mib: u32,
    pub max_thumbnail_source_mib: u32,
    pub max_preview_text_kib: u32,
    pub search_max_results: usize,
    pub enable_search_index: bool,

    // Advanced
    pub terminal_executable: Option<String>,
    pub archive_backend: ArchiveBackendPreference,
    pub log_level: String,
    pub shortcuts: ShortcutsConfig,
    pub custom_actions: Vec<CustomActionSpec>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            startup_location: None,
            restore_session_tabs: true,
            default_view_mode: ViewMode::Icons,
            default_sort_key: SortKey::Name,
            default_sort_order: SortOrder::Ascending,
            folders_first: true,
            theme: ThemePreference::Dark,
            icon_size_px: 64,
            show_sidebar: true,
            show_toolbar: true,
            show_preview_panel: true,
            show_info_panel: false,
            click_activation: ClickActivation::DoubleClick,
            show_hidden_files: false,
            confirm_trash: false,
            confirm_permanent_delete: true,
            folder_open_behavior: FolderOpenBehavior::SameTab,
            enable_thumbnails: true,
            enable_media_pdf_thumbnails: true,
            thumbnail_cache_limit_mib: 128,
            max_thumbnail_source_mib: 32,
            max_preview_text_kib: 64,
            search_max_results: 1_500,
            enable_search_index: false,
            terminal_executable: None,
            archive_backend: ArchiveBackendPreference::Auto,
            log_level: "info".to_string(),
            shortcuts: ShortcutsConfig::default(),
            custom_actions: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn sanitized(mut self) -> Self {
        self.icon_size_px = self.icon_size_px.clamp(24, 128);
        self.thumbnail_cache_limit_mib = self.thumbnail_cache_limit_mib.clamp(16, 2048);
        self.max_thumbnail_source_mib = self.max_thumbnail_source_mib.clamp(1, 256);
        self.max_preview_text_kib = self.max_preview_text_kib.clamp(4, 512);
        self.search_max_results = self.search_max_results.clamp(50, 20_000);
        // Never allow permanent deletion without confirmation in sanitized config
        if !self.confirm_permanent_delete {
            self.confirm_permanent_delete = true;
        }
        if let Some(term) = &self.terminal_executable {
            if term.trim().is_empty() || term.contains('\0') {
                self.terminal_executable = None;
            }
        }
        self.custom_actions.retain(|act| {
            !act.id.trim().is_empty()
                && !act.label.trim().is_empty()
                && !act.program.trim().is_empty()
                && !act.program.contains('\0')
        });
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub home_dir: PathBuf,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
    pub database_file: PathBuf,
    pub trash_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub thumbnails_dir: PathBuf,
}

impl AppPaths {
    pub fn from_roots(
        home_dir: &Path,
        config_root: &Path,
        data_root: &Path,
        cache_root: &Path,
    ) -> Self {
        let config_dir = config_root.join("banyux-files");
        let data_dir = data_root.join("banyux-files");
        let cache_dir = cache_root.join("banyux-files");
        Self {
            home_dir: home_dir.to_path_buf(),
            config_file: config_dir.join("config.toml"),
            config_dir,
            database_file: data_dir.join("files.db"),
            data_dir,
            trash_dir: data_root.join("Trash"),
            thumbnails_dir: cache_dir.join("thumbnails"),
            cache_dir,
        }
    }

    pub fn from_env() -> FilesResult<Self> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                FilesError::UnsafePath("HOME environment variable is missing or relative".into())
            })?;
        let config_root = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let data_root = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        let cache_root = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".cache"));

        Ok(Self::from_roots(
            &home,
            &config_root,
            &data_root,
            &cache_root,
        ))
    }

    pub fn ensure_directories(&self) -> FilesResult<()> {
        for dir in [
            &self.config_dir,
            &self.data_dir,
            &self.cache_dir,
            &self.thumbnails_dir,
            &self.trash_dir.join("files"),
            &self.trash_dir.join("info"),
        ] {
            ensure_dir_no_symlink(dir, 0o700)?;
        }
        Ok(())
    }
}

pub fn ensure_dir_no_symlink(path: &Path, mode: u32) -> FilesResult<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(FilesError::UnsafePath(format!(
                "Directory '{}' is a symbolic link",
                path.display()
            )));
        }
        if !meta.is_dir() {
            return Err(FilesError::UnsafePath(format!(
                "Path '{}' exists and is not a directory",
                path.display()
            )));
        }
        return Ok(());
    }
    fs::create_dir_all(path)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    Ok(())
}

pub fn read_text_no_follow(path: &Path, max_bytes: usize) -> FilesResult<String> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(FilesError::UnsafePath(format!(
            "Refusing to follow symbolic link '{}'",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(FilesError::UnsafePath(format!(
            "Path '{}' is not a regular file",
            path.display()
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Err(FilesError::InvalidInput(format!(
            "File '{}' exceeds {} bytes",
            path.display(),
            max_bytes
        )));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut buf)?;
    String::from_utf8(buf).map_err(|e| FilesError::InvalidInput(e.to_string()))
}

pub fn write_atomic_no_follow(path: &Path, bytes: &[u8], mode: u32) -> FilesResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| FilesError::UnsafePath("Target path has no parent directory".into()))?;
    ensure_dir_no_symlink(parent, 0o700)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(FilesError::UnsafePath(format!(
                "Refusing to overwrite symbolic link '{}'",
                path.display()
            )));
        }
    }
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_or_init(&self) -> FilesResult<AppConfig> {
        match fs::symlink_metadata(&self.path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(FilesError::UnsafePath(format!(
                        "Config '{}' is a symbolic link",
                        self.path.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = AppConfig::default();
                self.save(&cfg)?;
                return Ok(cfg);
            }
            Err(e) => return Err(FilesError::from(e)),
        }

        match read_text_no_follow(&self.path, MAX_CONFIG_BYTES).and_then(|raw| {
            toml::from_str::<AppConfig>(&raw)
                .map(AppConfig::sanitized)
                .map_err(|e| FilesError::InvalidInput(e.to_string()))
                .map_err(|err| (raw, err))
                .or_else(|(bad_raw, _)| {
                    let backup = self.path.with_extension("toml.corrupt");
                    let _ = write_atomic_no_follow(&backup, bad_raw.as_bytes(), 0o600);
                    let fallback = AppConfig::default();
                    self.save(&fallback)?;
                    Ok(fallback)
                })
        }) {
            Ok(cfg) => Ok(cfg),
            Err(FilesError::UnsafePath(msg)) => Err(FilesError::UnsafePath(msg)),
            Err(_) => {
                let fallback = AppConfig::default();
                self.save(&fallback)?;
                Ok(fallback)
            }
        }
    }

    pub fn save(&self, cfg: &AppConfig) -> FilesResult<()> {
        let clean = cfg.clone().sanitized();
        let raw = toml::to_string_pretty(&clean)
            .map_err(|e| FilesError::InvalidInput(format!("Failed serializing TOML: {e}")))?;
        write_atomic_no_follow(&self.path, raw.as_bytes(), 0o600)
    }
}
