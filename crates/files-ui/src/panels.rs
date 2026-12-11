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
use gtk4::prelude::*;
use gtk4::{
    gdk, glib, Align, Box as GtkBox, Button, Entry, Grid, Image, Label, Orientation, Picture,
    Popover, ProgressBar, ScrolledWindow, Separator, TextView, WrapMode,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RichIconKey {
    FolderDefault,
    FolderDesktop,
    FolderDocuments,
    FolderDownloads,
    FolderMusic,
    FolderPictures,
    FolderVideos,
    FolderProjects,
    FilePdf,
    FileArchive,
    FilePackage,
    FileImage,
    FileVideo,
    FileAudio,
    FileCodeRust,
    FileCodeScript,
    FileCodeData,
    FileText,
    FileExecutable,
    FileGeneric,
    BrokenSymlink,
    SpecialDevice,
}

thread_local! {
    static RICH_ICON_CACHE: RefCell<HashMap<RichIconKey, gdk::Texture>> =
        RefCell::new(HashMap::new());
}

fn folder_svg(tab: &str, body_top: &str, body_bot: &str, emblem_svg: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64" fill="none">
  <defs>
    <linearGradient id="fg" x1="8" y1="18" x2="56" y2="54" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="{body_top}"/>
      <stop offset="100%" stop-color="{body_bot}"/>
    </linearGradient>
  </defs>
  <path d="M6 15C6 12.24 8.24 10 11 10H24.2C25.8 10 27.3 10.76 28.24 12.05L31.4 16H53C55.76 16 58 18.24 58 21V24H6V15Z" fill="{tab}"/>
  <rect x="6" y="19" width="52" height="35" rx="7" fill="url(#fg)"/>
  <path d="M6 25C6 22.8 7.8 21 10 21H54C56.2 21 58 22.8 58 25V26H6V25Z" fill="#FFFFFF" fill-opacity="0.16"/>
  {emblem_svg}
</svg>"##
    )
}

fn doc_svg(accent_top: &str, accent_bot: &str, badge: &str, glyph_svg: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64" fill="none">
  <defs>
    <linearGradient id="bg" x1="12" y1="6" x2="52" y2="58" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#273248"/>
      <stop offset="100%" stop-color="#1A2233"/>
    </linearGradient>
    <linearGradient id="ac" x1="12" y1="6" x2="52" y2="30" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="{accent_top}"/>
      <stop offset="100%" stop-color="{accent_bot}"/>
    </linearGradient>
  </defs>
  <path d="M13 10C13 7.79 14.79 6 17 6H39L51 18V54C51 56.21 49.21 58 47 58H17C14.79 58 13 56.21 13 54V10Z" fill="url(#bg)" stroke="#3B4966" stroke-width="1.5"/>
  <path d="M39 6L51 18H43C40.79 18 39 16.21 39 14V6Z" fill="url(#ac)"/>
  <rect x="13" y="6" width="5" height="52" rx="2.5" fill="url(#ac)"/>
  {glyph_svg}
  <rect x="20" y="42" width="26" height="11" rx="3.5" fill="url(#ac)"/>
  <text x="33" y="50.2" text-anchor="middle" font-family="sans-serif" font-size="7.5" font-weight="800" fill="#FFFFFF">{badge}</text>
</svg>"##
    )
}

