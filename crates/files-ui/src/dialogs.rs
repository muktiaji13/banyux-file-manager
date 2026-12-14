// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::panels::clear_box;
use crate::theme::apply_theme;
use files_core::archive::ArchiveFormat;
use files_core::checksum::{compute_file_digests, detect_expected_checksum_from_sidecar};
use files_core::config::{
    ArchiveBackendPreference, ClickActivation, CustomActionSpec, FolderOpenBehavior, SortKey,
    SortOrder, ThemePreference, ViewMode,
};
use files_core::desktop::{
    list_applications_for_mime, open_path_with_app_id, set_default_application_for_mime,
};
use files_core::fs_listing::{format_bytes, format_timestamp_local, inspect_path};
use files_core::ops::{
    bulk_rename_items, preview_bulk_rename, set_unix_permissions, BulkRenameMode, CollisionPolicy,
};
use files_core::search::rebuild_search_index_for_directory;
use files_core::transfer::{TransferOpKind, TransferRequest};
use files_core::FileManagerCore;
use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, CheckButton, DropDown, Entry, Grid, Label, Notebook, Orientation,
    ProgressBar, ScrolledWindow, SpinButton, StringList, Window,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub fn show_message_dialog(parent: &impl IsA<Window>, title: &str, message: &str) {
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(title)
        .default_width(420)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 14);
    vbox.set_margin_top(18);
    vbox.set_margin_bottom(18);
    vbox.set_margin_start(18);
    vbox.set_margin_end(18);

    let lbl = Label::new(Some(message));
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_selectable(true);
    vbox.append(&lbl);

    let btn_row = GtkBox::new(Orientation::Horizontal, 8);
    btn_row.set_halign(gtk4::Align::End);
    let ok_btn = Button::with_label("OK");
    ok_btn.add_css_class("bx-primary-btn");
    let w_close = win.clone();
    ok_btn.connect_clicked(move |_| w_close.close());
    btn_row.append(&ok_btn);
    vbox.append(&btn_row);

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_text_prompt_dialog<F>(
    parent: &impl IsA<Window>,
    title: &str,
    prompt_label: &str,
    initial_value: &str,
    confirm_label: &str,
    on_submit: F,
) where
    F: Fn(String) -> Result<(), String> + 'static,
{
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(title)
        .default_width(420)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 10);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    let lbl = Label::new(Some(prompt_label));
    lbl.set_xalign(0.0);
    vbox.append(&lbl);

    let entry = Entry::new();
    entry.set_text(initial_value);
    entry.set_activates_default(true);
    vbox.append(&entry);

    let err_lbl = Label::new(None);
    err_lbl.set_xalign(0.0);
    err_lbl.set_wrap(true);
    vbox.append(&err_lbl);

    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(gtk4::Align::End);
    let cancel_btn = Button::with_label("Cancel");
    let w_cancel = win.clone();
    cancel_btn.connect_clicked(move |_| w_cancel.close());

    let ok_btn = Button::with_label(confirm_label);
    ok_btn.add_css_class("bx-primary-btn");
    win.set_default_widget(Some(&ok_btn));

    let submit_fn = Rc::new(on_submit);
    let w_ok = win.clone();
    let e_ok = entry.clone();
    let err_ok = err_lbl.clone();
    ok_btn.connect_clicked(move |_| {
        let text = e_ok.text().to_string();
        match submit_fn(text) {
            Ok(()) => w_ok.close(),
            Err(msg) => err_ok.set_text(&msg),
        }
    });

    row.append(&cancel_btn);
    row.append(&ok_btn);
    vbox.append(&row);

    win.set_child(Some(&vbox));
    win.present();
    entry.grab_focus();
}

