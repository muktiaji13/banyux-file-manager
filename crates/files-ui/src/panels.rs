// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use files_core::fs_listing::{format_bytes, format_timestamp_local};
use files_core::preview::{build_selection_information, PreviewPayload};
use files_core::transfer::TransferStatus;
use files_core::FileManagerCore;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Grid, Image, Label, Orientation, Picture, Popover, ProgressBar,
    ScrolledWindow, Separator, TextView, WrapMode,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone)]
pub struct InfoPreviewPanel {
    pub root: GtkBox,
    preview_holder: GtkBox,
    title_lbl: Label,
    meta_grid: Grid,
    last_inspected: Rc<RefCell<Option<(PathBuf, bool)>>>,
}

impl InfoPreviewPanel {
    pub fn new() -> Self {
        let root = GtkBox::new(Orientation::Vertical, 10);
        root.add_css_class("bx-info-panel");
        root.set_width_request(270);

        let heading = Label::new(Some("INFORMATION & PREVIEW"));
        heading.add_css_class("bx-section-title");
        heading.set_xalign(0.0);
        root.append(&heading);

        let preview_holder = GtkBox::new(Orientation::Vertical, 6);
        preview_holder.add_css_class("bx-preview-box");
        root.append(&preview_holder);

        let title_lbl = Label::new(Some("No item selected"));
        title_lbl.set_xalign(0.0);
        title_lbl.set_wrap(true);
        title_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        title_lbl.add_css_class("title-4");
        root.append(&title_lbl);

        let sep = Separator::new(Orientation::Horizontal);
        root.append(&sep);

        let scroller = ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

        let meta_grid = Grid::new();
        meta_grid.set_column_spacing(10);
        meta_grid.set_row_spacing(6);
        scroller.set_child(Some(&meta_grid));
        root.append(&scroller);

        let panel = Self {
            root,
            preview_holder,
            title_lbl,
            meta_grid,
            last_inspected: Rc::new(RefCell::new(None)),
        };
        panel.show_empty_state(None);
        panel
    }

    pub fn invalidate_cache(&self) {
        *self.last_inspected.borrow_mut() = None;
    }