fn build_rich_svg(key: RichIconKey) -> String {
    match key {
        RichIconKey::FolderDefault => folder_svg(
            "#1D4ED8",
            "#3B82F6",
            "#2563EB",
            r##"<rect x="20" y="34" width="24" height="3.5" rx="1.75" fill="#DBEAFE" fill-opacity="0.55"/>"##,
        ),
        RichIconKey::FolderDesktop => folder_svg(
            "#0369A1",
            "#38BDF8",
            "#0284C7",
            r##"<rect x="23" y="29" width="18" height="12" rx="2" stroke="#E0F2FE" stroke-width="2.2"/><path d="M28 45H36M32 41V45" stroke="#E0F2FE" stroke-width="2.2" stroke-linecap="round"/>"##,
        ),
        RichIconKey::FolderDocuments => folder_svg(
            "#1D4ED8",
            "#60A5FA",
            "#2563EB",
            r##"<path d="M25 28H35L39 32V45H25V28Z" stroke="#EFF6FF" stroke-width="2.1" stroke-linejoin="round"/><path d="M28 36H36M28 40H34" stroke="#EFF6FF" stroke-width="2" stroke-linecap="round"/>"##,
        ),
        RichIconKey::FolderDownloads => folder_svg(
            "#0F766E",
            "#2DD4BF",
            "#0D9488",
            r##"<path d="M32 28V41M26.5 36.5L32 42L37.5 36.5M25 45H39" stroke="#ECFEFF" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FolderMusic => folder_svg(
            "#6D28D9",
            "#A78BFA",
            "#7C3AED",
            r##"<path d="M28 42V30L39 28V40" stroke="#F5F3FF" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/><circle cx="25.5" cy="42.5" r="2.8" fill="#F5F3FF"/><circle cx="36.5" cy="40.5" r="2.8" fill="#F5F3FF"/>"##,
        ),
        RichIconKey::FolderPictures => folder_svg(
            "#047857",
            "#34D399",
            "#059669",
            r##"<rect x="22" y="28" width="20" height="16" rx="2.5" stroke="#ECFDF5" stroke-width="2"/><circle cx="27.5" cy="33" r="1.8" fill="#ECFDF5"/><path d="M23.5 41.5L29 36.5L33 40L36.5 37L40.5 41.5" stroke="#ECFDF5" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FolderVideos => folder_svg(
            "#BE185D",
            "#F472B6",
            "#DB2777",
            r##"<circle cx="32" cy="36.5" r="8.5" stroke="#FDF2F8" stroke-width="2"/><path d="M29.8 32.8L36.5 36.5L29.8 40.2V32.8Z" fill="#FDF2F8"/>"##,
        ),
        RichIconKey::FolderProjects => folder_svg(
            "#1E40AF",
            "#38BDF8",
            "#1D4ED8",
            r##"<path d="M27.5 32L23 36.5L27.5 41M36.5 32L41 36.5L36.5 41M33.5 30.5L30.5 42.5" stroke="#E0F2FE" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FilePdf => doc_svg(
            "#F87171",
            "#DC2626",
            "PDF",
            r##"<path d="M24 23C24 23 29 36 39 34C41 33.5 33 28 24 33" stroke="#FCA5A5" stroke-width="2.2" stroke-linecap="round"/>"##,
        ),
        RichIconKey::FileArchive => doc_svg(
            "#FBBF24",
            "#D97706",
            "ZIP",
            r##"<path d="M32 16V37" stroke="#FDE68A" stroke-width="2.2" stroke-dasharray="3 2.5"/><rect x="28.5" y="27" width="7" height="8" rx="1.8" fill="#FBBF24"/>"##,
        ),
        RichIconKey::FilePackage => doc_svg(
            "#FB7185",
            "#E11D48",
            "PKG",
            r##"<path d="M32 20L41 25V34L32 39L23 34V25L32 20Z" stroke="#FECDD3" stroke-width="2"/><path d="M23 25L32 30L41 25M32 30V39" stroke="#FECDD3" stroke-width="1.8"/>"##,
        ),
        RichIconKey::FileImage => doc_svg(
            "#34D399",
            "#059669",
            "IMG",
            r##"<rect x="22" y="21" width="22" height="16" rx="2.5" stroke="#A7F3D0" stroke-width="2"/><circle cx="27.5" cy="26.5" r="2" fill="#A7F3D0"/><path d="M23.5 34.5L29 29.5L33.5 33.5L37 30.5L42.5 34.5" stroke="#A7F3D0" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FileVideo => doc_svg(
            "#A78BFA",
            "#7C3AED",
            "VID",
            r##"<circle cx="33" cy="29" r="8.5" stroke="#DDD6FE" stroke-width="2"/><path d="M30.5 25L37.5 29L30.5 33V25Z" fill="#DDD6FE"/>"##,
        ),
        RichIconKey::FileAudio => doc_svg(
            "#F472B6",
            "#DB2777",
            "AUD",
            r##"<path d="M24 31V27M28 34V24M32 36V22M36 33V25M40 31V27" stroke="#FBCFE8" stroke-width="2.4" stroke-linecap="round"/>"##,
        ),
        RichIconKey::FileCodeRust => doc_svg(
            "#FB923C",
            "#EA580C",
            "RS",
            r##"<path d="M28 24L22.5 29.5L28 35M38 24L43.5 29.5L38 35M34.5 23L31.5 36" stroke="#FED7AA" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FileCodeScript => doc_svg(
            "#38BDF8",
            "#0284C7",
            "CODE",
            r##"<path d="M27.5 24L22.5 29L27.5 34M38.5 24L43.5 29L38.5 34M34.5 23L31.5 35" stroke="#BAE6FD" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FileCodeData => doc_svg(
            "#60A5FA",
            "#2563EB",
            "DATA",
            r##"<path d="M26 23C24 23 24 26 24 27.5C24 29 22 29.5 22 29.5C22 29.5 24 30 24 31.5C24 33 24 36 26 36M40 23C42 23 42 26 42 27.5C42 29 44 29.5 44 29.5C44 29.5 42 30 42 31.5C42 33 42 36 40 36" stroke="#BFDBFE" stroke-width="2" stroke-linecap="round"/>"##,
        ),
        RichIconKey::FileText => doc_svg(
            "#38BDF8",
            "#2563EB",
            "TXT",
            r##"<path d="M22 23H42M22 29H42M22 35H34" stroke="#CBD5E1" stroke-width="2.4" stroke-linecap="round"/>"##,
        ),
        RichIconKey::FileExecutable => doc_svg(
            "#2DD4BF",
            "#0D9488",
            "BIN",
            r##"<path d="M23 24L29 29L23 34M31 34H41" stroke="#99F6E4" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"##,
        ),
        RichIconKey::FileGeneric => doc_svg(
            "#64748B",
            "#475569",
            "FILE",
            r##"<path d="M23 24H41M23 30H37" stroke="#94A3B8" stroke-width="2.2" stroke-linecap="round"/>"##,
        ),
        RichIconKey::BrokenSymlink => doc_svg(
            "#F87171",
            "#B91C1C",
            "LINK",
            r##"<path d="M32 21L41 36H23L32 21Z" stroke="#FECACA" stroke-width="2" stroke-linejoin="round"/><path d="M32 27V31" stroke="#FECACA" stroke-width="2.2" stroke-linecap="round"/>"##,
        ),
        RichIconKey::SpecialDevice => doc_svg(
            "#94A3B8",
            "#475569",
            "DEV",
            r##"<circle cx="32" cy="29" r="6.5" stroke="#CBD5E1" stroke-width="2.2"/>"##,
        ),
    }
}