pub fn show_confirm_permanent_delete_dialog<F>(
    parent: &impl IsA<Window>,
    summary: &str,
    on_confirmed: F,
) where
    F: Fn() + 'static,
{
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Confirm Permanent Deletion")
        .default_width(440)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 12);
    vbox.set_margin_top(18);
    vbox.set_margin_bottom(18);
    vbox.set_margin_start(18);
    vbox.set_margin_end(18);

    let msg = Label::new(Some(&format!(
        "Permanently delete {summary}?\n\nThis operation bypasses the Trash and cannot be undone. Symbolic links will be unlinked without following their target directories."
    )));
    msg.set_xalign(0.0);
    msg.set_wrap(true);
    vbox.append(&msg);

    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(gtk4::Align::End);
    let cancel_btn = Button::with_label("Cancel");
    let w_c = win.clone();
    cancel_btn.connect_clicked(move |_| w_c.close());

    let del_btn = Button::with_label("Delete Permanently");
    del_btn.add_css_class("bx-danger-btn");
    let w_d = win.clone();
    del_btn.connect_clicked(move |_| {
        on_confirmed();
        w_d.close();
    });

    row.append(&cancel_btn);
    row.append(&del_btn);
    vbox.append(&row);

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_confirm_move_to_trash_dialog<F>(
    parent: &impl IsA<Window>,
    summary: &str,
    on_confirmed: F,
) where
    F: Fn() + 'static,
{
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Move to Trash")
        .default_width(420)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 12);
    vbox.set_margin_top(18);
    vbox.set_margin_bottom(18);
    vbox.set_margin_start(18);
    vbox.set_margin_end(18);

    let msg = Label::new(Some(&format!(
        "Move {summary}?\n\nYou can restore moved items later from the Trash."
    )));
    msg.set_xalign(0.0);
    msg.set_wrap(true);
    vbox.append(&msg);

    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(gtk4::Align::End);
    let cancel_btn = Button::with_label("Cancel");
    let w_c = win.clone();
    cancel_btn.connect_clicked(move |_| w_c.close());

    let trash_btn = Button::with_label("Move to Trash");
    trash_btn.add_css_class("bx-primary-btn");
    let w_d = win.clone();
    trash_btn.connect_clicked(move |_| {
        on_confirmed();
        w_d.close();
    });

    row.append(&cancel_btn);
    row.append(&trash_btn);
    vbox.append(&row);

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_bulk_rename_dialog(
    parent: &impl IsA<Window>,
    sources: Vec<PathBuf>,
    on_done: Rc<dyn Fn()>,
) {
    if sources.is_empty() {
        return;
    }
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(format!("Bulk Rename ({} items)", sources.len()))
        .default_width(540)
        .default_height(440)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 10);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    let mode_dd = DropDown::from_strings(&["Numbered Pattern (use #)", "Find and Replace"]);
    mode_dd.set_selected(0);
    vbox.append(&mode_dd);

    let input1 = Entry::new();
    input1.set_text("item_#");
    input1.set_placeholder_text(Some("Pattern (e.g. photo_#) or text to find"));
    vbox.append(&input1);

    let input2 = Entry::new();
    input2.set_placeholder_text(Some("Replacement text (Find & Replace mode)"));
    input2.set_visible(false);
    vbox.append(&input2);

    let start_spin = SpinButton::with_range(1.0, 9999.0, 1.0);
    start_spin.set_value(1.0);
    let keep_ext = CheckButton::with_label("Preserve original file extensions");
    keep_ext.set_active(true);

    let pat_opts = GtkBox::new(Orientation::Horizontal, 10);
    pat_opts.append(&Label::new(Some("Start #:")));
    pat_opts.append(&start_spin);
    pat_opts.append(&keep_ext);
    vbox.append(&pat_opts);

    let scroller = ScrolledWindow::new();
    scroller.set_vexpand(true);
    let preview_box = GtkBox::new(Orientation::Vertical, 4);
    scroller.set_child(Some(&preview_box));
    vbox.append(&scroller);

    let err_lbl = Label::new(None);
    err_lbl.set_xalign(0.0);
    vbox.append(&err_lbl);

    let src_rc = Rc::new(sources);
    let rebuild_preview: Rc<dyn Fn()> = {
        let mode_dd = mode_dd.clone();
        let input1 = input1.clone();
        let input2 = input2.clone();
        let start_spin = start_spin.clone();
        let keep_ext = keep_ext.clone();
        let pat_opts = pat_opts.clone();
        let preview_box = preview_box.clone();
        let err_lbl = err_lbl.clone();
        let src_rc = src_rc.clone();
        Rc::new(move || {
            let is_pattern = mode_dd.selected() == 0;
            input2.set_visible(!is_pattern);
            pat_opts.set_visible(is_pattern);

            let mode = if is_pattern {
                BulkRenameMode::PatternWithCounter {
                    template: input1.text().to_string(),
                    start_index: start_spin.value() as usize,
                    preserve_extension: keep_ext.is_active(),
                }
            } else {
                BulkRenameMode::FindReplace {
                    find: input1.text().to_string(),
                    replace_with: input2.text().to_string(),
                }
            };

            clear_box(&preview_box);
            match preview_bulk_rename(&src_rc, &mode) {
                Ok(pairs) => {
                    err_lbl.set_text("");
                    for (old_p, new_p) in pairs.into_iter().take(40) {
                        let o = old_p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let n = new_p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let row = Label::new(Some(&format!("{o}  ->  {n}")));
                        row.set_xalign(0.0);
                        preview_box.append(&row);
                    }
                }
                Err(e) => err_lbl.set_text(&e.to_string()),
            }
        })
    };

    rebuild_preview();
    {
        let rp = rebuild_preview.clone();
        mode_dd.connect_selected_notify(move |_| rp());
    }
    {
        let rp = rebuild_preview.clone();
        input1.connect_changed(move |_| rp());
    }
    {
        let rp = rebuild_preview.clone();
        input2.connect_changed(move |_| rp());
    }
    {
        let rp = rebuild_preview.clone();
        start_spin.connect_value_changed(move |_| rp());
    }
    {
        let rp = rebuild_preview.clone();
        keep_ext.connect_toggled(move |_| rp());
    }

    let btns = GtkBox::new(Orientation::Horizontal, 8);
    btns.set_halign(gtk4::Align::End);
    let cancel_btn = Button::with_label("Cancel");
    let w_c = win.clone();
    cancel_btn.connect_clicked(move |_| w_c.close());

    let apply_btn = Button::with_label("Rename All");
    apply_btn.add_css_class("bx-primary-btn");
    let w_a = win.clone();
    apply_btn.connect_clicked(move |_| {
        let mode = if mode_dd.selected() == 0 {
            BulkRenameMode::PatternWithCounter {
                template: input1.text().to_string(),
                start_index: start_spin.value() as usize,
                preserve_extension: keep_ext.is_active(),
            }
        } else {
            BulkRenameMode::FindReplace {
                find: input1.text().to_string(),
                replace_with: input2.text().to_string(),
            }
        };
        match bulk_rename_items(&src_rc, &mode) {
            Ok(_) => {
                on_done();
                w_a.close();
            }
            Err(e) => err_lbl.set_text(&e.to_string()),
        }
    });

    btns.append(&cancel_btn);
    btns.append(&apply_btn);
    vbox.append(&btns);

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_properties_dialog(parent: &impl IsA<Window>, path: &Path, on_updated: Rc<dyn Fn()>) {
    let Ok(entry) = inspect_path(path, true) else {
        show_message_dialog(parent, "Properties", "Unable to read item metadata.");
        return;
    };

    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(format!("Properties - {}", entry.name))
        .default_width(460)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 12);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    let grid = Grid::new();
    grid.set_column_spacing(12);
    grid.set_row_spacing(6);

    let rows = [
        ("Name", entry.name.clone()),
        (
            "Type",
            format!("{} ({})", entry.category.type_label(), entry.mime_type),
        ),
        (
            "Size",
            if entry.is_dir {
                "Folder".to_string()
            } else {
                format!(
                    "{} ({} bytes)",
                    format_bytes(entry.size_bytes),
                    entry.size_bytes
                )
            },
        ),
        ("Location", entry.path.display().to_string()),
        ("Modified", format_timestamp_local(entry.modified_epoch)),
        (
            "Owner / Group",
            format!("{}:{}", entry.owner_name, entry.group_name),
        ),
        (
            "Current Mode",
            format!(
                "{} ({:04o})",
                entry.permissions_rwx,
                entry.mode_raw & 0o7777
            ),
        ),
    ];

    for (idx, (k, v)) in rows.iter().enumerate() {
        let kl = Label::new(Some(k));
        kl.add_css_class("bx-muted");
        kl.set_xalign(0.0);
        let vl = Label::new(Some(v));
        vl.set_xalign(0.0);
        vl.set_wrap(true);
        vl.set_selectable(true);
        grid.attach(&kl, 0, idx as i32, 1, 1);
        grid.attach(&vl, 1, idx as i32, 1, 1);
    }
    vbox.append(&grid);

    let err_lbl = Label::new(None);
    err_lbl.set_xalign(0.0);

    if !entry.is_symlink {
        let exec_quick_opt = if !entry.is_dir {
            let cb = CheckButton::with_label("Allow executing file as program (+x)");
            cb.set_active((entry.mode_raw & 0o111) != 0);
            vbox.append(&cb);
            Some(cb)
        } else {
            None
        };

        let perm_head = Label::new(Some("UNIX PERMISSIONS"));
        perm_head.add_css_class("bx-section-title");
        perm_head.set_xalign(0.0);
        vbox.append(&perm_head);

        let pgrid = Grid::new();
        pgrid.set_column_spacing(12);
        pgrid.set_row_spacing(4);

        let bits: [(u32, &str, i32, i32); 9] = [
            (0o400, "Owner Read", 0, 0),
            (0o200, "Owner Write", 1, 0),
            (0o100, "Owner Exec", 2, 0),
            (0o040, "Group Read", 0, 1),
            (0o020, "Group Write", 1, 1),
            (0o010, "Group Exec", 2, 1),
            (0o004, "Other Read", 0, 2),
            (0o002, "Other Write", 1, 2),
            (0o001, "Other Exec", 2, 2),
        ];
        let mut checks = Vec::with_capacity(9);
        for (mask, text, col, row) in bits {
            let cb = CheckButton::with_label(text);
            cb.set_active((entry.mode_raw & mask) != 0);
            pgrid.attach(&cb, col, row, 1, 1);
            checks.push((mask, cb));
        }
        if let Some(exec_quick) = &exec_quick_opt {
            let owner_exec = checks[2].1.clone();
            let group_exec = checks[5].1.clone();
            let other_exec = checks[8].1.clone();
            exec_quick.connect_toggled(move |q| {
                let on = q.is_active();
                owner_exec.set_active(on);
                if !on {
                    group_exec.set_active(false);
                    other_exec.set_active(false);
                }
            });
        }
        vbox.append(&pgrid);
        vbox.append(&err_lbl);

        let btn_row = GtkBox::new(Orientation::Horizontal, 8);
        if !entry.is_dir {
            let hash_btn = Button::with_label("Checksums (SHA-256 / MD5)...");
            let w_hash = win.clone();
            let hash_path = entry.path.clone();
            hash_btn.connect_clicked(move |_| {
                show_checksum_dialog(&w_hash, &hash_path);
            });
            btn_row.append(&hash_btn);
        }
        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        btn_row.append(&spacer);

        let close_btn = Button::with_label("Cancel");
        let w_c = win.clone();
        close_btn.connect_clicked(move |_| w_c.close());

        let save_btn = Button::with_label("Apply Permissions");
        save_btn.add_css_class("bx-primary-btn");
        let target_p = entry.path.clone();
        let special_bits = entry.mode_raw & 0o7000;
        let w_s = win.clone();
        let err_s = err_lbl.clone();
        save_btn.connect_clicked(move |_| {
            let mut mode = special_bits;
            for (mask, cb) in &checks {
                if cb.is_active() {
                    mode |= *mask;
                }
            }
            match set_unix_permissions(&target_p, mode) {
                Ok(()) => {
                    on_updated();
                    w_s.close();
                }
                Err(e) => err_s.set_text(&e.to_string()),
            }
        });
        btn_row.append(&close_btn);
        btn_row.append(&save_btn);
        vbox.append(&btn_row);
    } else {
        let close_btn = Button::with_label("Close");
        close_btn.set_halign(gtk4::Align::End);
        let w_c = win.clone();
        close_btn.connect_clicked(move |_| w_c.close());
        vbox.append(&close_btn);
    }

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_create_archive_dialog(
    parent: &impl IsA<Window>,
    core: FileManagerCore,
    sources: Vec<PathBuf>,
    dest_dir: PathBuf,
    on_enqueued: Rc<dyn Fn()>,
) {
    if sources.is_empty() {
        return;
    }
    let default_stem = sources[0]
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "archive".to_string());

    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Create Archive")
        .default_width(430)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 10);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    vbox.append(&Label::new(Some("Archive Base Name:")));
    let name_entry = Entry::new();
    name_entry.set_text(&default_stem);
    vbox.append(&name_entry);

    vbox.append(&Label::new(Some("Format:")));
    let fmt_dd = DropDown::from_strings(&[
        "ZIP (.zip)",
        "TAR.GZ (.tar.gz)",
        "TAR.ZST Zstandard (.tar.zst)",
        "TAR.XZ (.tar.xz)",
        "7-Zip (.7z)",
        "TAR (.tar)",
    ]);
    fmt_dd.set_selected(0);
    vbox.append(&fmt_dd);

    let err_lbl = Label::new(None);
    err_lbl.set_xalign(0.0);
    vbox.append(&err_lbl);

    let btns = GtkBox::new(Orientation::Horizontal, 8);
    btns.set_halign(gtk4::Align::End);
    let cancel_btn = Button::with_label("Cancel");
    let w_c = win.clone();
    cancel_btn.connect_clicked(move |_| w_c.close());

    let create_btn = Button::with_label("Compress");
    create_btn.add_css_class("bx-primary-btn");
    let w_ok = win.clone();
    create_btn.connect_clicked(move |_| {
        let stem = name_entry.text().trim().to_string();
        if stem.is_empty() || stem.contains('/') {
            err_lbl.set_text("Enter a valid archive name without '/'.");
            return;
        }
        let fmt = match fmt_dd.selected() {
            1 => ArchiveFormat::TarGz,
            2 => ArchiveFormat::TarZst,
            3 => ArchiveFormat::TarXz,
            4 => ArchiveFormat::SevenZip,
            5 => ArchiveFormat::Tar,
            _ => ArchiveFormat::Zip,
        };
        let out_path = dest_dir.join(format!("{stem}.{}", fmt.extension()));
        core.transfers.enqueue(TransferRequest {
            kind: TransferOpKind::CreateArchive(fmt),
            sources: sources.clone(),
            destination_dir: Some(out_path),
            collision: CollisionPolicy::Replace,
            confirmed_permanent: false,
        });
        on_enqueued();
        w_ok.close();
    });

    btns.append(&cancel_btn);
    btns.append(&create_btn);
    vbox.append(&btns);

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_extract_to_dialog(
    parent: &impl IsA<Window>,
    core: FileManagerCore,
    archive_path: PathBuf,
    default_target_dir: PathBuf,
    on_enqueued: Rc<dyn Fn()>,
) {
    show_text_prompt_dialog(
        parent,
        "Extract Archive To",
        "Destination Folder Path (validated against archive path traversal):",
        &default_target_dir.display().to_string(),
        "Extract",
        move |dest_str| {
            let target = PathBuf::from(dest_str.trim());
            if !target.is_absolute() {
                return Err("Destination path must be absolute.".into());
            }
            core.transfers.enqueue(TransferRequest {
                kind: TransferOpKind::ExtractArchive,
                sources: vec![archive_path.clone()],
                destination_dir: Some(target),
                collision: CollisionPolicy::AutoRename,
                confirmed_permanent: false,
            });
            on_enqueued();
            Ok(())
        },
    );
}