    pub fn show_empty_state(&self, current_folder: Option<&Path>) {
        *self.last_inspected.borrow_mut() = None;
        clear_box(&self.preview_holder);
        clear_grid(&self.meta_grid);

        let icon = Image::from_icon_name("folder-symbolic");
        icon.set_pixel_size(48);
        icon.set_margin_top(8);
        icon.set_margin_bottom(8);
        self.preview_holder.append(&icon);

        if let Some(dir) = current_folder {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dir.display().to_string());
            self.title_lbl.set_text(&name);
            add_meta_row(&self.meta_grid, 0, "Type", "Current Folder");
            add_meta_row(&self.meta_grid, 1, "Location", &dir.display().to_string());
        } else {
            self.title_lbl.set_text("No item selected");
        }
    }

    pub fn update_for_path(&self, core: &FileManagerCore, path: &Path) {
        let cfg = core.config();
        self.preview_holder.set_visible(cfg.show_preview_panel);

        let cache_key = (path.to_path_buf(), cfg.show_preview_panel);
        if self.last_inspected.borrow().as_ref() == Some(&cache_key) {
            return;
        }
        *self.last_inspected.borrow_mut() = Some(cache_key);

        clear_box(&self.preview_holder);
        clear_grid(&self.meta_grid);

        let Some(info) = build_selection_information(
            path,
            cfg.show_preview_panel,
            cfg.enable_thumbnails,
            cfg.max_preview_text_kib,
            cfg.max_thumbnail_source_mib,
            cfg.thumbnail_cache_limit_mib,
            Some(&core.thumbnails),
        ) else {
            self.title_lbl.set_text("Item no longer available");
            return;
        };

        let entry = &info.entry;
        self.title_lbl.set_text(&entry.name);

        let mut row = 0;
        add_meta_row(&self.meta_grid, row, "Type", entry.category.type_label());
        row += 1;
        add_meta_row(&self.meta_grid, row, "MIME", &entry.mime_type);
        row += 1;
        if !entry.is_dir {
            add_meta_row(
                &self.meta_grid,
                row,
                "Size",
                &format!(
                    "{} ({} B)",
                    format_bytes(entry.size_bytes),
                    entry.size_bytes
                ),
            );
            row += 1;
        }
        add_meta_row(
            &self.meta_grid,
            row,
            "Modified",
            &format_timestamp_local(entry.modified_epoch),
        );
        row += 1;
        if let Some(created) = entry.created_epoch {
            add_meta_row(
                &self.meta_grid,
                row,
                "Created",
                &format_timestamp_local(created),
            );
            row += 1;
        }
        if let Some(parent) = entry.path.parent() {
            add_meta_row(
                &self.meta_grid,
                row,
                "Location",
                &parent.display().to_string(),
            );
            row += 1;
        }
        add_meta_row(
            &self.meta_grid,
            row,
            "Permissions",
            &format!(
                "{} ({:04o})",
                entry.permissions_rwx,
                entry.mode_raw & 0o7777
            ),
        );
        row += 1;
        add_meta_row(
            &self.meta_grid,
            row,
            "Owner",
            &format!("{}:{}", entry.owner_name, entry.group_name),
        );
        row += 1;

        if let Some(target) = &entry.symlink_target {
            add_meta_row(
                &self.meta_grid,
                row,
                "Link Target",
                &target.display().to_string(),
            );
            row += 1;
        }
        if let Some(orig) = &entry.trash_original_path {
            add_meta_row(
                &self.meta_grid,
                row,
                "Original Path",
                &orig.display().to_string(),
            );
            row += 1;
        }

        if let Some(preview) = &info.preview {
            match preview {
                PreviewPayload::Image {
                    width,
                    height,
                    thumbnail_path,
                } => {
                    add_meta_row(
                        &self.meta_grid,
                        row,
                        "Dimensions",
                        &format!("{width} x {height} px"),
                    );
                    if let Some(tp) = thumbnail_path {
                        let pic = Picture::for_filename(tp);
                        pic.set_can_shrink(true);
                        pic.set_height_request(150);
                        self.preview_holder.append(&pic);
                    } else {
                        append_preview_icon(
                            &self.preview_holder,
                            "image-x-generic-symbolic",
                            "Image preview",
                        );
                    }
                }
                PreviewPayload::Text {
                    snippet,
                    line_count,
                    truncated,
                } => {
                    add_meta_row(
                        &self.meta_grid,
                        row,
                        "Lines",
                        &format!("{line_count}{}", if *truncated { "+" } else { "" }),
                    );
                    let tv = TextView::new();
                    tv.set_editable(false);
                    tv.set_cursor_visible(false);
                    tv.set_monospace(true);
                    tv.set_wrap_mode(WrapMode::WordChar);
                    tv.buffer().set_text(snippet);
                    let sw = ScrolledWindow::new();
                    sw.set_height_request(155);
                    sw.set_child(Some(&tv));
                    self.preview_holder.append(&sw);
                }
                PreviewPayload::Archive(manifest) => {
                    add_meta_row(
                        &self.meta_grid,
                        row,
                        "Archive",
                        &format!(
                            "{} ({} items)",
                            manifest.format.label(),
                            manifest.total_entries
                        ),
                    );
                    let mut sample_txt = String::new();
                    for item in manifest.entries.iter().take(25) {
                        sample_txt.push_str(&item.path);
                        sample_txt.push('\n');
                    }
                    if manifest.total_entries > 25 {
                        sample_txt.push_str(&format!(
                            "... and {} more entries",
                            manifest.total_entries - 25
                        ));
                    }
                    let tv = TextView::new();
                    tv.set_editable(false);
                    tv.set_cursor_visible(false);
                    tv.set_monospace(true);
                    tv.buffer().set_text(sample_txt.trim());
                    let sw = ScrolledWindow::new();
                    sw.set_height_request(145);
                    sw.set_child(Some(&tv));
                    self.preview_holder.append(&sw);
                }
                PreviewPayload::Pdf {
                    version,
                    estimated_pages,
                } => {
                    add_meta_row(
                        &self.meta_grid,
                        row,
                        "PDF Info",
                        &format!("PDF {version} (~{estimated_pages} page(s))"),
                    );
                    append_preview_icon(
                        &self.preview_holder,
                        "x-office-document-symbolic",
                        &format!("PDF {version} Document"),
                    );
                }
                PreviewPayload::Media {
                    format_summary,
                    duration_seconds,
                } => {
                    add_meta_row(&self.meta_grid, row, "Media", format_summary);
                    if let Some(secs) = duration_seconds {
                        add_meta_row(
                            &self.meta_grid,
                            row + 1,
                            "Duration",
                            &format!("{}:{:02}", secs / 60, secs % 60),
                        );
                    }
                    append_preview_icon(
                        &self.preview_holder,
                        entry.category.symbolic_icon_name(),
                        format_summary,
                    );
                }
                PreviewPayload::Directory {
                    total_items,
                    folders,
                    files,
                } => {
                    add_meta_row(
                        &self.meta_grid,
                        row,
                        "Contents",
                        &format!("{total_items} items ({folders} folders, {files} files)"),
                    );
                    append_preview_icon(
                        &self.preview_holder,
                        "folder-symbolic",
                        &format!("{total_items} item(s)"),
                    );
                }
                PreviewPayload::SpecialFileBlocked { description } => {
                    append_preview_icon(
                        &self.preview_holder,
                        "drive-harddisk-symbolic",
                        description,
                    );
                }
                PreviewPayload::Unsupported { reason } => {
                    append_preview_icon(
                        &self.preview_holder,
                        entry.category.symbolic_icon_name(),
                        reason,
                    );
                }
            }
        }
    }
}

