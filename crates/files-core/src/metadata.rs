// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Freedesktop & KDE Dolphin-compatible file annotation backend (`user.xdg.tags`,
// `user.baloo.rating`, `user.xdg.comment`) via Linux extended attributes (`xattr`),
// mirrored to WAL SQLite so annotations also work on FAT/tmpfs/network mounts
// and support fast indexed metadata search.

use crate::db::Database;
use crate::error::FilesResult;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const XATTR_TAGS: &str = "user.xdg.tags";
const XATTR_RATING: &str = "user.baloo.rating";
const XATTR_COMMENT: &str = "user.xdg.comment";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ItemAnnotation {
    pub tags: Vec<String>,
    /// Star rating in `0..=5` (0 = unrated; mapped to `2, 4, 6, 8, 10` in `user.baloo.rating`).
    pub rating: u8,
    pub comment: String,
}

impl ItemAnnotation {
    pub fn tags_csv(&self) -> String {
        self.tags.join(", ")
    }

    pub fn parse_tags_csv(raw: &str) -> Vec<String> {
        let mut out = Vec::new();
        for part in raw.split(',') {
            let clean = part.trim();
            if !clean.is_empty() && !out.iter().any(|t: &String| t.eq_ignore_ascii_case(clean)) {
                out.push(clean.to_string());
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.rating == 0 && self.comment.trim().is_empty()
    }
}

fn read_xattr_utf8(path: &Path, key: &str) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    let bytes = xattr::get(path, key).ok()??;
    let s = String::from_utf8_lossy(&bytes).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn parse_baloo_or_star_rating(raw: &str) -> u8 {
    let Ok(val) = raw.trim().parse::<u8>() else {
        return 0;
    };
    if val == 0 {
        0
    } else if val <= 5 {
        val
    } else {
        val.div_ceil(2).clamp(1, 5)
    }
}

pub fn read_item_annotation(db: Option<&Database>, path: &Path) -> ItemAnnotation {
    let x_tags = read_xattr_utf8(path, XATTR_TAGS);
    let x_rating = read_xattr_utf8(path, XATTR_RATING).map(|s| parse_baloo_or_star_rating(&s));
    let x_comment = read_xattr_utf8(path, XATTR_COMMENT);

    let db_row = db.and_then(|d| d.get_item_annotation(path).ok().flatten());

    let tags = if let Some(xt) = x_tags {
        ItemAnnotation::parse_tags_csv(&xt)
    } else if let Some(ref row) = db_row {
        ItemAnnotation::parse_tags_csv(&row.tags_csv)
    } else {
        Vec::new()
    };

    let rating = x_rating
        .filter(|r| *r > 0)
        .or_else(|| db_row.as_ref().map(|r| r.rating.min(5)))
        .unwrap_or(0);

    let comment = x_comment
        .or_else(|| db_row.map(|r| r.comment))
        .unwrap_or_default();

    ItemAnnotation {
        tags,
        rating,
        comment,
    }
}

pub fn write_item_annotation(
    db: &Database,
    path: &Path,
    annotation: &ItemAnnotation,
) -> FilesResult<()> {
    let clean_tags = ItemAnnotation::parse_tags_csv(&annotation.tags_csv());
    let tags_storage = clean_tags.join(",");
    let clean_rating = annotation.rating.min(5);
    let clean_comment = annotation.comment.trim();

    // Best-effort sync to Linux extended attributes (Dolphin / Freedesktop compatible)
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_symlink() {
            if tags_storage.is_empty() {
                let _ = xattr::remove(path, XATTR_TAGS);
            } else {
                let _ = xattr::set(path, XATTR_TAGS, tags_storage.as_bytes());
            }

            if clean_rating == 0 {
                let _ = xattr::remove(path, XATTR_RATING);
            } else {
                let baloo_val = (clean_rating * 2).to_string();
                let _ = xattr::set(path, XATTR_RATING, baloo_val.as_bytes());
            }

            if clean_comment.is_empty() {
                let _ = xattr::remove(path, XATTR_COMMENT);
            } else {
                let _ = xattr::set(path, XATTR_COMMENT, clean_comment.as_bytes());
            }
        }
    }

    // Authoritative persistence in WAL SQLite (works even on FAT32/tmpfs/GVFS)
    db.upsert_item_annotation(path, &tags_storage, clean_rating, clean_comment)
}
