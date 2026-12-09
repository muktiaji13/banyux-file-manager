// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Right-hand Information & Preview Panel (with full-color hero icons, live Image/PDF/Video/Code
// previews, and Dolphin-compatible `xattr` + SQLite Tags, 5-Star Rating, and Comment editor)
// plus the asynchronous Transfer Queue popover.

use files_core::fs_listing::{
    count_dir_items_fast, format_bytes, format_timestamp_local, EntryCategory, FileEntry,
};
use files_core::metadata::{read_item_annotation, write_item_annotation, ItemAnnotation};
use files_core::preview::{build_selection_information, PreviewPayload};
use files_core::transfer::TransferStatus;
use files_core::FileManagerCore;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, Grid, Image, Label, Orientation, Picture, Popover,
    ProgressBar, ScrolledWindow, Separator, TextView, WrapMode,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub fn make_rich_icon_image(entry: &FileEntry, pixel_size: i32) -> Image {
    let img = Image::new();
    apply_rich_icon_to_image(&img, entry, pixel_size);
    img
}

pub fn apply_rich_icon_to_image(img: &Image, entry: &FileEntry, pixel_size: i32) {
    img.set_pixel_size(pixel_size);
    if entry.is_broken_symlink {
        img.set_icon_name(Some("dialog-warning"));
        return;
    }
    if entry.is_dir {
        let folder_icon = match entry.name.as_str() {
            "Desktop" => "user-desktop",
            "Documents" => "folder-documents",
            "Downloads" => "folder-download",
            "Music" => "folder-music",
            "Pictures" => "folder-pictures",
            "Videos" => "folder-videos",
            "Public" => "folder-publicshare",
            "Templates" => "folder-templates",
            _ => "folder",
        };
        img.set_icon_name(Some(folder_icon));
        return;
    }
    let gicon = gio::content_type_get_icon(&entry.mime_type);
    img.set_from_gicon(&gicon);
}

#[derive(Clone)]
pub struct InfoPreviewPanel {
    pub root: GtkBox,
    preview_holder: GtkBox,
    title_lbl: Label,
    meta_grid: Grid,
    annotations_box: GtkBox,
    last_inspected: Rc<RefCell<Option<(PathBuf, bool)>>>,
}

impl InfoPreviewPanel {
    pub fn new() -> Self {
        let root = GtkBox::new(Orientation::Vertical, 6);
        root.add_css_class("bx-info-panel");
        root.set_width_request(212);
        root.set_hexpand(false);
        root.set_hexpand_set(true);

        let scroller = ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_hexpand(false);
        scroller.set_hexpand_set(true);
        scroller.set_min_content_width(192);
        scroller.set_max_content_width(192);
        scroller.set_propagate_natural_width(false);
        scroller.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);

        let inner = GtkBox::new(Orientation::Vertical, 8);
        inner.set_hexpand(false);
        inner.set_hexpand_set(true);

        let preview_holder = GtkBox::new(Orientation::Vertical, 4);
        preview_holder.add_css_class("bx-preview-box");
        inner.append(&preview_holder);

        let title_lbl = Label::new(Some("No item selected"));
        title_lbl.set_xalign(0.5);
        title_lbl.set_justify(gtk4::Justification::Center);
        title_lbl.set_wrap(true);
        title_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        title_lbl.set_width_chars(1);
        title_lbl.set_max_width_chars(18);
        title_lbl.add_css_class("title-4");
        inner.append(&title_lbl);

        inner.append(&Separator::new(Orientation::Horizontal));

        let meta_grid = Grid::new();
        meta_grid.set_column_spacing(8);
        meta_grid.set_row_spacing(4);
        meta_grid.set_hexpand(false);
        meta_grid.set_hexpand_set(true);
        inner.append(&meta_grid);

        let annotations_box = GtkBox::new(Orientation::Vertical, 5);
        annotations_box.set_hexpand(false);
        annotations_box.set_hexpand_set(true);
        inner.append(&annotations_box);

        scroller.set_child(Some(&inner));
        root.append(&scroller);