impl Default for InfoPreviewPanel {
    fn default() -> Self {
        Self::new()
    }
}

fn append_preview_icon(holder: &GtkBox, icon_name: &str, caption: &str) {
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(44);
    icon.set_margin_top(6);
    holder.append(&icon);
    let lbl = Label::new(Some(caption));
    lbl.add_css_class("bx-muted");
    lbl.set_wrap(true);
    lbl.set_justify(gtk4::Justification::Center);
    holder.append(&lbl);
}

fn add_meta_row(grid: &Grid, row: i32, key: &str, val: &str) {
    let k = Label::new(Some(key));
    k.add_css_class("bx-muted");
    k.set_xalign(0.0);
    k.set_valign(Align::Start);

    let v = Label::new(Some(val));
    v.set_xalign(0.0);
    v.set_hexpand(true);
    v.set_wrap(true);
    v.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    v.set_selectable(true);

    grid.attach(&k, 0, row, 1, 1);
    grid.attach(&v, 1, row, 1, 1);
}

pub fn build_transfer_queue_popover(
    anchor_btn: &Button,
    core: &FileManagerCore,
    on_changed: Rc<dyn Fn()>,
) -> Popover {
    let pop = Popover::new();
    pop.set_parent(anchor_btn);
    pop.set_autohide(true);

    let outer = GtkBox::new(Orientation::Vertical, 8);
    outer.set_margin_top(10);
    outer.set_margin_bottom(10);
    outer.set_margin_start(10);
    outer.set_margin_end(10);
    outer.set_width_request(360);

    let title = Label::new(Some("TRANSFER QUEUE & OPERATIONS"));
    title.add_css_class("bx-section-title");
    title.set_xalign(0.0);
    outer.append(&title);

    let scroller = ScrolledWindow::new();
    scroller.set_height_request(260);
    scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

    let list_box = GtkBox::new(Orientation::Vertical, 6);
    scroller.set_child(Some(&list_box));
    outer.append(&scroller);
    pop.set_child(Some(&outer));

    populate_transfer_rows(&list_box, core, on_changed);
    pop
}

