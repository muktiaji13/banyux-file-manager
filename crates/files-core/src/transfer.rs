// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::archive::{create_archive, extract_archive, ArchiveFormat};
use crate::db::Database;
use crate::error::{FilesError, FilesResult};
use crate::ops::{
    copy_path_streaming, delete_permanent_no_follow_symlinks, estimate_tree_bytes_and_items,
    move_path_safe, CollisionPolicy,
};
use crate::trash::move_to_trash;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferOpKind {
    Copy,
    Move,
    Trash,
    PermanentDelete,
    CreateArchive(ArchiveFormat),
    ExtractArchive,
}

impl TransferOpKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Trash => "Move to Trash",
            Self::PermanentDelete => "Permanent Delete",
            Self::CreateArchive(_) => "Create Archive",
            Self::ExtractArchive => "Extract Archive",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone)]
pub struct TransferRequest {
    pub kind: TransferOpKind,
    pub sources: Vec<PathBuf>,
    pub destination_dir: Option<PathBuf>,
    pub collision: CollisionPolicy,
    pub confirmed_permanent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferJobSnapshot {
    pub id: u64,
    pub kind: TransferOpKind,
    pub status: TransferStatus,
    pub current_item: String,
    pub destination_label: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_done: usize,
    pub items_total: usize,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_seconds: Option<u64>,
    pub error_message: Option<String>,
}

struct LiveJobEntry {
    request: TransferRequest,
    cancel_flag: Arc<AtomicBool>,
    started_at: Option<Instant>,
    snapshot: TransferJobSnapshot,
}

#[derive(Clone)]
pub struct TransferQueue {
    next_id: Arc<AtomicU64>,
    jobs: Arc<Mutex<Vec<LiveJobEntry>>>,
    trash_root: PathBuf,
    db: Option<Database>,
}

impl TransferQueue {
    pub fn new(trash_root: PathBuf, db: Option<Database>) -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(1)),
            jobs: Arc::new(Mutex::new(Vec::new())),
            trash_root,
            db,
        }
    }

    pub fn enqueue(&self, req: TransferRequest) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut total_bytes = 0u64;
        let mut total_items = 0usize;
        for src in &req.sources {
            let (b, i) = estimate_tree_bytes_and_items(src);
            total_bytes = total_bytes.saturating_add(b);
            total_items = total_items.saturating_add(i.max(1));
        }
        let dest_label = req
            .destination_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| match req.kind {
                TransferOpKind::Trash => "Trash".to_string(),
                TransferOpKind::PermanentDelete => "Permanent Deletion".to_string(),
                _ => "-".to_string(),
            });

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let snap = TransferJobSnapshot {
            id,
            kind: req.kind.clone(),
            status: TransferStatus::Queued,
            current_item: "Waiting...".to_string(),
            destination_label: dest_label,
            bytes_done: 0,
            bytes_total: total_bytes,
            items_done: 0,
            items_total: total_items.max(req.sources.len()),
            speed_bytes_per_sec: None,
            eta_seconds: None,
            error_message: None,
        };

        {
            let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            guard.push(LiveJobEntry {
                request: req.clone(),
                cancel_flag: cancel_flag.clone(),
                started_at: None,
                snapshot: snap,
            });
        }

        let queue = self.clone();
        thread::spawn(move || {
            queue.execute_job(id, req, cancel_flag);
        });

        id
    }

    pub fn cancel(&self, job_id: u64) -> bool {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.iter().find(|j| j.snapshot.id == job_id) {
            job.cancel_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    pub fn retry(&self, job_id: u64) -> Option<u64> {
        let req_opt = {
            let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .find(|j| {
                    j.snapshot.id == job_id
                        && matches!(
                            j.snapshot.status,
                            TransferStatus::Failed | TransferStatus::Cancelled
                        )
                })
                .map(|j| j.request.clone())
        };
        req_opt.map(|req| self.enqueue(req))
    }

    pub fn snapshots(&self) -> Vec<TransferJobSnapshot> {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        guard.iter().map(|j| j.snapshot.clone()).collect()
    }

    pub fn snapshot_of(&self, job_id: u64) -> Option<TransferJobSnapshot> {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .find(|j| j.snapshot.id == job_id)
            .map(|j| j.snapshot.clone())
    }

    pub fn active_count(&self) -> usize {
        let guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .filter(|j| {
                matches!(
                    j.snapshot.status,
                    TransferStatus::Queued | TransferStatus::Running
                )
            })
            .count()
    }

    fn execute_job(&self, job_id: u64, req: TransferRequest, cancel: Arc<AtomicBool>) {
        let start = Instant::now();
        {
            let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = guard.iter_mut().find(|j| j.snapshot.id == job_id) {
                job.started_at = Some(start);
                job.snapshot.status = TransferStatus::Running;
            }
        }

        let outcome: FilesResult<()> = (|| {
            if let TransferOpKind::CreateArchive(fmt) = req.kind {
                if cancel.load(Ordering::Relaxed) {
                    return Err(FilesError::Cancelled);
                }
                let out_archive = req.destination_dir.as_ref().ok_or_else(|| {
                    FilesError::InvalidInput("Archive output path is required".into())
                })?;
                let ar_name = out_archive
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| out_archive.display().to_string());
                self.update_current_file(job_id, &ar_name);
                create_archive(&req.sources, out_archive, fmt)?;
                self.mark_item_completed(job_id, req.sources.len().max(1));
                return Ok(());
            }

            for (idx, src) in req.sources.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(FilesError::Cancelled);
                }
                let src_name = src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| src.display().to_string());
                self.update_current_file(job_id, &src_name);

                match req.kind {
                    TransferOpKind::Copy => {
                        let dst_dir = req.destination_dir.as_ref().ok_or_else(|| {
                            FilesError::InvalidInput("Copy requires a destination folder".into())
                        })?;
                        let target = dst_dir.join(&src_name);
                        let _ = copy_path_streaming(
                            src,
                            &target,
                            req.collision,
                            &cancel,
                            &mut |chunk, cur_path| {
                                let name = cur_path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                self.add_progress(job_id, chunk, &name, start);
                            },
                        )?;
                    }
                    TransferOpKind::Move => {
                        let dst_dir = req.destination_dir.as_ref().ok_or_else(|| {
                            FilesError::InvalidInput("Move requires a destination folder".into())
                        })?;
                        let target = dst_dir.join(&src_name);
                        let _ =
                            move_path_safe(src, &target, req.collision, &cancel, &mut |chunk| {
                                self.add_progress(job_id, chunk, &src_name, start);
                            })?;
                    }
                    TransferOpKind::Trash => {
                        let _ = move_to_trash(&self.trash_root, src)?;
                    }
                    TransferOpKind::PermanentDelete => {
                        delete_permanent_no_follow_symlinks(src, req.confirmed_permanent, &cancel)?;
                    }
                    TransferOpKind::ExtractArchive => {
                        let dst_dir = req.destination_dir.as_ref().ok_or_else(|| {
                            FilesError::InvalidInput(
                                "Archive extraction requires a destination folder".into(),
                            )
                        })?;
                        let _ = extract_archive(src, dst_dir)?;
                    }
                    TransferOpKind::CreateArchive(_) => {}
                }
                self.mark_item_completed(job_id, idx + 1);
            }
            Ok(())
        })();

        let mut history_row = None;
        {
            let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = guard.iter_mut().find(|j| j.snapshot.id == job_id) {
                match outcome {
                    Ok(()) => {
                        job.snapshot.status = TransferStatus::Completed;
                        job.snapshot.bytes_done = job.snapshot.bytes_total;
                        job.snapshot.items_done = job.snapshot.items_total;
                        job.snapshot.eta_seconds = Some(0);
                        job.snapshot.current_item = "Completed".to_string();
                    }
                    Err(FilesError::Cancelled) => {
                        job.snapshot.status = TransferStatus::Cancelled;
                        job.snapshot.eta_seconds = None;
                        job.snapshot.error_message = Some("Cancelled by user".to_string());
                    }
                    Err(err) => {
                        job.snapshot.status = TransferStatus::Failed;
                        job.snapshot.eta_seconds = None;
                        job.snapshot.error_message = Some(err.to_string());
                    }
                }
                history_row = Some((
                    job.snapshot.kind.label().to_string(),
                    format!("{} item(s)", req.sources.len()),
                    job.snapshot.destination_label.clone(),
                    job.snapshot.bytes_done,
                    format!("{:?}", job.snapshot.status),
                    job.snapshot.error_message.clone(),
                ));
            }
        }

        if let (Some(db), Some((kind, summary, dest, bytes, status, err_opt))) =
            (&self.db, history_row)
        {
            let _ = db.record_transfer_history(
                &kind,
                &summary,
                &dest,
                bytes,
                &status,
                err_opt.as_deref(),
            );
        }
    }

    fn update_current_file(&self, job_id: u64, name: &str) {
        let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.iter_mut().find(|j| j.snapshot.id == job_id) {
            job.snapshot.current_item = name.to_string();
        }
    }

    fn mark_item_completed(&self, job_id: u64, done: usize) {
        let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.iter_mut().find(|j| j.snapshot.id == job_id) {
            job.snapshot.items_done = done.max(job.snapshot.items_done);
        }
    }

    fn add_progress(&self, job_id: u64, chunk: u64, file_name: &str, started: Instant) {
        let elapsed = started.elapsed().as_secs_f64();
        let mut guard = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.iter_mut().find(|j| j.snapshot.id == job_id) {
            job.snapshot.bytes_done = job.snapshot.bytes_done.saturating_add(chunk);
            if !file_name.is_empty() {
                job.snapshot.current_item = file_name.to_string();
            }
            // Only report transfer speed & ETA once >= 500ms of real measurement exists
            if elapsed >= 0.5 && job.snapshot.bytes_done > 0 {
                let bps = (job.snapshot.bytes_done as f64 / elapsed) as u64;
                if bps > 0 {
                    job.snapshot.speed_bytes_per_sec = Some(bps);
                    let remaining = job
                        .snapshot
                        .bytes_total
                        .saturating_sub(job.snapshot.bytes_done);
                    job.snapshot.eta_seconds = Some(remaining / bps);
                }
            }
        }
    }
}