pub fn show_open_with_dialog(parent: &impl IsA<Window>, path: PathBuf, mime_type: String) {
    let apps = list_applications_for_mime(&mime_type);
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Open With Application")
        .default_width(430)
        .default_height(360)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 10);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    let head = Label::new(Some(&format!("Registered handlers for {mime_type}:")));
    head.set_xalign(0.0);
    vbox.append(&head);

    let set_default_cb = CheckButton::with_label("Set as default application for this file type");
    vbox.append(&set_default_cb);

    let scroller = ScrolledWindow::new();
    scroller.set_vexpand(true);
    let list = GtkBox::new(Orientation::Vertical, 6);
    scroller.set_child(Some(&list));
    vbox.append(&scroller);

    if apps.is_empty() {
        let none = Label::new(Some(
            "No desktop applications registered for this MIME type.",
        ));
        none.add_css_class("bx-muted");
        list.append(&none);
    } else {
        for app in apps {
            let label = if app.is_default {
                format!("{} (Default) - {}", app.name, app.executable)
            } else {
                format!("{} - {}", app.name, app.executable)
            };
            let btn = Button::with_label(&label);
            let p_clone = path.clone();
            let m_clone = mime_type.clone();
            let app_id = app.id.clone();
            let sd_cb = set_default_cb.clone();
            let w_close = win.clone();
            btn.connect_clicked(move |_| {
                if sd_cb.is_active() {
                    let _ = set_default_application_for_mime(&m_clone, &app_id);
                }
                let _ = open_path_with_app_id(&p_clone, &m_clone, &app_id);
                w_close.close();
            });
            list.append(&btn);
        }
    }

    let close_btn = Button::with_label("Close");
    close_btn.set_halign(gtk4::Align::End);
    let w_c = win.clone();
    close_btn.connect_clicked(move |_| w_c.close());
    vbox.append(&close_btn);

    win.set_child(Some(&vbox));
    win.present();
}

