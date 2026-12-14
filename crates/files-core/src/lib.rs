// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

pub mod archive;
pub mod checksum;
pub mod config;
pub mod db;
pub mod desktop;
pub mod error;
pub mod fs_listing;
pub mod metadata;
pub mod navigation;
pub mod ops;
pub mod preview;
pub mod search;
pub mod thumbnails;
pub mod transfer;
pub mod trash;

use crate::config::{AppConfig, AppPaths, ConfigStore};
use crate::db::Database;
use crate::error::FilesResult;
use crate::thumbnails::ThumbnailCache;
use crate::transfer::TransferQueue;
use std::sync::{Arc, RwLock};

#[derive(Clone)]
pub struct FileManagerCore {
    pub paths: AppPaths,
    pub config_store: ConfigStore,
    config_cache: Arc<RwLock<AppConfig>>,
    pub db: Database,
    pub thumbnails: ThumbnailCache,
    pub transfers: TransferQueue,
}

impl FileManagerCore {
    pub fn initialize(paths: AppPaths) -> FilesResult<Self> {
        paths.ensure_directories()?;
        let config_store = ConfigStore::new(paths.config_file.clone());
        let cfg = config_store.load_or_init()?;
        let db = Database::open(&paths.database_file)?;
        let thumbnails = ThumbnailCache::new(db.clone(), paths.thumbnails_dir.clone())?;
        let transfers = TransferQueue::new(paths.trash_dir.clone(), Some(db.clone()));

        Ok(Self {
            paths,
            config_store,
            config_cache: Arc::new(RwLock::new(cfg)),
            db,
            thumbnails,
            transfers,
        })
    }

    pub fn config(&self) -> AppConfig {
        self.config_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn update_config(&self, next: AppConfig) -> FilesResult<AppConfig> {
        let clean = next.sanitized();
        self.config_store.save(&clean)?;
        let mut guard = self.config_cache.write().unwrap_or_else(|e| e.into_inner());
        *guard = clean.clone();
        Ok(clean)
    }
}