        let panel = Self {
            root,
            preview_holder,
            title_lbl,
            meta_grid,
            annotations_box,
            last_inspected: Rc::new(RefCell::new(None)),
        };
        panel.show_empty_state(None, None);
        panel
    }

    pub fn invalidate_cache(&self) {
        *self.last_inspected.borrow_mut() = None;
    }

    pub fn show_empty_state(&self, core: Option<&FileManagerCore>, current_folder: Option<&Path>) {
        *self.last_inspected.borrow_mut() = None;
        clear_box(&self.preview_holder);
        clear_grid(&self.meta_grid);
        clear_box(&self.annotations_box);

        let icon = Image::from_icon_name("folder");
        icon.set_pixel_size(60);
        icon.set_margin_top(4);
        icon.set_margin_bottom(2);
        self.preview_holder.append(&icon);

        if let Some(dir) = current_folder {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| dir.display().to_string());
            self.title_lbl.set_text(&name);

            let mut row = 0;
            add_meta_row(&self.meta_grid, row, "Type", "Folder");
            row += 1;
            let show_hidden = core.map(|c| c.config().show_hidden_files).unwrap_or(false);
            if let Some(cnt) = count_dir_items_fast(dir, show_hidden) {
                add_meta_row(&self.meta_grid, row, "Size", &format!("{cnt} items"));
                row += 1;
            }
            add_meta_row(&self.meta_grid, row, "Location", &dir.display().to_string());

            if let Some(c) = core {
                self.rebuild_annotations_editor(c, dir);
            }
        } else {
            self.title_lbl.set_text("Workspace");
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
        clear_box(&self.annotations_box);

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
        if !entry.is_dir {
            add_meta_row(&self.meta_grid, row, "MIME", &entry.mime_type);
            row += 1;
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
        } else if let Some(PreviewPayload::Directory {
            total_items,
            folders,
            files,
        }) = &info.preview
        {
            add_meta_row(
                &self.meta_grid,
                row,
                "Size",
                &format!("{total_items} items ({folders} folders, {files} files)"),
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
        if entry.accessed_epoch > 0 {
            add_meta_row(
                &self.meta_grid,
                row,
                "Accessed",
                &format_timestamp_local(entry.accessed_epoch),
            );
            row += 1;
        }
        if let Some(created) = entry.created_epoch {
            add_meta_row(
                &self.meta_grid,
                row,
                "Created",
                &format_timestamp_local(created),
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
                        pic.set_height_request(165);
                        self.preview_holder.append(&pic);
                    } else {
                        append_rich_hero_icon(&self.preview_holder, entry, None);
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
                    thumbnail_path,
                } => {
                    add_meta_row(
                        &self.meta_grid,
                        row,
                        "PDF Info",
                        &format!("PDF {version} (~{estimated_pages} page(s))"),
                    );
                    if let Some(tp) = thumbnail_path
                        .as_ref()
                        .filter(|_| cfg.enable_media_pdf_thumbnails)
                    {
                        let pic = Picture::for_filename(tp);
                        pic.set_can_shrink(true);
                        pic.set_height_request(175);
                        self.preview_holder.append(&pic);
                    } else {
                        append_rich_hero_icon(
                            &self.preview_holder,
                            entry,
                            Some(&format!("PDF {version} Document")),
                        );
                    }
                }
                PreviewPayload::Media {
                    format_summary,
                    duration_seconds,
                    resolution,
                    thumbnail_path,
                } => {
                    add_meta_row(&self.meta_grid, row, "Codec", format_summary);
                    let mut next_r = row + 1;
                    if let Some((w, h)) = resolution {
                        add_meta_row(
                            &self.meta_grid,
                            next_r,
                            "Video Size",
                            &format!("{w} x {h} px"),
                        );
                        next_r += 1;
                    }
                    if let Some(secs) = duration_seconds {
                        add_meta_row(
                            &self.meta_grid,
                            next_r,
                            "Duration",
                            &format!("{}:{:02}", secs / 60, secs % 60),
                        );
                    }
                    if let Some(tp) = thumbnail_path
                        .as_ref()
                        .filter(|_| cfg.enable_media_pdf_thumbnails)
                    {
                        let pic = Picture::for_filename(tp);
                        pic.set_can_shrink(true);
                        pic.set_height_request(155);
                        self.preview_holder.append(&pic);
                    } else {
                        append_rich_hero_icon(&self.preview_holder, entry, Some(format_summary));
                    }
                }
                PreviewPayload::Directory { total_items, .. } => {
                    append_rich_hero_icon(
                        &self.preview_holder,
                        entry,
                        Some(&format!("{total_items} items")),
                    );
                }
                PreviewPayload::SpecialFileBlocked { description } => {
                    append_rich_hero_icon(&self.preview_holder, entry, Some(description));
                }
                PreviewPayload::Unsupported { reason } => {
                    append_rich_hero_icon(&self.preview_holder, entry, Some(reason));
                }
            }
        } else {
            append_rich_hero_icon(&self.preview_holder, entry, None);
        }

        if !entry.is_special_file && !entry.is_broken_symlink && entry.trash_id.is_none() {
            self.rebuild_annotations_editor(core, &entry.path);
        }
    }

    fn rebuild_annotations_editor(&self, core: &FileManagerCore, target_path: &Path) {
        clear_box(&self.annotations_box);
        self.annotations_box
            .append(&Separator::new(Orientation::Horizontal));

        let head = Label::new(Some("TAGS, RATING & NOTES"));
        head.add_css_class("bx-section-title");
        head.set_xalign(0.0);
        self.annotations_box.append(&head);

        let initial = read_item_annotation(Some(&core.db), target_path);
        let current_rating = Rc::new(Cell::new(initial.rating));

        // 5-Star Rating Row (Dolphin-compatible `user.baloo.rating` + SQLite)
        let star_row = GtkBox::new(Orientation::Horizontal, 2);
        let star_lbl = Label::new(Some("Rating:"));
        star_lbl.add_css_class("bx-muted");
        star_lbl.set_margin_end(6);
        star_row.append(&star_lbl);

        let mut star_btns: Vec<Button> = Vec::with_capacity(5);
        for s in 1..=5u8 {
            let b = Button::with_label(if s <= initial.rating { "★" } else { "☆" });
            b.add_css_class("bx-star-btn");
            if s <= initial.rating {
                b.add_css_class("star-on");
            }
            star_row.append(&b);
            star_btns.push(b);
        }

        let tags_entry = Entry::new();
        tags_entry.set_width_chars(8);
        tags_entry.set_max_width_chars(16);
        tags_entry.set_placeholder_text(Some("Tags (work, urgent)"));
        tags_entry.set_text(&initial.tags_csv());

        let comment_entry = Entry::new();
        comment_entry.set_width_chars(8);
        comment_entry.set_max_width_chars(16);
        comment_entry.set_placeholder_text(Some("Add note..."));
        comment_entry.set_text(&initial.comment);

        let save_annotation: Rc<dyn Fn()> = {
            let db = core.db.clone();
            let p = target_path.to_path_buf();
            let rating_cell = current_rating.clone();
            let t_ent = tags_entry.clone();
            let c_ent = comment_entry.clone();
            Rc::new(move || {
                let ann = ItemAnnotation {
                    tags: ItemAnnotation::parse_tags_csv(&t_ent.text()),
                    rating: rating_cell.get(),
                    comment: c_ent.text().to_string(),
                };
                let _ = write_item_annotation(&db, &p, &ann);
            })
        };

        let btns_rc = Rc::new(star_btns);
        for idx in 0..5usize {
            let star_val = (idx + 1) as u8;
            let rating_cell = current_rating.clone();
            let all_btns = btns_rc.clone();
            let save_cb = save_annotation.clone();
            btns_rc[idx].connect_clicked(move |_| {
                // Clicking the same star level toggles back to 0 (unrated)
                let next = if rating_cell.get() == star_val {
                    0
                } else {
                    star_val
                };
                rating_cell.set(next);
                for (i, btn) in all_btns.iter().enumerate() {
                    if (i as u8) < next {
                        btn.set_label("★");
                        btn.add_css_class("star-on");
                    } else {
                        btn.set_label("☆");
                        btn.remove_css_class("star-on");
                    }
                }
                save_cb();
            });
        }

        {
            let save_cb = save_annotation.clone();
            tags_entry.connect_activate(move |_| save_cb());
        }
        {
            let save_cb = save_annotation.clone();
            comment_entry.connect_activate(move |_| save_cb());
        }

        let save_btn = Button::with_label("Save Metadata");
        save_btn.set_halign(Align::End);
        {
            let save_cb = save_annotation;
            save_btn.connect_clicked(move |_| save_cb());
        }

        self.annotations_box.append(&star_row);
        self.annotations_box.append(&tags_entry);
        self.annotations_box.append(&comment_entry);
        self.annotations_box.append(&save_btn);
    }
}

impl Default for InfoPreviewPanel {
    fn default() -> Self {
        Self::new()
    }
}

fn append_rich_hero_icon(holder: &GtkBox, entry: &FileEntry, caption: Option<&str>) {
    let icon = make_rich_icon_image(entry, 60);
    icon.set_margin_top(4);
    icon.set_margin_bottom(2);
    holder.append(&icon);
    if let Some(cap) = caption {
        let lbl = Label::new(Some(cap));
        lbl.add_css_class("bx-muted");
        lbl.set_wrap(true);
        lbl.set_width_chars(1);
        lbl.set_max_width_chars(18);
        lbl.set_justify(gtk4::Justification::Center);
        holder.append(&lbl);
    }
}

fn add_meta_row(grid: &Grid, row: i32, key: &str, val: &str) {
    let k = Label::new(Some(key));
    k.add_css_class("bx-muted");
    k.set_xalign(1.0);
    k.set_valign(Align::Start);

    let v = Label::new(Some(val));
    v.set_xalign(0.0);
    v.set_wrap(true);
    v.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    v.set_width_chars(1);
    v.set_max_width_chars(17);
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

#[allow(dead_code)]
fn _cat_ref(c: EntryCategory) -> &'static str {
    c.themed_icon_name()
}