pub fn show_settings_window(
    parent: &impl IsA<Window>,
    core: FileManagerCore,
    on_applied: Rc<dyn Fn()>,
) {
    let cfg = core.config();
    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("BANYUX File Manager - Settings")
        .default_width(600)
        .default_height(500)
        .build();
    win.add_css_class("bx-files-window");

    let outer = GtkBox::new(Orientation::Vertical, 12);
    outer.set_margin_top(14);
    outer.set_margin_bottom(14);
    outer.set_margin_start(14);
    outer.set_margin_end(14);

    let notebook = Notebook::new();
    notebook.set_vexpand(true);

    // 1. General Tab
    let gen_box = make_settings_page();
    let startup_entry = Entry::new();
    startup_entry.set_placeholder_text(Some("Default (User Home Directory)"));
    if let Some(s) = &cfg.startup_location {
        startup_entry.set_text(s);
    }
    let restore_tabs_cb = CheckButton::with_label("Restore open tabs and split panes on startup");
    restore_tabs_cb.set_active(cfg.restore_session_tabs);

    let view_dd = DropDown::new(
        Some(StringList::new(&[
            "Details List",
            "Icon Grid",
            "Compact List",
        ])),
        gtk4::Expression::NONE,
    );
    view_dd.set_selected(match cfg.default_view_mode {
        ViewMode::Details => 0,
        ViewMode::Icons => 1,
        ViewMode::Compact => 2,
    });

    let sort_dd = DropDown::new(
        Some(StringList::new(&["Name", "Size", "Type", "Modified Date"])),
        gtk4::Expression::NONE,
    );
    sort_dd.set_selected(match cfg.default_sort_key {
        SortKey::Name => 0,
        SortKey::Size => 1,
        SortKey::Type => 2,
        SortKey::Modified => 3,
    });

    let order_dd = DropDown::new(
        Some(StringList::new(&["Ascending", "Descending"])),
        gtk4::Expression::NONE,
    );
    order_dd.set_selected(match cfg.default_sort_order {
        SortOrder::Ascending => 0,
        SortOrder::Descending => 1,
    });
    let folders_first_cb = CheckButton::with_label("Sort folders before files");
    folders_first_cb.set_active(cfg.folders_first);

    gen_box.append(&make_labeled_row("Startup Folder:", &startup_entry));
    gen_box.append(&make_labeled_row("Default View Mode:", &view_dd));
    gen_box.append(&make_labeled_row("Default Sort Field:", &sort_dd));
    gen_box.append(&make_labeled_row("Sort Direction:", &order_dd));
    gen_box.append(&folders_first_cb);
    gen_box.append(&restore_tabs_cb);
    notebook.append_page(&gen_box, Some(&Label::new(Some("General"))));

    // 2. Appearance Tab
    let app_box = make_settings_page();
    let theme_dd = DropDown::new(
        Some(StringList::new(&[
            "BANYUX Executive Dark",
            "BANYUX Executive Light",
            "Follow System",
        ])),
        gtk4::Expression::NONE,
    );
    theme_dd.set_selected(match cfg.theme {
        ThemePreference::Dark => 0,
        ThemePreference::Light => 1,
        ThemePreference::System => 2,
    });
    let icon_spin = SpinButton::with_range(24.0, 128.0, 8.0);
    icon_spin.set_value(cfg.icon_size_px as f64);

    let sidebar_cb = CheckButton::with_label("Show Places sidebar");
    sidebar_cb.set_active(cfg.show_sidebar);
    let toolbar_cb = CheckButton::with_label("Show navigation toolbar");
    toolbar_cb.set_active(cfg.show_toolbar);
    let preview_cb = CheckButton::with_label("Enable inline file preview inside Information panel");
    preview_cb.set_active(cfg.show_preview_panel);
    let info_cb = CheckButton::with_label("Auto-open Information & Preview right panel on startup");
    info_cb.set_active(cfg.show_info_panel);

    app_box.append(&make_labeled_row("Color Theme:", &theme_dd));
    app_box.append(&make_labeled_row("Grid Icon Size (px):", &icon_spin));
    app_box.append(&sidebar_cb);
    app_box.append(&toolbar_cb);
    app_box.append(&info_cb);
    app_box.append(&preview_cb);
    notebook.append_page(&app_box, Some(&Label::new(Some("Appearance"))));

    // 3. Behavior Tab
    let beh_box = make_settings_page();
    let click_dd = DropDown::new(
        Some(StringList::new(&[
            "Double-click to open items",
            "Single-click to open items",
        ])),
        gtk4::Expression::NONE,
    );
    click_dd.set_selected(match cfg.click_activation {
        ClickActivation::DoubleClick => 0,
        ClickActivation::SingleClick => 1,
    });
    let folder_beh_dd = DropDown::new(
        Some(StringList::new(&["Open in current tab", "Open in new tab"])),
        gtk4::Expression::NONE,
    );
    folder_beh_dd.set_selected(match cfg.folder_open_behavior {
        FolderOpenBehavior::SameTab => 0,
        FolderOpenBehavior::NewTab => 1,
    });
    let hidden_cb = CheckButton::with_label("Show hidden dotfiles by default (Ctrl+H)");
    hidden_cb.set_active(cfg.show_hidden_files);
    let confirm_trash_cb = CheckButton::with_label("Ask confirmation before moving items to Trash");
    confirm_trash_cb.set_active(cfg.confirm_trash);

    beh_box.append(&make_labeled_row("Activation Mode:", &click_dd));
    beh_box.append(&make_labeled_row("Folder Opening:", &folder_beh_dd));
    beh_box.append(&hidden_cb);
    beh_box.append(&confirm_trash_cb);
    notebook.append_page(&beh_box, Some(&Label::new(Some("Behavior"))));

    // 4. Performance Tab
    let perf_box = make_settings_page();
    let thumb_cb = CheckButton::with_label("Enable lazy image thumbnail generation");
    thumb_cb.set_active(cfg.enable_thumbnails);
    let media_pdf_thumb_cb = CheckButton::with_label(
        "Enable PDF first-page & video frame thumbnails (pdftoppm / ffmpeg)",
    );
    media_pdf_thumb_cb.set_active(cfg.enable_media_pdf_thumbnails);
    let search_idx_cb = CheckButton::with_label(
        "Enable local SQLite fast search index cache (and plocate when installed)",
    );
    search_idx_cb.set_active(cfg.enable_search_index);

    let cache_limit_spin = SpinButton::with_range(16.0, 2048.0, 16.0);
    cache_limit_spin.set_value(cfg.thumbnail_cache_limit_mib as f64);
    let max_src_spin = SpinButton::with_range(1.0, 256.0, 2.0);
    max_src_spin.set_value(cfg.max_thumbnail_source_mib as f64);
    let preview_kib_spin = SpinButton::with_range(8.0, 512.0, 8.0);
    preview_kib_spin.set_value(cfg.max_preview_text_kib as f64);
    let search_cap_spin = SpinButton::with_range(100.0, 20000.0, 100.0);
    search_cap_spin.set_value(cfg.search_max_results as f64);

    let cache_status = Label::new(Some(&format!(
        "Thumbnail cache: {}  |  Indexed search entries: {}",
        format_bytes(core.thumbnails.total_cached_bytes().unwrap_or(0)),
        core.db.search_index_count().unwrap_or(0)
    )));
    cache_status.set_xalign(0.0);
    cache_status.add_css_class("bx-muted");

    let maint_row = GtkBox::new(Orientation::Horizontal, 8);
    let clear_cache_btn = Button::with_label("Clear Thumbnail Cache");
    {
        let c_core = core.clone();
        let cs = cache_status.clone();
        clear_cache_btn.connect_clicked(move |_| {
            let removed = c_core.thumbnails.clear_all().unwrap_or(0);
            let idx_cnt = c_core.db.search_index_count().unwrap_or(0);
            cs.set_text(&format!(
                "Cleared {removed} thumbnail(s). Indexed entries: {idx_cnt}"
            ));
        });
    }
    let build_idx_btn = Button::with_label("Index Home Directory");
    {
        let c_core = core.clone();
        let cs = cache_status.clone();
        build_idx_btn.connect_clicked(move |_| {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let indexed =
                rebuild_search_index_for_directory(&c_core.db, &c_core.paths.home_dir, &cancel)
                    .unwrap_or(0);
            cs.set_text(&format!("Indexed {indexed} entries under Home."));
        });
    }
    let clear_idx_btn = Button::with_label("Clear Search Index");
    {
        let c_core = core.clone();
        let cs = cache_status.clone();
        clear_idx_btn.connect_clicked(move |_| {
            let _ = c_core.db.clear_search_index();
            cs.set_text("Cleared local SQLite search index (0 entries).");
        });
    }
    maint_row.append(&clear_cache_btn);
    maint_row.append(&build_idx_btn);
    maint_row.append(&clear_idx_btn);

    perf_box.append(&thumb_cb);
    perf_box.append(&media_pdf_thumb_cb);
    perf_box.append(&search_idx_cb);
    perf_box.append(&make_labeled_row(
        "Thumbnail Cache Limit (MiB):",
        &cache_limit_spin,
    ));
    perf_box.append(&make_labeled_row(
        "Max Image Size for Thumbnail (MiB):",
        &max_src_spin,
    ));
    perf_box.append(&make_labeled_row(
        "Max Text Preview Size (KiB):",
        &preview_kib_spin,
    ));
    perf_box.append(&make_labeled_row("Search Result Limit:", &search_cap_spin));
    perf_box.append(&cache_status);
    perf_box.append(&maint_row);
    notebook.append_page(&perf_box, Some(&Label::new(Some("Performance"))));

    // 5. Advanced Tab
    let adv_box = make_settings_page();
    let term_entry = Entry::new();
    term_entry.set_placeholder_text(Some(
        "Auto-detect ($TERMINAL, kitty, alacritty, foot, ptyxis...)",
    ));
    if let Some(t) = &cfg.terminal_executable {
        term_entry.set_text(t);
    }
    let ar_dd = DropDown::new(
        Some(StringList::new(&[
            "Automatic (Rust ZIP/TAR + bsdtar XZ)",
            "Prefer Internal Rust Archive Engine",
            "Prefer System bsdtar",
        ])),
        gtk4::Expression::NONE,
    );
    ar_dd.set_selected(match cfg.archive_backend {
        ArchiveBackendPreference::Auto => 0,
        ArchiveBackendPreference::Internal => 1,
        ArchiveBackendPreference::Bsdtar => 2,
    });
    let log_dd = DropDown::new(
        Some(StringList::new(&["info", "warn", "error", "debug"])),
        gtk4::Expression::NONE,
    );
    log_dd.set_selected(match cfg.log_level.as_str() {
        "warn" => 1,
        "error" => 2,
        "debug" => 3,
        _ => 0,
    });

    // Optional single custom action quick-add row (`Label | Program | Args`)
    let ca_label = Entry::new();
    ca_label.set_placeholder_text(Some("Action Label (e.g. Open in Code)"));
    let ca_prog = Entry::new();
    ca_prog.set_placeholder_text(Some("Program binary (e.g. code)"));
    if let Some(first_ca) = cfg.custom_actions.first() {
        ca_label.set_text(&first_ca.label);
        ca_prog.set_text(&first_ca.program);
    }

    adv_box.append(&make_labeled_row("Terminal Executable:", &term_entry));
    adv_box.append(&make_labeled_row("Archive Backend:", &ar_dd));
    adv_box.append(&make_labeled_row("Logging Level:", &log_dd));
    adv_box.append(&make_labeled_row("Custom Action Label:", &ca_label));
    adv_box.append(&make_labeled_row("Custom Action Binary:", &ca_prog));
    notebook.append_page(&adv_box, Some(&Label::new(Some("Advanced"))));

    outer.append(&notebook);

    let btns = GtkBox::new(Orientation::Horizontal, 8);
    btns.set_halign(gtk4::Align::End);
    let cancel_btn = Button::with_label("Cancel");
    let w_c = win.clone();
    cancel_btn.connect_clicked(move |_| w_c.close());

    let save_btn = Button::with_label("Save & Apply");
    save_btn.add_css_class("bx-primary-btn");
    let w_s = win.clone();
    save_btn.connect_clicked(move |_| {
        let mut next = core.config();
        let st = startup_entry.text().trim().to_string();
        next.startup_location = if st.is_empty() { None } else { Some(st) };
        next.restore_session_tabs = restore_tabs_cb.is_active();
        next.default_view_mode = match view_dd.selected() {
            1 => ViewMode::Icons,
            2 => ViewMode::Compact,
            _ => ViewMode::Details,
        };
        next.default_sort_key = match sort_dd.selected() {
            1 => SortKey::Size,
            2 => SortKey::Type,
            3 => SortKey::Modified,
            _ => SortKey::Name,
        };
        next.default_sort_order = if order_dd.selected() == 1 {
            SortOrder::Descending
        } else {
            SortOrder::Ascending
        };
        next.folders_first = folders_first_cb.is_active();

        next.theme = match theme_dd.selected() {
            1 => ThemePreference::Light,
            2 => ThemePreference::System,
            _ => ThemePreference::Dark,
        };
        next.icon_size_px = icon_spin.value() as u32;
        next.show_sidebar = sidebar_cb.is_active();
        next.show_toolbar = toolbar_cb.is_active();
        next.show_info_panel = info_cb.is_active();
        next.show_preview_panel = preview_cb.is_active();

        next.click_activation = if click_dd.selected() == 1 {
            ClickActivation::SingleClick
        } else {
            ClickActivation::DoubleClick
        };
        next.folder_open_behavior = if folder_beh_dd.selected() == 1 {
            FolderOpenBehavior::NewTab
        } else {
            FolderOpenBehavior::SameTab
        };
        next.show_hidden_files = hidden_cb.is_active();
        next.confirm_trash = confirm_trash_cb.is_active();

        next.enable_thumbnails = thumb_cb.is_active();
        next.enable_media_pdf_thumbnails = media_pdf_thumb_cb.is_active();
        next.enable_search_index = search_idx_cb.is_active();
        next.thumbnail_cache_limit_mib = cache_limit_spin.value() as u32;
        next.max_thumbnail_source_mib = max_src_spin.value() as u32;
        next.max_preview_text_kib = preview_kib_spin.value() as u32;
        next.search_max_results = search_cap_spin.value() as usize;

        let tm = term_entry.text().trim().to_string();
        next.terminal_executable = if tm.is_empty() { None } else { Some(tm) };
        next.archive_backend = match ar_dd.selected() {
            1 => ArchiveBackendPreference::Internal,
            2 => ArchiveBackendPreference::Bsdtar,
            _ => ArchiveBackendPreference::Auto,
        };
        next.log_level = match log_dd.selected() {
            1 => "warn".into(),
            2 => "error".into(),
            3 => "debug".into(),
            _ => "info".into(),
        };

        let cl = ca_label.text().trim().to_string();
        let cp = ca_prog.text().trim().to_string();
        if !cl.is_empty() && !cp.is_empty() {
            next.custom_actions = vec![CustomActionSpec {
                id: "user_custom_1".into(),
                label: cl,
                program: cp,
                args: vec!["%F".into()],
                for_directories: true,
                for_files: true,
            }];
        } else {
            next.custom_actions.clear();
        }

        if let Ok(saved) = core.update_config(next) {
            apply_theme(saved.theme);
            on_applied();
            w_s.close();
        }
    });

    btns.append(&cancel_btn);
    btns.append(&save_btn);
    outer.append(&btns);

    win.set_child(Some(&outer));
    win.present();
}