fn classify_rich_icon(entry: &FileEntry) -> RichIconKey {
    if entry.is_broken_symlink {
        return RichIconKey::BrokenSymlink;
    }
    if entry.is_dir {
        return match entry.name.as_str() {
            "Desktop" => RichIconKey::FolderDesktop,
            "Documents" => RichIconKey::FolderDocuments,
            "Downloads" => RichIconKey::FolderDownloads,
            "Music" => RichIconKey::FolderMusic,
            "Pictures" => RichIconKey::FolderPictures,
            "Videos" => RichIconKey::FolderVideos,
            "Projects" | "src" | ".git" | "SO" => RichIconKey::FolderProjects,
            _ => RichIconKey::FolderDefault,
        };
    }

    let ext = entry
        .path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "deb" | "rpm" | "apk" | "appimage" | "iso") {
        return RichIconKey::FilePackage;
    }

    match entry.category {
        EntryCategory::Directory => RichIconKey::FolderDefault,
        EntryCategory::BrokenSymlink => RichIconKey::BrokenSymlink,
        EntryCategory::SpecialDevice => RichIconKey::SpecialDevice,
        EntryCategory::Pdf => RichIconKey::FilePdf,
        EntryCategory::Archive => RichIconKey::FileArchive,
        EntryCategory::Image => RichIconKey::FileImage,
        EntryCategory::Video => RichIconKey::FileVideo,
        EntryCategory::Audio => RichIconKey::FileAudio,
        EntryCategory::Executable => RichIconKey::FileExecutable,
        EntryCategory::TextCode => match ext.as_str() {
            "rs" => RichIconKey::FileCodeRust,
            "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "csv" => RichIconKey::FileCodeData,
            "py" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "sh" | "bash" | "zsh" | "c" | "h"
            | "cpp" | "hpp" | "go" | "java" | "html" | "htm" | "css" => RichIconKey::FileCodeScript,
            _ => RichIconKey::FileText,
        },
        EntryCategory::RegularFile => RichIconKey::FileGeneric,
    }
}

fn load_rich_icon_texture(key: RichIconKey) -> Option<gdk::Texture> {
    RICH_ICON_CACHE.with(|cache| {
        if let Some(tex) = cache.borrow().get(&key) {
            return Some(tex.clone());
        }
        let svg = build_rich_svg(key);
        let bytes = glib::Bytes::from_owned(svg.into_bytes());
        let tex = gdk::Texture::from_bytes(&bytes).ok()?;
        cache.borrow_mut().insert(key, tex.clone());
        Some(tex)
    })
}

pub fn make_rich_icon_image(entry: &FileEntry, pixel_size: i32) -> Image {
    let img = Image::new();
    apply_rich_icon_to_image(&img, entry, pixel_size);
    img
}

pub fn apply_rich_icon_to_image(img: &Image, entry: &FileEntry, pixel_size: i32) {
    img.set_pixel_size(pixel_size);
    let key = classify_rich_icon(entry);
    if let Some(tex) = load_rich_icon_texture(key) {
        img.set_paintable(Some(&tex));
        return;
    }
    if entry.is_broken_symlink {
        img.set_icon_name(Some("dialog-warning"));
    } else if entry.is_dir {
        img.set_icon_name(Some("folder"));
    } else {
        img.set_icon_name(Some("text-x-generic"));
    }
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
