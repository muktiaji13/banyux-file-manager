// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::config::ensure_dir_no_symlink;
use crate::error::{FilesError, FilesResult};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkRecord {
    pub id: i64,
    pub label: String,
    pub path: String,
    pub icon_name: String,
    pub position: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTabRecord {
    pub position: usize,
    pub primary_path: String,
    pub secondary_path: Option<String>,
    pub split_enabled: bool,
    pub secondary_active: bool,
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedTabRecord {
    pub id: i64,
    pub primary_path: String,
    pub secondary_path: Option<String>,
    pub split_enabled: bool,
    pub closed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentLocationRecord {
    pub path: String,
    pub label: String,
    pub is_dir: bool,
    pub last_opened_at: i64,
    pub open_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferHistoryRecord {
    pub id: i64,
    pub kind: String,
    pub summary: String,
    pub destination: String,
    pub total_bytes: u64,
    pub status: String,
    pub error_message: Option<String>,
    pub finished_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailCacheRow {
    pub cache_key: String,
    pub source_path: String,
    pub source_mtime: i64,
    pub source_size: u64,
    pub thumb_path: String,
    pub thumb_bytes: u64,
    pub last_used_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ItemAnnotationRow {
    pub path: String,
    pub tags_csv: String,
    pub rating: u8,
    pub comment: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedEntryRow {
    pub path: String,
    pub root_dir: String,
    pub name_lower: String,
    pub ext_lower: String,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub size_bytes: u64,
    pub modified_epoch: i64,
}

#[derive(Debug, Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl Database {
    pub fn open(path: &Path) -> FilesResult<Self> {
        if let Some(parent) = path.parent() {
            ensure_dir_no_symlink(parent, 0o700)?;
        }
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(FilesError::UnsafePath(format!(
                    "Database path '{}' is a symbolic link",
                    path.display()
                )));
            }
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        };
        db.migrate()?;
        Ok(db)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn with_conn<T, F>(&self, f: F) -> FilesResult<T>
    where
        F: FnOnce(&mut Connection) -> FilesResult<T>,
    {
        let mut guard = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    fn migrate(&self) -> FilesResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS schema_migrations (
                    version INTEGER PRIMARY KEY,
                    applied_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS bookmarks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    label TEXT NOT NULL,
                    path TEXT NOT NULL UNIQUE,
                    icon_name TEXT NOT NULL DEFAULT 'folder-symbolic',
                    position INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS tab_sessions (
                    position INTEGER PRIMARY KEY,
                    primary_path TEXT NOT NULL,
                    secondary_path TEXT,
                    split_enabled INTEGER NOT NULL DEFAULT 0,
                    secondary_active INTEGER NOT NULL DEFAULT 0,
                    is_current INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS closed_tabs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    primary_path TEXT NOT NULL,
                    secondary_path TEXT,
                    split_enabled INTEGER NOT NULL DEFAULT 0,
                    closed_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS recent_locations (
                    path TEXT PRIMARY KEY,
                    label TEXT NOT NULL,
                    is_dir INTEGER NOT NULL DEFAULT 1,
                    last_opened_at INTEGER NOT NULL,
                    open_count INTEGER NOT NULL DEFAULT 1
                );
                CREATE INDEX IF NOT EXISTS idx_recent_last_opened
                    ON recent_locations(last_opened_at DESC);
                CREATE TABLE IF NOT EXISTS transfer_history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    kind TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    destination TEXT NOT NULL,
                    total_bytes INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL,
                    error_message TEXT,
                    finished_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS thumbnail_cache (
                    cache_key TEXT PRIMARY KEY,
                    source_path TEXT NOT NULL,
                    source_mtime INTEGER NOT NULL,
                    source_size INTEGER NOT NULL,
                    thumb_path TEXT NOT NULL,
                    thumb_bytes INTEGER NOT NULL,
                    last_used_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_thumb_last_used
                    ON thumbnail_cache(last_used_at ASC);
                CREATE TABLE IF NOT EXISTS item_annotations (
                    path TEXT PRIMARY KEY,
                    tags_csv TEXT NOT NULL DEFAULT '',
                    rating INTEGER NOT NULL DEFAULT 0,
                    comment TEXT NOT NULL DEFAULT '',
                    updated_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS search_index (
                    path TEXT PRIMARY KEY,
                    root_dir TEXT NOT NULL,
                    name_lower TEXT NOT NULL,
                    ext_lower TEXT NOT NULL,
                    is_dir INTEGER NOT NULL DEFAULT 0,
                    is_hidden INTEGER NOT NULL DEFAULT 0,
                    size_bytes INTEGER NOT NULL DEFAULT 0,
                    modified_epoch INTEGER NOT NULL DEFAULT 0,
                    indexed_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_search_root
                    ON search_index(root_dir);
                CREATE INDEX IF NOT EXISTS idx_search_name
                    ON search_index(name_lower);",
            )?;
            let now = now_unix_secs();
            tx.execute(
                "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
                params![now],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
                params![now],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn journal_mode(&self) -> FilesResult<String> {
        self.with_conn(|conn| {
            let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
            Ok(mode)
        })
    }

    // --- Bookmarks (Places Sidebar) ---
    pub fn list_bookmarks(&self) -> FilesResult<Vec<BookmarkRecord>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, label, path, icon_name, position
                 FROM bookmarks
                 ORDER BY position ASC, id ASC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(BookmarkRecord {
                        id: r.get(0)?,
                        label: r.get(1)?,
                        path: r.get(2)?,
                        icon_name: r.get(3)?,
                        position: r.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn add_bookmark(&self, label: &str, path: &Path, icon_name: &str) -> FilesResult<i64> {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Err(FilesError::InvalidInput(
                "Bookmark name cannot be empty".into(),
            ));
        }
        let path_str = path.to_string_lossy().into_owned();
        let icon = if icon_name.trim().is_empty() {
            "folder-symbolic"
        } else {
            icon_name.trim()
        };
        self.with_conn(|conn| {
            let next_pos: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM bookmarks",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            conn.execute(
                "INSERT INTO bookmarks (label, path, icon_name, position, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(path) DO UPDATE SET label = excluded.label",
                params![trimmed, path_str, icon, next_pos, now_unix_secs()],
            )?;
            let id: i64 = conn.query_row(
                "SELECT id FROM bookmarks WHERE path = ?1",
                params![path_str],
                |r| r.get(0),
            )?;
            Ok(id)
        })
    }

    pub fn rename_bookmark(&self, id: i64, new_label: &str) -> FilesResult<()> {
        let trimmed = new_label.trim();
        if trimmed.is_empty() {
            return Err(FilesError::InvalidInput(
                "Bookmark label cannot be empty".into(),
            ));
        }
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE bookmarks SET label = ?1 WHERE id = ?2",
                params![trimmed, id],
            )?;
            Ok(())
        })
    }

    pub fn remove_bookmark(&self, id: i64) -> FilesResult<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM bookmarks WHERE id = ?1", params![id])?;
            Ok(())
        })
    }

    pub fn reorder_bookmarks(&self, ordered_ids: &[i64]) -> FilesResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            for (idx, id) in ordered_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE bookmarks SET position = ?1 WHERE id = ?2",
                    params![idx as i64, id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    // --- Tab & Split Session Persistence ---
    pub fn save_tab_session(&self, tabs: &[PersistedTabRecord]) -> FilesResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM tab_sessions", [])?;
            for tab in tabs {
                tx.execute(
                    "INSERT INTO tab_sessions
                     (position, primary_path, secondary_path, split_enabled, secondary_active, is_current)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        tab.position as i64,
                        tab.primary_path,
                        tab.secondary_path,
                        i32::from(tab.split_enabled),
                        i32::from(tab.secondary_active),
                        i32::from(tab.is_current),
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn load_tab_session(&self) -> FilesResult<Vec<PersistedTabRecord>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT position, primary_path, secondary_path, split_enabled, secondary_active, is_current
                 FROM tab_sessions
                 ORDER BY position ASC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    let pos: i64 = r.get(0)?;
                    let split: i32 = r.get(3)?;
                    let sec_act: i32 = r.get(4)?;
                    let cur: i32 = r.get(5)?;
                    Ok(PersistedTabRecord {
                        position: pos.max(0) as usize,
                        primary_path: r.get(1)?,
                        secondary_path: r.get(2)?,
                        split_enabled: split != 0,
                        secondary_active: sec_act != 0,
                        is_current: cur != 0,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn push_closed_tab(
        &self,
        primary_path: &str,
        secondary_path: Option<&str>,
        split_enabled: bool,
    ) -> FilesResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO closed_tabs (primary_path, secondary_path, split_enabled, closed_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    primary_path,
                    secondary_path,
                    i32::from(split_enabled),
                    now_unix_secs()
                ],
            )?;
            conn.execute(
                "DELETE FROM closed_tabs WHERE id NOT IN (
                    SELECT id FROM closed_tabs ORDER BY id DESC LIMIT 30
                )",
                [],
            )?;
            Ok(())
        })
    }

    pub fn pop_closed_tab(&self) -> FilesResult<Option<ClosedTabRecord>> {
        self.with_conn(|conn| {
            let row = conn
                .query_row(
                    "SELECT id, primary_path, secondary_path, split_enabled, closed_at
                     FROM closed_tabs
                     ORDER BY id DESC
                     LIMIT 1",
                    [],
                    |r| {
                        let split: i32 = r.get(3)?;
                        Ok(ClosedTabRecord {
                            id: r.get(0)?,
                            primary_path: r.get(1)?,
                            secondary_path: r.get(2)?,
                            split_enabled: split != 0,
                            closed_at: r.get(4)?,
                        })
                    },
                )
                .optional()?;
            if let Some(found) = &row {
                conn.execute("DELETE FROM closed_tabs WHERE id = ?1", params![found.id])?;
            }
            Ok(row)
        })
    }

    // --- Recent Locations ---
    pub fn record_recent_location(&self, path: &Path, is_dir: bool) -> FilesResult<()> {
        let path_str = path.to_string_lossy().into_owned();
        if path_str.starts_with("trash://") {
            return Ok(());
        }
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&path_str)
            .to_string();
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO recent_locations (path, label, is_dir, last_opened_at, open_count)
                 VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(path) DO UPDATE SET
                   label = excluded.label,
                   is_dir = excluded.is_dir,
                   last_opened_at = excluded.last_opened_at,
                   open_count = recent_locations.open_count + 1",
                params![path_str, label, i32::from(is_dir), now_unix_secs()],
            )?;
            conn.execute(
                "DELETE FROM recent_locations WHERE path NOT IN (
                    SELECT path FROM recent_locations ORDER BY last_opened_at DESC LIMIT 100
                )",
                [],
            )?;
            Ok(())
        })
    }

    pub fn list_recent_locations(&self, limit: usize) -> FilesResult<Vec<RecentLocationRecord>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT path, label, is_dir, last_opened_at, open_count
                 FROM recent_locations
                 ORDER BY last_opened_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![limit as i64], |r| {
                    let is_d: i32 = r.get(2)?;
                    Ok(RecentLocationRecord {
                        path: r.get(0)?,
                        label: r.get(1)?,
                        is_dir: is_d != 0,
                        last_opened_at: r.get(3)?,
                        open_count: r.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    // --- Transfer History ---
    pub fn record_transfer_history(
        &self,
        kind: &str,
        summary: &str,
        destination: &str,
        total_bytes: u64,
        status: &str,
        error_message: Option<&str>,
    ) -> FilesResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO transfer_history
                 (kind, summary, destination, total_bytes, status, error_message, finished_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    kind,
                    summary,
                    destination,
                    total_bytes as i64,
                    status,
                    error_message,
                    now_unix_secs()
                ],
            )?;
            conn.execute(
                "DELETE FROM transfer_history WHERE id NOT IN (
                    SELECT id FROM transfer_history ORDER BY id DESC LIMIT 100
                )",
                [],
            )?;
            Ok(())
        })
    }

    pub fn list_transfer_history(&self, limit: usize) -> FilesResult<Vec<TransferHistoryRecord>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, kind, summary, destination, total_bytes, status, error_message, finished_at
                 FROM transfer_history
                 ORDER BY id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![limit as i64], |r| {
                    let bytes: i64 = r.get(4)?;
                    Ok(TransferHistoryRecord {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        summary: r.get(2)?,
                        destination: r.get(3)?,
                        total_bytes: bytes.max(0) as u64,
                        status: r.get(5)?,
                        error_message: r.get(6)?,
                        finished_at: r.get(7)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    // --- Thumbnail LRU Cache Index ---
    pub fn lookup_thumbnail(&self, cache_key: &str) -> FilesResult<Option<ThumbnailCacheRow>> {
        self.with_conn(|conn| {
            let row = conn
                .query_row(
                    "SELECT cache_key, source_path, source_mtime, source_size, thumb_path, thumb_bytes, last_used_at
                     FROM thumbnail_cache
                     WHERE cache_key = ?1",
                    params![cache_key],
                    |r| {
                        let sz: i64 = r.get(3)?;
                        let tb: i64 = r.get(5)?;
                        Ok(ThumbnailCacheRow {
                            cache_key: r.get(0)?,
                            source_path: r.get(1)?,
                            source_mtime: r.get(2)?,
                            source_size: sz.max(0) as u64,
                            thumb_path: r.get(4)?,
                            thumb_bytes: tb.max(0) as u64,
                            last_used_at: r.get(6)?,
                        })
                    },
                )
                .optional()?;
            if row.is_some() {
                let _ = conn.execute(
                    "UPDATE thumbnail_cache SET last_used_at = ?1 WHERE cache_key = ?2",
                    params![now_unix_secs(), cache_key],
                );
            }
            Ok(row)
        })
    }

    pub fn upsert_thumbnail(&self, row: &ThumbnailCacheRow) -> FilesResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO thumbnail_cache
                 (cache_key, source_path, source_mtime, source_size, thumb_path, thumb_bytes, last_used_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(cache_key) DO UPDATE SET
                   source_mtime = excluded.source_mtime,
                   source_size = excluded.source_size,
                   thumb_path = excluded.thumb_path,
                   thumb_bytes = excluded.thumb_bytes,
                   last_used_at = excluded.last_used_at",
                params![
                    row.cache_key,
                    row.source_path,
                    row.source_mtime,
                    row.source_size as i64,
                    row.thumb_path,
                    row.thumb_bytes as i64,
                    row.last_used_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn remove_thumbnail_row(&self, cache_key: &str) -> FilesResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM thumbnail_cache WHERE cache_key = ?1",
                params![cache_key],
            )?;
            Ok(())
        })
    }

    pub fn total_thumbnail_bytes(&self) -> FilesResult<u64> {
        self.with_conn(|conn| {
            let total: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(thumb_bytes), 0) FROM thumbnail_cache",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            Ok(total.max(0) as u64)
        })
    }

    pub fn evict_lru_thumbnails_over(&self, max_bytes: u64) -> FilesResult<Vec<PathBuf>> {
        self.with_conn(|conn| {
            let mut total: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(thumb_bytes), 0) FROM thumbnail_cache",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if total <= max_bytes as i64 {
                return Ok(Vec::new());
            }
            let mut stmt = conn.prepare(
                "SELECT cache_key, thumb_path, thumb_bytes
                 FROM thumbnail_cache
                 ORDER BY last_used_at ASC",
            )?;
            let candidates = stmt
                .query_map([], |r| {
                    let k: String = r.get(0)?;
                    let p: String = r.get(1)?;
                    let b: i64 = r.get(2)?;
                    Ok((k, p, b))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);

            let tx = conn.transaction()?;
            let mut evicted_paths = Vec::new();
            for (key, path_str, bytes) in candidates {
                if total <= max_bytes as i64 {
                    break;
                }
                tx.execute(
                    "DELETE FROM thumbnail_cache WHERE cache_key = ?1",
                    params![key],
                )?;
                total -= bytes.max(0);
                evicted_paths.push(PathBuf::from(path_str));
            }
            tx.commit()?;
            Ok(evicted_paths)
        })
    }

    pub fn clear_all_thumbnails(&self) -> FilesResult<Vec<PathBuf>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT thumb_path FROM thumbnail_cache")?;
            let paths = stmt
                .query_map([], |r| r.get::<_, String>(0).map(PathBuf::from))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            conn.execute("DELETE FROM thumbnail_cache", [])?;
            Ok(paths)
        })
    }

    // --- Item Annotations (Tags, Star Rating, Comment) ---
    pub fn get_item_annotation(&self, path: &Path) -> FilesResult<Option<ItemAnnotationRow>> {
        let p_str = path.to_string_lossy().into_owned();
        self.with_conn(|conn| {
            let row = conn
                .query_row(
                    "SELECT path, tags_csv, rating, comment, updated_at
                     FROM item_annotations
                     WHERE path = ?1",
                    params![p_str],
                    |r| {
                        let rating_i: i64 = r.get(2)?;
                        Ok(ItemAnnotationRow {
                            path: r.get(0)?,
                            tags_csv: r.get(1)?,
                            rating: rating_i.clamp(0, 5) as u8,
                            comment: r.get(3)?,
                            updated_at: r.get(4)?,
                        })
                    },
                )
                .optional()?;
            Ok(row)
        })
    }

    pub fn upsert_item_annotation(
        &self,
        path: &Path,
        tags_csv: &str,
        rating: u8,
        comment: &str,
    ) -> FilesResult<()> {
        let p_str = path.to_string_lossy().into_owned();
        let clean_rating = rating.min(5) as i64;
        let clean_tags = tags_csv.trim();
        let clean_comment = comment.trim();
        self.with_conn(|conn| {
            if clean_tags.is_empty() && clean_rating == 0 && clean_comment.is_empty() {
                conn.execute(
                    "DELETE FROM item_annotations WHERE path = ?1",
                    params![p_str],
                )?;
            } else {
                conn.execute(
                    "INSERT INTO item_annotations (path, tags_csv, rating, comment, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(path) DO UPDATE SET
                       tags_csv = excluded.tags_csv,
                       rating = excluded.rating,
                       comment = excluded.comment,
                       updated_at = excluded.updated_at",
                    params![
                        p_str,
                        clean_tags,
                        clean_rating,
                        clean_comment,
                        now_unix_secs()
                    ],
                )?;
            }
            Ok(())
        })
    }

    // --- On-Demand SQLite Fast Search Index Backend ---
    pub fn replace_search_index_for_root(
        &self,
        root_dir: &Path,
        entries: &[IndexedEntryRow],
    ) -> FilesResult<usize> {
        let root_str = root_dir.to_string_lossy().into_owned();
        let prefix_like = format!("{}/%", root_str.trim_end_matches('/'));
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM search_index WHERE root_dir = ?1 OR path LIKE ?2",
                params![root_str, prefix_like],
            )?;
            let now = now_unix_secs();
            {
                let mut stmt = tx.prepare(
                    "INSERT OR REPLACE INTO search_index
                     (path, root_dir, name_lower, ext_lower, is_dir, is_hidden, size_bytes, modified_epoch, indexed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )?;
                for row in entries {
                    stmt.execute(params![
                        row.path,
                        row.root_dir,
                        row.name_lower,
                        row.ext_lower,
                        i32::from(row.is_dir),
                        i32::from(row.is_hidden),
                        row.size_bytes as i64,
                        row.modified_epoch,
                        now,
                    ])?;
                }
            }
            tx.commit()?;
            Ok(entries.len())
        })
    }

    pub fn query_search_index(
        &self,
        root_dir: &Path,
        name_needle_lower: &str,
        ext_lower: Option<&str>,
        include_hidden: bool,
        limit: usize,
    ) -> FilesResult<Option<Vec<PathBuf>>> {
        let root_str = root_dir.to_string_lossy().into_owned();
        let prefix_like = if root_str == "/" {
            "/%".to_string()
        } else {
            format!("{}/%", root_str.trim_end_matches('/'))
        };
        self.with_conn(|conn| {
            let has_root: i64 = conn
                .query_row(
                    "SELECT COUNT(1) FROM search_index WHERE root_dir = ?1 OR path LIKE ?2 LIMIT 1",
                    params![root_str, prefix_like],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if has_root == 0 {
                return Ok(None);
            }
            let needle_pattern = format!("%{}%", name_needle_lower);
            let ext_want = ext_lower.unwrap_or("").trim().trim_start_matches('.');
            let mut stmt = conn.prepare(
                "SELECT path
                 FROM search_index
                 WHERE (root_dir = ?1 OR path LIKE ?2)
                   AND name_lower LIKE ?3
                   AND (?4 = '' OR ext_lower = ?4)
                   AND (?5 = 1 OR is_hidden = 0)
                 LIMIT ?6",
            )?;
            let rows = stmt
                .query_map(
                    params![
                        root_str,
                        prefix_like,
                        needle_pattern,
                        ext_want,
                        i32::from(include_hidden),
                        limit.clamp(1, 50_000) as i64
                    ],
                    |r| r.get::<_, String>(0).map(PathBuf::from),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(rows))
        })
    }

    pub fn clear_search_index(&self) -> FilesResult<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM search_index", [])?;
            Ok(())
        })
    }

    pub fn search_index_count(&self) -> FilesResult<usize> {
        self.with_conn(|conn| {
            let n: i64 = conn
                .query_row("SELECT COUNT(1) FROM search_index", [], |r| r.get(0))
                .unwrap_or(0);
            Ok(n.max(0) as usize)
        })
    }
}