fn make_settings_page() -> GtkBox {
    let b = GtkBox::new(Orientation::Vertical, 10);
    b.set_margin_top(14);
    b.set_margin_bottom(14);
    b.set_margin_start(14);
    b.set_margin_end(14);
    b
}

fn make_labeled_row(label_txt: &str, widget: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 12);
    let lbl = Label::new(Some(label_txt));
    lbl.set_xalign(0.0);
    lbl.set_width_request(230);
    widget.as_ref().set_hexpand(true);
    row.append(&lbl);
    row.append(widget);
    row
}

pub fn show_checksum_dialog(parent: &impl IsA<Window>, path: &Path) {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());

    let win = Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(format!("Checksums - {file_name}"))
        .default_width(560)
        .build();
    win.add_css_class("bx-files-window");

    let vbox = GtkBox::new(Orientation::Vertical, 10);
    vbox.set_margin_top(16);
    vbox.set_margin_bottom(16);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    let file_lbl = Label::new(Some(&path.display().to_string()));
    file_lbl.add_css_class("bx-muted");
    file_lbl.set_xalign(0.0);
    file_lbl.set_wrap(true);
    file_lbl.set_selectable(true);
    vbox.append(&file_lbl);

    let progress_bar = ProgressBar::new();
    progress_bar.set_show_text(true);
    progress_bar.set_text(Some("Computing SHA-256 and MD5..."));
    vbox.append(&progress_bar);

    let make_hash_row = |label: &str| -> (GtkBox, Entry, Button) {
        let r = GtkBox::new(Orientation::Horizontal, 8);
        let l = Label::new(Some(label));
        l.set_width_request(76);
        l.set_xalign(0.0);
        let ent = Entry::new();
        ent.set_editable(false);
        ent.set_hexpand(true);
        ent.set_text("Calculating...");
        let copy_btn = Button::with_label("Copy");
        copy_btn.set_sensitive(false);
        let ent_c = ent.clone();
        copy_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(ent_c.text().as_str());
            }
        });
        r.append(&l);
        r.append(&ent);
        r.append(&copy_btn);
        (r, ent, copy_btn)
    };

    let (sha_row, sha_entry, sha_copy) = make_hash_row("SHA-256:");
    let (md5_row, md5_entry, md5_copy) = make_hash_row("MD5:");
    vbox.append(&sha_row);
    vbox.append(&md5_row);

    let sidecar = detect_expected_checksum_from_sidecar(path);
    let verify_head = Label::new(Some("VERIFY AGAINST EXPECTED HASH"));
    verify_head.add_css_class("bx-section-title");
    verify_head.set_xalign(0.0);
    vbox.append(&verify_head);

    let expected_entry = Entry::new();
    expected_entry.set_placeholder_text(Some(
        "Paste expected SHA-256 or MD5 digest (auto-loaded from .sha256/.md5 if present)...",
    ));
    if let Some((algo, hex)) = &sidecar {
        expected_entry.set_text(hex);
        expected_entry.set_tooltip_text(Some(&format!("Auto-detected {algo} sidecar")));
    }
    vbox.append(&expected_entry);

    let verdict_lbl = Label::new(Some("Waiting for digest calculation..."));
    verdict_lbl.set_xalign(0.0);
    vbox.append(&verdict_lbl);

    let computed_pair: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));
    let update_verdict = {
        let exp_e = expected_entry.clone();
        let v_lbl = verdict_lbl.clone();
        let pair_ref = computed_pair.clone();
        Rc::new(move || {
            v_lbl.remove_css_class("bx-hash-match");
            v_lbl.remove_css_class("bx-hash-mismatch");
            let expected = exp_e
                .text()
                .trim()
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let guard = pair_ref.borrow();
            let Some((sha_hex, md5_hex)) = guard.as_ref() else {
                v_lbl.set_text("Computing digests...");
                return;
            };
            if expected.is_empty() {
                v_lbl.set_text("Digests ready. Paste an expected hash above to compare.");
            } else if expected == *sha_hex {
                v_lbl.add_css_class("bx-hash-match");
                v_lbl.set_text("MATCH (SHA-256 verified)");
            } else if expected == *md5_hex {
                v_lbl.add_css_class("bx-hash-match");
                v_lbl.set_text("MATCH (MD5 verified)");
            } else {
                v_lbl.add_css_class("bx-hash-mismatch");
                v_lbl.set_text("MISMATCH: Hash does not match SHA-256 or MD5");
            }
        })
    };

    {
        let uv = update_verdict.clone();
        expected_entry.connect_changed(move |_| uv());
    }

    let btn_row = GtkBox::new(Orientation::Horizontal, 8);
    btn_row.set_halign(gtk4::Align::End);
    let close_btn = Button::with_label("Close");
    let w_close = win.clone();
    close_btn.connect_clicked(move |_| w_close.close());
    btn_row.append(&close_btn);
    vbox.append(&btn_row);

    win.set_child(Some(&vbox));

    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let cancel_close = cancel_flag.clone();
        win.connect_close_request(move |_| {
            cancel_close.store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
    }

    enum HashMsg {
        Progress(u64, u64),
        Done(Result<(String, String, u64), String>),
    }

    let (tx, rx) = mpsc::channel::<HashMsg>();
    let target_path = path.to_path_buf();
    let cancel_bg = cancel_flag;
    std::thread::spawn(move || {
        let mut last_pct = 101u64;
        let res = compute_file_digests(&target_path, &cancel_bg, |done, total| {
            let pct = if total > 0 {
                done.saturating_mul(100) / total
            } else {
                100
            };
            if pct != last_pct {
                last_pct = pct;
                let _ = tx.send(HashMsg::Progress(done, total));
            }
        });
        let mapped = res
            .map(|d| (d.sha256, d.md5, d.size_bytes))
            .map_err(|e| e.to_string());
        let _ = tx.send(HashMsg::Done(mapped));
    });

    let p_bar = progress_bar;
    let s_ent = sha_entry;
    let m_ent = md5_entry;
    let s_cp = sha_copy;
    let m_cp = md5_copy;
    let v_lbl = verdict_lbl;
    let uv_done = update_verdict;
    let pair_done = computed_pair;
    let w_weak = win.downgrade();

    glib::timeout_add_local(Duration::from_millis(60), move || {
        if w_weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        while let Ok(msg) = rx.try_recv() {
            match msg {
                HashMsg::Progress(done, total) => {
                    let frac = if total > 0 {
                        (done as f64 / total as f64).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    p_bar.set_fraction(frac);
                    p_bar.set_text(Some(&format!(
                        "{:.1}% ({} / {})",
                        frac * 100.0,
                        format_bytes(done),
                        format_bytes(total)
                    )));
                }
                HashMsg::Done(Ok((sha_hex, md5_hex, size_bytes))) => {
                    p_bar.set_fraction(1.0);
                    p_bar.set_text(Some(&format!("Completed ({})", format_bytes(size_bytes))));
                    s_ent.set_text(&sha_hex);
                    m_ent.set_text(&md5_hex);
                    s_cp.set_sensitive(true);
                    m_cp.set_sensitive(true);
                    *pair_done.borrow_mut() = Some((sha_hex, md5_hex));
                    uv_done();
                    return glib::ControlFlow::Break;
                }
                HashMsg::Done(Err(err_msg)) => {
                    p_bar.set_text(Some("Failed"));
                    v_lbl.add_css_class("bx-hash-mismatch");
                    v_lbl.set_text(&format!("Error: {err_msg}"));
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });

    win.present();
}