pub fn populate_transfer_rows(list_box: &GtkBox, core: &FileManagerCore, on_changed: Rc<dyn Fn()>) {
    clear_box(list_box);
    let snaps = core.transfers.snapshots();
    if snaps.is_empty() {
        let hist = core.db.list_transfer_history(8).unwrap_or_default();
        if hist.is_empty() {
            let empty = Label::new(Some("No active or recent file transfers."));
            empty.add_css_class("bx-muted");
            empty.set_margin_top(16);
            list_box.append(&empty);
            return;
        }
        for rec in hist {
            let card = GtkBox::new(Orientation::Vertical, 3);
            card.add_css_class("bx-transfer-card");
            let line1 = Label::new(Some(&format!(
                "{} - {} ({})",
                rec.kind, rec.summary, rec.status
            )));
            line1.set_xalign(0.0);
            card.append(&line1);
            let line2 = Label::new(Some(&format!(
                "To: {} ({})",
                rec.destination,
                format_bytes(rec.total_bytes)
            )));
            line2.add_css_class("bx-muted");
            line2.set_xalign(0.0);
            line2.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            card.append(&line2);
            if let Some(err) = rec.error_message {
                let err_l = Label::new(Some(&err));
                err_l.set_xalign(0.0);
                err_l.set_wrap(true);
                card.append(&err_l);
            }
            list_box.append(&card);
        }
        return;
    }

    for snap in snaps.into_iter().rev() {
        let card = GtkBox::new(Orientation::Vertical, 5);
        card.add_css_class("bx-transfer-card");

        let top_row = GtkBox::new(Orientation::Horizontal, 6);
        let title = Label::new(Some(&format!(
            "#{} {} ({:?})",
            snap.id,
            snap.kind.label(),
            snap.status
        )));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        top_row.append(&title);

        if matches!(
            snap.status,
            TransferStatus::Queued | TransferStatus::Running
        ) {
            let cancel_btn = Button::with_label("Cancel");
            cancel_btn.add_css_class("bx-danger-btn");
            let c_core = core.clone();
            let c_cb = on_changed.clone();
            let jid = snap.id;
            cancel_btn.connect_clicked(move |_| {
                let _ = c_core.transfers.cancel(jid);
                c_cb();
            });
            top_row.append(&cancel_btn);
        } else if matches!(
            snap.status,
            TransferStatus::Failed | TransferStatus::Cancelled
        ) {
            let retry_btn = Button::with_label("Retry");
            let r_core = core.clone();
            let r_cb = on_changed.clone();
            let jid = snap.id;
            retry_btn.connect_clicked(move |_| {
                let _ = r_core.transfers.retry(jid);
                r_cb();
            });
            top_row.append(&retry_btn);
        }
        card.append(&top_row);

        let cur = Label::new(Some(&format!(
            "{} -> {}",
            snap.current_item, snap.destination_label
        )));
        cur.add_css_class("bx-muted");
        cur.set_xalign(0.0);
        cur.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        card.append(&cur);

        let pb = ProgressBar::new();
        let frac = if snap.bytes_total > 0 {
            (snap.bytes_done as f64 / snap.bytes_total as f64).clamp(0.0, 1.0)
        } else if snap.items_total > 0 {
            (snap.items_done as f64 / snap.items_total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        pb.set_fraction(frac);
        card.append(&pb);

        let mut stats = format!(
            "{} / {} ({}/{} items)",
            format_bytes(snap.bytes_done),
            format_bytes(snap.bytes_total),
            snap.items_done,
            snap.items_total
        );
        if let Some(bps) = snap.speed_bytes_per_sec {
            stats.push_str(&format!(" | {}/s", format_bytes(bps)));
        }
        if let Some(eta) = snap.eta_seconds {
            if matches!(snap.status, TransferStatus::Running) {
                stats.push_str(&format!(" | ETA {eta}s"));
            }
        }
        let stats_lbl = Label::new(Some(&stats));
        stats_lbl.add_css_class("bx-muted");
        stats_lbl.set_xalign(0.0);
        card.append(&stats_lbl);

        if let Some(err) = &snap.error_message {
            let err_lbl = Label::new(Some(err));
            err_lbl.set_xalign(0.0);
            err_lbl.set_wrap(true);
            card.append(&err_lbl);
        }

        list_box.append(&card);
    }
}

pub fn clear_box(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn clear_grid(grid: &Grid) {
    while let Some(child) = grid.first_child() {
        grid.remove(&child);
    }
}
