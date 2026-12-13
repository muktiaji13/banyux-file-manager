// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Asynchronous file search engine supporting:
// 1. Native symlink-loop-immune filesystem traversal
// 2. On-demand WAL SQLite Search Index cache backend (zero background daemon)
// 3. Optional external `plocate` / `locate` index backend
// 4. Content substring search (`Contains text...`) and `xattr`/SQLite Tag & Rating filters.

use crate::config::{SortKey, SortOrder};
use crate::db::{Database, IndexedEntryRow};
use crate::error::FilesResult;
use crate::fs_listing::{inspect_path, sort_entries, EntryCategory, FileEntry};
use crate::metadata::read_item_annotation;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const MAX_CONTENT_GREP_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchScope {
    CurrentDirectory(PathBuf),
    Recursive(PathBuf),
    Home(PathBuf),
    CustomLocation(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchTypeFilter {
    Any,
    Folders,
    Files,
    Images,
    Documents,
    Audio,
    Video,
    Archives,
    Code,
}

impl SearchTypeFilter {
    pub fn matches(self, entry: &FileEntry) -> bool {
        match self {
            Self::Any => true,
            Self::Folders => entry.is_dir,
            Self::Files => !entry.is_dir,
            Self::Images => entry.category == EntryCategory::Image,
            Self::Documents => {
                matches!(entry.category, EntryCategory::Pdf | EntryCategory::TextCode)
            }
            Self::Audio => entry.category == EntryCategory::Audio,
            Self::Video => entry.category == EntryCategory::Video,
            Self::Archives => entry.category == EntryCategory::Archive,
            Self::Code => entry.category == EntryCategory::TextCode,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchQuery {
    pub scope: SearchScope,
    pub name_contains: String,
    pub extension: Option<String>,
    pub content_contains: Option<String>,
    pub tag_filter: Option<String>,
    pub min_rating: Option<u8>,
    pub type_filter: SearchTypeFilter,
    pub min_size_bytes: Option<u64>,
    pub max_size_bytes: Option<u64>,
    pub modified_after_epoch: Option<i64>,
    pub include_hidden: bool,
    pub max_results: usize,
    pub sort_key: SortKey,
    pub sort_order: SortOrder,
    pub use_index_backend: bool,
    pub db: Option<Database>,
}

impl SearchQuery {
    pub fn simple_recursive(root: PathBuf, needle: &str, include_hidden: bool) -> Self {
        Self {
            scope: SearchScope::Recursive(root),
            name_contains: needle.to_string(),
            extension: None,
            content_contains: None,
            tag_filter: None,
            min_rating: None,
            type_filter: SearchTypeFilter::Any,
            min_size_bytes: None,
            max_size_bytes: None,
            modified_after_epoch: None,
            include_hidden,
            max_results: 1_500,
            sort_key: SortKey::Name,
            sort_order: SortOrder::Ascending,
            use_index_backend: false,
            db: None,
        }
    }

    fn matches_entry(&self, entry: &FileEntry) -> bool {
        if entry.is_hidden && !self.include_hidden {
            return false;
        }
        if !self.type_filter.matches(entry) {
            return false;
        }
        let needle = self.name_contains.trim().to_ascii_lowercase();
        if !needle.is_empty() && !entry.name.to_ascii_lowercase().contains(&needle) {
            return false;
        }
        if let Some(ext_want) = &self.extension {
            let clean_ext = ext_want.trim().trim_start_matches('.').to_ascii_lowercase();
            if !clean_ext.is_empty() {
                let actual_ext = entry
                    .path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if actual_ext != clean_ext {
                    return false;
                }
            }
        }
        if let Some(min_sz) = self.min_size_bytes {
            if entry.size_bytes < min_sz {
                return false;
            }
        }
        if let Some(max_sz) = self.max_size_bytes {
            if entry.size_bytes > max_sz {
                return false;
            }
        }
        if let Some(since) = self.modified_after_epoch {
            if entry.modified_epoch < since {
                return false;
            }
        }
        let want_tag = self
            .tag_filter
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let want_rating = self.min_rating.filter(|r| *r > 0);
        if want_tag.is_some() || want_rating.is_some() {
            let ann = read_item_annotation(self.db.as_ref(), &entry.path);
            if let Some(tag) = want_tag {
                let tag_low = tag.to_ascii_lowercase();
                if !ann
                    .tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(&tag_low))
                {
                    return false;
                }
            }
            if let Some(min_r) = want_rating {
                if ann.rating < min_r {
                    return false;
                }
            }
        }
        if let Some(content_needle) = self
            .content_contains
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if entry.is_dir
                || entry.is_special_file
                || entry.is_broken_symlink
                || entry.size_bytes == 0
                || entry.size_bytes > MAX_CONTENT_GREP_BYTES
            {
                return false;
            }
            if !file_contains_text_case_insensitive(&entry.path, content_needle) {
                return false;
            }
        }
        true
    }
}

fn file_contains_text_case_insensitive(path: &Path, needle: &str) -> bool {
    let Ok(f) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    else {
        return false;
    };
    let mut buf = Vec::new();
    if f.take(MAX_CONTENT_GREP_BYTES)
        .read_to_end(&mut buf)
        .is_err()
    {
        return false;
    }
    if buf[..buf.len().min(4096)].contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    let needle_low = needle.to_ascii_lowercase();
    text.to_ascii_lowercase().contains(&needle_low)
}

#[derive(Debug, Clone, Default)]
pub struct SearchSnapshot {
    pub results: Vec<FileEntry>,
    pub errors: Vec<String>,
    pub scanned_dirs: usize,
    pub backend_used: String,
    pub finished: bool,
    pub cancelled: bool,
}

#[derive(Clone)]
pub struct SearchHandle {
    cancel_flag: Arc<AtomicBool>,
    state: Arc<Mutex<SearchSnapshot>>,
}

impl SearchHandle {
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn snapshot(&self) -> SearchSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub fn spawn_search(query: SearchQuery) -> SearchHandle {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let state = Arc::new(Mutex::new(SearchSnapshot::default()));

    let cf = cancel_flag.clone();
    let st = state.clone();
    thread::spawn(move || {
        execute_search_into(&query, &cf, &st);
    });

    SearchHandle { cancel_flag, state }
}

pub fn run_search_blocking(query: &SearchQuery, cancel: &AtomicBool) -> SearchSnapshot {
    let st = Arc::new(Mutex::new(SearchSnapshot::default()));
    execute_search_into(query, cancel, &st);
    let guard = st.lock().unwrap_or_else(|e| e.into_inner());
    guard.clone()
}

/// Builds or refreshes the local SQLite fast search index for `root_dir` on demand (no daemon).
pub fn rebuild_search_index_for_directory(
    db: &Database,
    root_dir: &Path,
    cancel: &AtomicBool,
) -> FilesResult<usize> {
    let root_str = root_dir.to_string_lossy().into_owned();
    let mut visited: HashSet<(u64, u64)> = HashSet::new();
    let mut queue = vec![root_dir.to_path_buf()];
    let mut rows = Vec::new();

    while let Some(dir) = queue.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Ok(meta) = fs::symlink_metadata(&dir) {
            if meta.file_type().is_symlink() || !visited.insert((meta.dev(), meta.ino())) {
                continue;
            }
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            if rows.len() >= 100_000 || cancel.load(Ordering::Relaxed) {
                break;
            }
            let child = item.path();
            let Ok(entry) = inspect_path(&child, false) else {
                continue;
            };
            if entry.is_dir && !entry.is_symlink {
                queue.push(child.clone());
            }
            let ext_low = child
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            rows.push(IndexedEntryRow {
                path: child.to_string_lossy().into_owned(),
                root_dir: root_str.clone(),
                name_lower: entry.name.to_ascii_lowercase(),
                ext_lower: ext_low,
                is_dir: entry.is_dir,
                is_hidden: entry.is_hidden,
                size_bytes: entry.size_bytes,
                modified_epoch: entry.modified_epoch,
            });
        }
    }

    db.replace_search_index_for_root(root_dir, &rows)
}

fn find_external_locate() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for bin in ["plocate", "locate"] {
        for dir in std::env::split_paths(&path_var) {
            let full = dir.join(bin);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

fn try_external_locate(root: &Path, needle: &str, limit: usize) -> Option<Vec<PathBuf>> {
    if needle.trim().is_empty() {
        return None;
    }
    let bin = find_external_locate()?;
    let out = Command::new(bin)
        .args(["-i", "-l", &limit.clamp(10, 20_000).to_string(), "--"])
        .arg(needle.trim())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let paths: Vec<PathBuf> = text
        .lines()
        .map(|l| PathBuf::from(l.trim()))
        .filter(|p| p.starts_with(root))
        .collect();
    (!paths.is_empty()).then_some(paths)
}

fn execute_search_into(
    query: &SearchQuery,
    cancel: &AtomicBool,
    state: &Arc<Mutex<SearchSnapshot>>,
) {
    let (root, recursive) = match &query.scope {
        SearchScope::CurrentDirectory(p) => (p.clone(), false),
        SearchScope::Recursive(p) => (p.clone(), true),
        SearchScope::Home(p) => (p.clone(), true),
        SearchScope::CustomLocation(p) => (p.clone(), true),
    };
    let limit = query.max_results.clamp(1, 50_000);

    // Optional Fast Index Backend (SQLite index cache or external plocate/locate)
    if recursive && query.use_index_backend {
        let needle_low = query.name_contains.trim().to_ascii_lowercase();
        if let Some(db) = &query.db {
            let mut indexed = db
                .query_search_index(
                    &root,
                    &needle_low,
                    query.extension.as_deref(),
                    query.include_hidden,
                    limit * 4,
                )
                .ok()
                .flatten();
            if indexed.is_none() {
                let _ = rebuild_search_index_for_directory(db, &root, cancel);
                indexed = db
                    .query_search_index(
                        &root,
                        &needle_low,
                        query.extension.as_deref(),
                        query.include_hidden,
                        limit * 4,
                    )
                    .ok()
                    .flatten();
            }
            if let Some(candidate_paths) = indexed {
                let mut hits = Vec::new();
                for p in candidate_paths {
                    if cancel.load(Ordering::Relaxed) {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.cancelled = true;
                        guard.finished = true;
                        return;
                    }
                    if let Ok(entry) = inspect_path(&p, false) {
                        if query.matches_entry(&entry) {
                            hits.push(entry);
                            if hits.len() >= limit {
                                break;
                            }
                        }
                    }
                }
                sort_entries(&mut hits, query.sort_key, query.sort_order, true);
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.results = hits;
                guard.backend_used = "SQLite Search Index".to_string();
                guard.finished = true;
                return;
            }
        }

        if let Some(ext_paths) = try_external_locate(&root, &query.name_contains, limit * 4) {
            let mut hits = Vec::new();
            for p in ext_paths {
                if let Ok(entry) = inspect_path(&p, false) {
                    if query.matches_entry(&entry) {
                        hits.push(entry);
                        if hits.len() >= limit {
                            break;
                        }
                    }
                }
            }
            sort_entries(&mut hits, query.sort_key, query.sort_order, true);
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.results = hits;
            guard.backend_used = "External plocate/locate".to_string();
            guard.finished = true;
            return;
        }
    }

    let mut visited_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut queue: Vec<PathBuf> = vec![root];

    while let Some(dir) = queue.pop() {
        if cancel.load(Ordering::Relaxed) {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancelled = true;
            guard.finished = true;
            return;
        }

        if let Ok(meta) = fs::symlink_metadata(&dir) {
            if meta.file_type().is_symlink() || !visited_inodes.insert((meta.dev(), meta.ino())) {
                continue;
            }
        }

        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(err) => {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                if guard.errors.len() < 50 {
                    guard.errors.push(format!("{}: {err}", dir.display()));
                }
                continue;
            }
        };

        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.scanned_dirs += 1;
            if guard.backend_used.is_empty() {
                guard.backend_used = "Filesystem Walk".to_string();
            }
        }

        let mut batch_hits = Vec::new();
        for item_res in rd {
            if cancel.load(Ordering::Relaxed) {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                guard.cancelled = true;
                guard.finished = true;
                return;
            }
            let Ok(item) = item_res else {
                continue;
            };
            let child_path: PathBuf = item.path();
            let Ok(entry) = inspect_path(&child_path, false) else {
                continue;
            };
            if recursive
                && entry.is_dir
                && !entry.is_symlink
                && (!entry.is_hidden || query.include_hidden)
            {
                queue.push(child_path.clone());
            }
            if query.matches_entry(&entry) {
                batch_hits.push(entry);
            }
        }

        if !batch_hits.is_empty() {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            for hit in batch_hits {
                if guard.results.len() >= limit {
                    break;
                }
                guard.results.push(hit);
            }
            if guard.results.len() >= limit {
                sort_entries(&mut guard.results, query.sort_key, query.sort_order, true);
                guard.finished = true;
                return;
            }
        }
    }

    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if guard.backend_used.is_empty() {
        guard.backend_used = "Filesystem Walk".to_string();
    }
    sort_entries(&mut guard.results, query.sort_key, query.sort_order, true);
    guard.finished = true;
}

pub fn reveal_parent_directory(target: &Path) -> Option<PathBuf> {
    target.parent().map(Path::to_path_buf)
}
