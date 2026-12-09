// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::db::{ClosedTabRecord, PersistedTabRecord};
use crate::error::{FilesError, FilesResult};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VirtualLocation {
    Filesystem(PathBuf),
    Trash,
    Recent,
    RecentFiles,
    Network,
}

impl VirtualLocation {
    pub fn display_uri(&self) -> String {
        match self {
            Self::Filesystem(p) => p.to_string_lossy().into_owned(),
            Self::Trash => "trash://".to_string(),
            Self::Recent => "recent://".to_string(),
            Self::RecentFiles => "recent-files://".to_string(),
            Self::Network => "network://".to_string(),
        }
    }

    pub fn short_title(&self) -> String {
        match self {
            Self::Filesystem(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/".to_string()),
            Self::Trash => "Trash".to_string(),
            Self::Recent => "Recent Locations".to_string(),
            Self::RecentFiles => "Recent Files".to_string(),
            Self::Network => "Network".to_string(),
        }
    }

    pub fn as_filesystem_path(&self) -> Option<&Path> {
        match self {
            Self::Filesystem(p) => Some(p.as_path()),
            Self::Trash | Self::Recent | Self::RecentFiles | Self::Network => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreadcrumbSegment {
    pub label: String,
    pub target: VirtualLocation,
}

fn percent_decode_uri_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            let hi = (bytes[idx + 1] as char).to_digit(16);
            let lo = (bytes[idx + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                let decoded = ((h << 4) | l) as u8;
                if decoded != 0 {
                    out.push(decoded);
                }
                idx += 3;
                continue;
            }
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn normalize_lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
                if out.as_os_str().is_empty() {
                    out.push("/");
                }
            }
            Component::Normal(seg) => out.push(seg),
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

pub fn parse_location_input(
    raw_input: &str,
    home_dir: &Path,
    current_base: Option<&Path>,
) -> FilesResult<VirtualLocation> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err(FilesError::InvalidInput("Location cannot be empty".into()));
    }
    if trimmed.contains('\0') {
        return Err(FilesError::UnsafePath("Location contains NUL byte".into()));
    }
    if trimmed.eq_ignore_ascii_case("trash://") || trimmed.eq_ignore_ascii_case("trash:///") {
        return Ok(VirtualLocation::Trash);
    }
    if trimmed.eq_ignore_ascii_case("recent://") || trimmed.eq_ignore_ascii_case("recent:///") {
        return Ok(VirtualLocation::Recent);
    }
    if trimmed.eq_ignore_ascii_case("recent-files://")
        || trimmed.eq_ignore_ascii_case("recent-files:///")
    {
        return Ok(VirtualLocation::RecentFiles);
    }
    if trimmed.eq_ignore_ascii_case("network://") || trimmed.eq_ignore_ascii_case("network:///") {
        return Ok(VirtualLocation::Network);
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = if let Some(after_host) = rest.strip_prefix("localhost/") {
            format!("/{after_host}")
        } else if rest.starts_with('/') {
            rest.to_string()
        } else {
            return Err(FilesError::InvalidInput(format!(
                "Unsupported remote file URI '{trimmed}'"
            )));
        };
        let decoded = percent_decode_uri_path(&path_part);
        return Ok(VirtualLocation::Filesystem(normalize_lexical_path(
            Path::new(&decoded),
        )));
    }
    if trimmed.contains("://") {
        return Err(FilesError::Unsupported(format!(
            "Unsupported URI scheme in '{trimmed}'"
        )));
    }
    if trimmed == "~" {
        return Ok(VirtualLocation::Filesystem(normalize_lexical_path(
            home_dir,
        )));
    }
    if let Some(after_tilde) = trimmed.strip_prefix("~/") {
        return Ok(VirtualLocation::Filesystem(normalize_lexical_path(
            &home_dir.join(after_tilde),
        )));
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        Ok(VirtualLocation::Filesystem(normalize_lexical_path(
            candidate,
        )))
    } else {
        let base = current_base.unwrap_or(home_dir);
        Ok(VirtualLocation::Filesystem(normalize_lexical_path(
            &base.join(candidate),
        )))
    }
}

pub fn build_breadcrumbs(loc: &VirtualLocation, home_dir: &Path) -> Vec<BreadcrumbSegment> {
    match loc {
        VirtualLocation::Trash => vec![BreadcrumbSegment {
            label: "Trash".to_string(),
            target: VirtualLocation::Trash,
        }],
        VirtualLocation::Recent => vec![BreadcrumbSegment {
            label: "Recent Locations".to_string(),
            target: VirtualLocation::Recent,
        }],
        VirtualLocation::RecentFiles => vec![BreadcrumbSegment {
            label: "Recent Files".to_string(),
            target: VirtualLocation::RecentFiles,
        }],
        VirtualLocation::Network => vec![BreadcrumbSegment {
            label: "Network".to_string(),
            target: VirtualLocation::Network,
        }],
        VirtualLocation::Filesystem(path) => {
            if let Ok(rel_home) = path.strip_prefix(home_dir) {
                let mut crumbs = vec![BreadcrumbSegment {
                    label: "Home".to_string(),
                    target: VirtualLocation::Filesystem(home_dir.to_path_buf()),
                }];
                let mut acc = home_dir.to_path_buf();
                for comp in rel_home.components() {
                    if let Component::Normal(seg) = comp {
                        acc.push(seg);
                        crumbs.push(BreadcrumbSegment {
                            label: seg.to_string_lossy().into_owned(),
                            target: VirtualLocation::Filesystem(acc.clone()),
                        });
                    }
                }
                return crumbs;
            }

            let mut crumbs = vec![BreadcrumbSegment {
                label: "/".to_string(),
                target: VirtualLocation::Filesystem(PathBuf::from("/")),
            }];
            let mut acc = PathBuf::from("/");
            for comp in path.components() {
                if let Component::Normal(seg) = comp {
                    acc.push(seg);
                    crumbs.push(BreadcrumbSegment {
                        label: seg.to_string_lossy().into_owned(),
                        target: VirtualLocation::Filesystem(acc.clone()),
                    });
                }
            }
            crumbs
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneNavState {
    current: VirtualLocation,
    back_stack: Vec<VirtualLocation>,
    forward_stack: Vec<VirtualLocation>,
    pub selected_paths: Vec<PathBuf>,
}

impl PaneNavState {
    pub fn new(initial: VirtualLocation) -> Self {
        Self {
            current: initial,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            selected_paths: Vec::new(),
        }
    }

    pub fn current(&self) -> &VirtualLocation {
        &self.current
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    pub fn can_go_up(&self) -> bool {
        match &self.current {
            VirtualLocation::Filesystem(p) => p.parent().is_some() && p != Path::new("/"),
            VirtualLocation::Trash
            | VirtualLocation::Recent
            | VirtualLocation::RecentFiles
            | VirtualLocation::Network => false,
        }
    }

    pub fn navigate_to(&mut self, next: VirtualLocation) {
        if self.current == next {
            return;
        }
        let prev = std::mem::replace(&mut self.current, next);
        self.back_stack.push(prev);
        if self.back_stack.len() > 128 {
            self.back_stack.remove(0);
        }
        self.forward_stack.clear();
        self.selected_paths.clear();
    }

    pub fn go_back(&mut self) -> Option<&VirtualLocation> {
        let prev = self.back_stack.pop()?;
        let cur = std::mem::replace(&mut self.current, prev);
        self.forward_stack.push(cur);
        self.selected_paths.clear();
        Some(&self.current)
    }

    pub fn go_forward(&mut self) -> Option<&VirtualLocation> {
        let next = self.forward_stack.pop()?;
        let cur = std::mem::replace(&mut self.current, next);
        self.back_stack.push(cur);
        self.selected_paths.clear();
        Some(&self.current)
    }

    pub fn go_up(&mut self) -> Option<&VirtualLocation> {
        let parent = match &self.current {
            VirtualLocation::Filesystem(p) => p.parent().map(Path::to_path_buf),
            VirtualLocation::Trash
            | VirtualLocation::Recent
            | VirtualLocation::RecentFiles
            | VirtualLocation::Network => None,
        }?;
        if VirtualLocation::Filesystem(parent.clone()) == self.current {
            return None;
        }
        self.navigate_to(VirtualLocation::Filesystem(parent));
        Some(&self.current)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivePane {
    Primary,
    Secondary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabModel {
    pub id: u64,
    pub primary: PaneNavState,
    pub secondary: Option<PaneNavState>,
    pub split_enabled: bool,
    pub active_pane: ActivePane,
}

impl TabModel {
    pub fn new(id: u64, initial: VirtualLocation) -> Self {
        Self {
            id,
            primary: PaneNavState::new(initial),
            secondary: None,
            split_enabled: false,
            active_pane: ActivePane::Primary,
        }
    }

    pub fn title(&self) -> String {
        self.active_pane_state().current().short_title()
    }

    pub fn active_pane_state(&self) -> &PaneNavState {
        if self.split_enabled && self.active_pane == ActivePane::Secondary {
            if let Some(sec) = &self.secondary {
                return sec;
            }
        }
        &self.primary
    }

    pub fn active_pane_state_mut(&mut self) -> &mut PaneNavState {
        if self.split_enabled
            && self.active_pane == ActivePane::Secondary
            && self.secondary.is_some()
        {
            if let Some(sec) = &mut self.secondary {
                return sec;
            }
        }
        &mut self.primary
    }

    pub fn inactive_pane_location(&self) -> Option<&VirtualLocation> {
        if !self.split_enabled {
            return None;
        }
        match self.active_pane {
            ActivePane::Primary => self.secondary.as_ref().map(|s| s.current()),
            ActivePane::Secondary => Some(self.primary.current()),
        }
    }

    pub fn set_split_enabled(&mut self, enabled: bool, secondary_loc: Option<VirtualLocation>) {
        if enabled {
            let init_sec = secondary_loc.unwrap_or_else(|| self.primary.current().clone());
            if self.secondary.is_none() {
                self.secondary = Some(PaneNavState::new(init_sec));
            } else if let Some(sec_target) = Some(init_sec) {
                if let Some(sec) = &mut self.secondary {
                    if !self.split_enabled {
                        sec.navigate_to(sec_target);
                    }
                }
            }
            self.split_enabled = true;
            self.active_pane = ActivePane::Secondary;
        } else {
            self.split_enabled = false;
            self.active_pane = ActivePane::Primary;
            self.secondary = None;
        }
    }

    pub fn toggle_split(&mut self) -> bool {
        let next = !self.split_enabled;
        self.set_split_enabled(next, None);
        next
    }

    pub fn switch_active_pane(&mut self) -> ActivePane {
        if self.split_enabled && self.secondary.is_some() {
            self.active_pane = match self.active_pane {
                ActivePane::Primary => ActivePane::Secondary,
                ActivePane::Secondary => ActivePane::Primary,
            };
        } else {
            self.active_pane = ActivePane::Primary;
        }
        self.active_pane
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceTabs {
    next_id: u64,
    tabs: Vec<TabModel>,
    current_idx: usize,
}

impl WorkspaceTabs {
    pub fn new(initial: VirtualLocation) -> Self {
        let first = TabModel::new(1, initial);
        Self {
            next_id: 2,
            tabs: vec![first],
            current_idx: 0,
        }
    }

    pub fn tabs(&self) -> &[TabModel] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn current_index(&self) -> usize {
        self.current_idx
    }

    pub fn current_tab(&self) -> &TabModel {
        &self.tabs[self.current_idx]
    }

    pub fn current_tab_mut(&mut self) -> &mut TabModel {
        &mut self.tabs[self.current_idx]
    }

    pub fn open_tab(&mut self, loc: VirtualLocation) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(TabModel::new(id, loc));
        self.current_idx = self.tabs.len() - 1;
        id
    }

    pub fn duplicate_current_tab(&mut self) -> u64 {
        let src = self.current_tab().clone();
        let id = self.next_id;
        self.next_id += 1;
        let mut dup = TabModel::new(id, src.primary.current().clone());
        if src.split_enabled {
            let sec_loc = src.secondary.as_ref().map(|s| s.current().clone());
            dup.set_split_enabled(true, sec_loc);
            dup.active_pane = src.active_pane;
        }
        let insert_at = (self.current_idx + 1).min(self.tabs.len());
        self.tabs.insert(insert_at, dup);
        self.current_idx = insert_at;
        id
    }

    pub fn close_tab_at(&mut self, idx: usize) -> Option<(String, Option<String>, bool)> {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(idx);
        if self.current_idx >= self.tabs.len() {
            self.current_idx = self.tabs.len() - 1;
        } else if idx < self.current_idx {
            self.current_idx -= 1;
        }
        let pri = removed.primary.current().display_uri();
        let sec = if removed.split_enabled {
            removed.secondary.map(|s| s.current().display_uri())
        } else {
            None
        };
        Some((pri, sec, removed.split_enabled))
    }

    pub fn switch_to(&mut self, idx: usize) -> bool {
        if idx < self.tabs.len() {
            self.current_idx = idx;
            true
        } else {
            false
        }
    }

    pub fn cycle(&mut self, delta: isize) -> usize {
        if !self.tabs.is_empty() {
            let n = self.tabs.len() as isize;
            self.current_idx = (self.current_idx as isize + delta).rem_euclid(n) as usize;
        }
        self.current_idx
    }

    pub fn reorder_tab(&mut self, from_idx: usize, to_idx: usize) -> bool {
        if from_idx >= self.tabs.len() || to_idx >= self.tabs.len() || from_idx == to_idx {
            return false;
        }
        let active_id = self.tabs[self.current_idx].id;
        let item = self.tabs.remove(from_idx);
        self.tabs.insert(to_idx, item);
        if let Some(new_cur) = self.tabs.iter().position(|t| t.id == active_id) {
            self.current_idx = new_cur;
        }
        true
    }

    pub fn restore_closed_record(&mut self, rec: &ClosedTabRecord, home_dir: &Path) -> Option<u64> {
        let pri = parse_location_input(&rec.primary_path, home_dir, None).ok()?;
        let id = self.open_tab(pri);
        if rec.split_enabled {
            let sec = rec
                .secondary_path
                .as_deref()
                .and_then(|s| parse_location_input(s, home_dir, None).ok());
            self.current_tab_mut().set_split_enabled(true, sec);
        }
        Some(id)
    }

    pub fn export_session(&self) -> Vec<PersistedTabRecord> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| PersistedTabRecord {
                position: idx,
                primary_path: tab.primary.current().display_uri(),
                secondary_path: tab.secondary.as_ref().map(|s| s.current().display_uri()),
                split_enabled: tab.split_enabled,
                secondary_active: tab.split_enabled && tab.active_pane == ActivePane::Secondary,
                is_current: idx == self.current_idx,
            })
            .collect()
    }

    pub fn from_persisted_session(records: &[PersistedTabRecord], home_dir: &Path) -> Option<Self> {
        let mut tabs = Vec::new();
        let mut next_id = 1u64;
        let mut current_idx = 0usize;

        for rec in records {
            let Ok(pri_loc) = parse_location_input(&rec.primary_path, home_dir, None) else {
                continue;
            };
            if let VirtualLocation::Filesystem(p) = &pri_loc {
                if !p.is_dir() {
                    continue;
                }
            }
            let mut tab = TabModel::new(next_id, pri_loc);
            next_id += 1;
            if rec.split_enabled {
                let sec_loc = rec
                    .secondary_path
                    .as_deref()
                    .and_then(|s| parse_location_input(s, home_dir, None).ok())
                    .filter(|loc| match loc {
                        VirtualLocation::Filesystem(p) => p.is_dir(),
                        VirtualLocation::Trash
                        | VirtualLocation::Recent
                        | VirtualLocation::RecentFiles
                        | VirtualLocation::Network => true,
                    });
                tab.set_split_enabled(true, sec_loc);
                tab.active_pane = if rec.secondary_active {
                    ActivePane::Secondary
                } else {
                    ActivePane::Primary
                };
            }
            if rec.is_current {
                current_idx = tabs.len();
            }
            tabs.push(tab);
        }

        if tabs.is_empty() {
            None
        } else {
            Some(Self {
                next_id,
                current_idx: current_idx.min(tabs.len() - 1),
                tabs,
            })
        }
    }
}
