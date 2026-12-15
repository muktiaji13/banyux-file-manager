// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Virtualized GTK4 file browsing pane supporting:
// - Icon Grid (`GridView` with full-color themed icons, Image/PDF/Video lazy thumbnails,
//   and Dolphin-style type + folder item-count / byte-size captions)
// - Details List (`ColumnView` with full-color icons, folder item counts, and permissions)
// - Compact List (`GridView` multi-column horizontal layout)

use crate::dnd_clipboard::{
    build_drag_content_provider, clipboard_has_image, extract_paths_from_drop_value,
    filter_valid_drop_sources, supported_drop_types,
};
use crate::item_object::FileEntryObject;
use crate::panels::apply_rich_icon_to_image;
use files_core::archive::detect_archive_format;
use files_core::config::{ClickActivation, CustomActionSpec, SortKey, SortOrder, ViewMode};
use files_core::fs_listing::{format_bytes, format_timestamp_local, EntryCategory, FileEntry};
use files_core::navigation::VirtualLocation;
use files_core::ops::FileTemplateKind;
use files_core::FileManagerCore;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib::{self, WeakRef};
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, ColumnView, ColumnViewColumn, ColumnViewSorter, CustomSorter,
    DragSource, DropTarget, Entry, EventControllerKey, EventControllerScroll,
    EventControllerScrollFlags, GestureClick, GridView, IconLookupFlags, IconTheme, Image, Label,
    ListItem, MultiSelection, Orientation, Picture, PolicyType, Popover, PropagationPhase,
    ScrolledWindow, Separator, SignalListItemFactory, SortType, Stack, TextDirection, Widget,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[derive(Clone)]
pub enum PaneContextAction {
    Open(FileEntry),
    OpenWith(FileEntry),
    OpenInNewTab(VirtualLocation),
    OpenInSplitPane(VirtualLocation),
    OpenInTerminal(PathBuf),
    RevealInParent(PathBuf),
    BookmarkFolder(PathBuf),
    NewFolder,
    NewEmptyFile,
    NewFromTemplate(FileTemplateKind),
    Cut(Vec<PathBuf>),
    Copy(Vec<PathBuf>),
    PasteInto(PathBuf),
    PasteClipboardImage(PathBuf),
    Rename(FileEntry),
    BulkRename(Vec<PathBuf>),
    Duplicate(PathBuf),
    CreateSymlink(FileEntry),
    ToggleExecutable(PathBuf, bool),
    RunExecutableInTerminal(PathBuf),
    Compress(Vec<PathBuf>),
    ExtractHere(PathBuf),
    ExtractTo(PathBuf),
    MoveToTrash(Vec<PathBuf>),
    DeletePermanently(Vec<PathBuf>),
    RestoreTrash(Vec<FileEntry>),
    EmptyTrash,
    CopyPaths(Vec<PathBuf>),
    CopyUris(Vec<PathBuf>),
    CustomAction(CustomActionSpec, Vec<PathBuf>),
    VerifyChecksums(PathBuf),
    Properties(PathBuf),
    SelectAll,
    Reload,
}

type ThumbTarget = (WeakRef<Picture>, WeakRef<Image>);

#[derive(Clone)]
pub struct FilePaneView {
    pub root: GtkBox,
    pane_header: GtkBox,
    pane_title_lbl: Label,
    trash_banner: GtkBox,
    network_banner: GtkBox,
    search_banner: GtkBox,
    search_banner_lbl: Label,
    filter_bar: GtkBox,
    filter_entry: Entry,
    filter_count_lbl: Label,
    notice_bar: GtkBox,
    notice_lbl: Label,
    base_notice: Rc<RefCell<Option<String>>>,
    view_stack: Stack,
    details_view: ColumnView,
    icons_view: GridView,
    compact_view: GridView,
    store: gio::ListStore,
    unfiltered_entries: Rc<RefCell<Vec<FileEntry>>>,
    selection: MultiSelection,
    current_location: Rc<RefCell<VirtualLocation>>,
    is_search_mode: Rc<Cell<bool>>,
    icon_size_px: Rc<Cell<u32>>,
    active_context_popover: Rc<RefCell<Option<Popover>>>,
    thumb_targets: Rc<RefCell<Vec<ThumbTarget>>>,
    right_click_hit_item: Rc<Cell<bool>>,
}

pub struct PaneCallbacks {
    pub on_focus: Rc<dyn Fn()>,
    pub on_activate_entry: Rc<dyn Fn(FileEntry)>,
    pub on_selection_changed: Rc<dyn Fn(Vec<FileEntry>)>,
    pub on_context_action: Rc<dyn Fn(PaneContextAction)>,
    pub on_close_split: Rc<dyn Fn()>,
    pub on_exit_search: Rc<dyn Fn()>,
    pub on_connect_remote: Rc<dyn Fn()>,
    pub on_drop_paths: Rc<dyn Fn(Vec<PathBuf>, PathBuf, bool)>,
    pub on_sort_changed: Rc<dyn Fn(SortKey, SortOrder)>,
    pub on_zoom_delta: Rc<dyn Fn(i32)>,
    pub has_clipboard_items: Rc<dyn Fn() -> bool>,
}

impl FilePaneView {
    pub fn new(core: FileManagerCore, initial_loc: VirtualLocation, cb: Rc<PaneCallbacks>) -> Self {
        let cfg = core.config();
        let store = gio::ListStore::new::<FileEntryObject>();
        let selection = MultiSelection::new(Some(store.clone()));

        let root = GtkBox::new(Orientation::Vertical, 0);
        root.add_css_class("bx-pane-frame");
        root.set_hexpand(true);
        root.set_hexpand_set(true);
        root.set_vexpand(true);

        // Split-view pane header (shown only when split view is active)
        let pane_header = GtkBox::new(Orientation::Horizontal, 8);
        pane_header.add_css_class("bx-pane-header");
        pane_header.set_visible(false);

        let pane_icon = Image::from_icon_name("folder");
        pane_icon.set_pixel_size(16);
        pane_header.append(&pane_icon);

        let pane_title_lbl = Label::new(Some(&initial_loc.display_uri()));
        pane_title_lbl.set_xalign(0.0);
        pane_title_lbl.set_hexpand(true);
        pane_title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        pane_header.append(&pane_title_lbl);

        let close_split_btn = Button::from_icon_name("window-close-symbolic");
        close_split_btn.set_tooltip_text(Some("Close Split View (F3)"));
        {
            let cb_close = cb.clone();
            close_split_btn.connect_clicked(move |_| (cb_close.on_close_split)());
        }
        pane_header.append(&close_split_btn);
        root.append(&pane_header);

        // Trash action banner
        let trash_banner = GtkBox::new(Orientation::Horizontal, 8);
        trash_banner.add_css_class("bx-trash-banner");
        trash_banner.set_visible(false);
        let trash_lbl = Label::new(Some(
            "Trash - Restore items to their original folders or empty Trash permanently.",
        ));
        trash_lbl.set_xalign(0.0);
        trash_lbl.set_hexpand(true);
        trash_lbl.set_wrap(true);
        trash_banner.append(&trash_lbl);

        let restore_btn = Button::with_label("Restore Selected");
        restore_btn.add_css_class("bx-primary-btn");
        let empty_trash_btn = Button::with_label("Empty Trash");
        empty_trash_btn.add_css_class("bx-danger-btn");
        trash_banner.append(&restore_btn);
        trash_banner.append(&empty_trash_btn);
        root.append(&trash_banner);

        // Remote Network GVFS banner
        let network_banner = GtkBox::new(Orientation::Horizontal, 8);
        network_banner.add_css_class("bx-trash-banner");
        network_banner.set_visible(false);
        let net_lbl = Label::new(Some(
            "Remote Network (GVFS) - Browse mounted shares or connect to SFTP, SMB, FTP, or WebDAV servers.",
        ));
        net_lbl.set_xalign(0.0);
        net_lbl.set_hexpand(true);
        net_lbl.set_wrap(true);
        let connect_net_btn = Button::with_label("Connect to Server...");
        connect_net_btn.add_css_class("bx-primary-btn");
        {
            let cb_net = cb.clone();
            connect_net_btn.connect_clicked(move |_| (cb_net.on_connect_remote)());
        }
        network_banner.append(&net_lbl);
        network_banner.append(&connect_net_btn);
        root.append(&network_banner);

        // Search results banner
        let search_banner = GtkBox::new(Orientation::Horizontal, 8);
        search_banner.add_css_class("bx-trash-banner");
        search_banner.set_visible(false);
        let search_banner_lbl = Label::new(Some("Search results"));
        search_banner_lbl.set_xalign(0.0);
        search_banner_lbl.set_hexpand(true);
        search_banner.append(&search_banner_lbl);

        let reveal_btn = Button::with_label("Reveal in Folder");
        let exit_search_btn = Button::with_label("Exit Search");
        search_banner.append(&reveal_btn);
        search_banner.append(&exit_search_btn);
        root.append(&search_banner);

        // Notice bar for permission errors or empty folders
        let notice_bar = GtkBox::new(Orientation::Horizontal, 8);
        notice_bar.add_css_class("bx-pane-header");
        notice_bar.set_visible(false);
        let notice_lbl = Label::new(None);
        notice_lbl.set_xalign(0.0);
        notice_lbl.set_wrap(true);
        notice_lbl.set_hexpand(true);
        notice_bar.append(&notice_lbl);
        root.append(&notice_bar);

        // Live Quick Filter Bar (Ctrl+I or '/')
        let filter_bar = GtkBox::new(Orientation::Horizontal, 6);
        filter_bar.add_css_class("bx-quick-filter-bar");
        filter_bar.set_visible(false);
        let filter_icon = Image::from_icon_name("edit-find-symbolic");
        filter_icon.set_pixel_size(14);
        let filter_entry = Entry::new();
        filter_entry.set_hexpand(true);
        filter_entry.set_placeholder_text(Some(
            "Quick filter current folder (type name or type, Esc to clear)...",
        ));
        let filter_count_lbl = Label::new(None);
        filter_count_lbl.add_css_class("bx-muted");
        let filter_close_btn = Button::from_icon_name("window-close-symbolic");
        filter_close_btn.add_css_class("bx-tab-btn");
        filter_close_btn.set_tooltip_text(Some("Clear Quick Filter (Esc)"));
        filter_bar.append(&filter_icon);
        filter_bar.append(&filter_entry);
        filter_bar.append(&filter_count_lbl);
        filter_bar.append(&filter_close_btn);
        root.append(&filter_bar);

        let current_location = Rc::new(RefCell::new(initial_loc));
        let weak_loc = Rc::downgrade(&current_location);
        let unfiltered_entries = Rc::new(RefCell::new(Vec::new()));
        let base_notice = Rc::new(RefCell::new(None));
        let icon_size_px = Rc::new(Cell::new(cfg.icon_size_px));
        let right_click_hit_item = Rc::new(Cell::new(false));
        let (thumb_tx, thumb_rx_raw) = mpsc::channel::<(PathBuf, PathBuf)>();
        let thumb_rx = Rc::new(RefCell::new(thumb_rx_raw));
        let thumb_targets: Rc<RefCell<Vec<ThumbTarget>>> = Rc::new(RefCell::new(Vec::new()));
        let thumb_workers = Arc::new(AtomicUsize::new(0));
        let thumb_timer_running = Rc::new(Cell::new(false));

        // 1. Virtualized Details ColumnView
        let details_view = build_details_column_view(
            &selection,
            &store,
            cfg.click_activation,
            right_click_hit_item.clone(),
            cb.on_sort_changed.clone(),
            cb.on_drop_paths.clone(),
            weak_loc.clone(),
        );
        let details_scroll = ScrolledWindow::new();
        details_scroll.set_hexpand(true);
        details_scroll.set_vexpand(true);
        details_scroll.set_policy(PolicyType::Automatic, PolicyType::Automatic);
        details_scroll.set_child(Some(&details_view));

        // 2. Virtualized Dolphin-style Icon GridView
        let icons_view = build_icons_grid_view(
            &selection,
            &store,
            cfg.click_activation,
            icon_size_px.clone(),
            right_click_hit_item.clone(),
            core.clone(),
            thumb_tx,
            thumb_rx,
            thumb_targets.clone(),
            thumb_workers,
            thumb_timer_running,
            cb.on_drop_paths.clone(),
            weak_loc.clone(),
        );
        let icons_scroll = ScrolledWindow::new();
        icons_scroll.set_hexpand(true);
        icons_scroll.set_vexpand(true);
        icons_scroll.set_propagate_natural_width(false);
        icons_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        icons_scroll.set_child(Some(&icons_view));

        // 3. Virtualized Compact GridView
        let compact_view = build_compact_grid_view(
            &selection,
            &store,
            cfg.click_activation,
            right_click_hit_item.clone(),
            cb.on_drop_paths.clone(),
            weak_loc,
        );
        let compact_scroll = ScrolledWindow::new();
        compact_scroll.set_hexpand(true);
        compact_scroll.set_vexpand(true);
        compact_scroll.set_policy(PolicyType::Automatic, PolicyType::Automatic);
        compact_scroll.set_child(Some(&compact_view));

        let view_stack = Stack::new();
        view_stack.set_hhomogeneous(false);
        view_stack.set_vhomogeneous(false);
        view_stack.set_hexpand(true);
        view_stack.set_vexpand(true);
        view_stack.add_named(&icons_scroll, Some("icons"));
        view_stack.add_named(&compact_scroll, Some("compact"));
        view_stack.add_named(&details_scroll, Some("details"));
        root.append(&view_stack);

        let pane = Self {
            root,
            pane_header,
            pane_title_lbl,
            trash_banner,
            network_banner,
            search_banner,
            search_banner_lbl,
            filter_bar,
            filter_entry,
            filter_count_lbl,
            notice_bar,
            notice_lbl,
            base_notice,
            view_stack,
            details_view,
            icons_view,
            compact_view,
            store,
            unfiltered_entries,
            selection,
            current_location,
            is_search_mode: Rc::new(Cell::new(false)),
            icon_size_px,
            active_context_popover: Rc::new(RefCell::new(None)),
            thumb_targets,
            right_click_hit_item,
        };

        pane.set_view_mode(cfg.default_view_mode);
        pane.wire_signals(
            &core,
            &cb,
            &restore_btn,
            &empty_trash_btn,
            &reveal_btn,
            &exit_search_btn,
            &filter_close_btn,
        );
        pane
    }

    fn wire_signals(
        &self,
        core: &FileManagerCore,
        cb: &Rc<PaneCallbacks>,
        restore_btn: &Button,
        empty_trash_btn: &Button,
        reveal_btn: &Button,
        exit_search_btn: &Button,
        filter_close_btn: &Button,
    ) {
        let focus_click = GestureClick::builder().button(0).build();
        {
            let cb_focus = cb.clone();
            focus_click.connect_pressed(move |_, _, _, _| {
                (cb_focus.on_focus)();
            });
        }
        self.root.add_controller(focus_click);

        for_each_activate(
            &self.details_view,
            &self.icons_view,
            &self.compact_view,
            &self.store,
            cb.clone(),
        );

        {
            let p_sel = self.clone();
            let cb_sel = cb.clone();
            self.selection.connect_selection_changed(move |_, _, _| {
                (cb_sel.on_selection_changed)(p_sel.selected_entries());
            });
        }

        {
            let p_tr = self.clone();
            let cb_tr = cb.clone();
            restore_btn.connect_clicked(move |_| {
                let items = p_tr.selected_entries();
                if !items.is_empty() {
                    (cb_tr.on_context_action)(PaneContextAction::RestoreTrash(items));
                }
            });
        }
        {
            let cb_em = cb.clone();
            empty_trash_btn.connect_clicked(move |_| {
                (cb_em.on_context_action)(PaneContextAction::EmptyTrash);
            });
        }

        {
            let p_rv = self.clone();
            let cb_rv = cb.clone();
            reveal_btn.connect_clicked(move |_| {
                if let Some(first) = p_rv.selected_entries().into_iter().next() {
                    (cb_rv.on_context_action)(PaneContextAction::RevealInParent(first.path));
                }
            });
        }
        {
            let cb_ex = cb.clone();
            exit_search_btn.connect_clicked(move |_| {
                (cb_ex.on_exit_search)();
            });
        }

        let right_click_reset = GestureClick::builder()
            .button(3)
            .propagation_phase(PropagationPhase::Capture)
            .build();
        {
            let hit_flag = self.right_click_hit_item.clone();
            right_click_reset.connect_pressed(move |_, _, _, _| {
                hit_flag.set(false);
            });
        }
        self.view_stack.add_controller(right_click_reset);

        let right_click = GestureClick::builder()
            .button(3)
            .propagation_phase(PropagationPhase::Bubble)
            .build();
        {
            let p_ctx = self.clone();
            let c_ctx = core.clone();
            let cb_ctx = cb.clone();
            let hit_flag = self.right_click_hit_item.clone();
            right_click.connect_pressed(move |gesture, _, x, y| {
                if !hit_flag.get() {
                    p_ctx.clear_selection();
                }
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                (cb_ctx.on_focus)();
                p_ctx.open_context_menu(&c_ctx, &cb_ctx, x, y);
            });
        }
        self.view_stack.add_controller(right_click);

        let drop_target = DropTarget::new(
            glib::Type::INVALID,
            gdk::DragAction::COPY | gdk::DragAction::MOVE,
        );
        drop_target.set_types(&supported_drop_types());
        {
            let p_drop = self.clone();
            let cb_drop = cb.clone();
            drop_target.connect_drop(move |target, val, _, _| {
                let Some(dest_dir) = p_drop
                    .current_location
                    .borrow()
                    .as_filesystem_path()
                    .map(Path::to_path_buf)
                else {
                    return false;
                };
                let parsed = extract_paths_from_drop_value(val);
                if parsed.is_empty() {
                    return false;
                }
                let is_move = target
                    .current_drop()
                    .map(|d| {
                        d.actions().contains(gdk::DragAction::MOVE)
                            && !d.actions().contains(gdk::DragAction::COPY)
                    })
                    .unwrap_or(false);
                let valid = filter_valid_drop_sources(parsed, &dest_dir, is_move);
                if valid.is_empty() {
                    return false;
                }
                (cb_drop.on_drop_paths)(valid, dest_dir, is_move);
                true
            });
        }
        self.view_stack.add_controller(drop_target);

        let zoom_scroll = EventControllerScroll::builder()
            .flags(EventControllerScrollFlags::VERTICAL)
            .propagation_phase(PropagationPhase::Capture)
            .build();
        {
            let cb_zoom = cb.clone();
            zoom_scroll.connect_scroll(move |ctrl, _, dy| {
                if ctrl
                    .current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK)
                {
                    if dy < 0.0 {
                        (cb_zoom.on_zoom_delta)(8);
                    } else if dy > 0.0 {
                        (cb_zoom.on_zoom_delta)(-8);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        self.view_stack.add_controller(zoom_scroll);

        {
            let p_flt = self.clone();
            self.filter_entry.connect_changed(move |_| {
                p_flt.apply_quick_filter_in_memory();
            });
        }
        {
            let p_cls = self.clone();
            filter_close_btn.connect_clicked(move |_| {
                p_cls.clear_quick_filter();
            });
        }
        {
            let p_esc = self.clone();
            let key_ctrl = EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    p_esc.clear_quick_filter();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            self.filter_entry.add_controller(key_ctrl);
        }
    }

    pub fn set_active_visual(&self, active: bool, split_visible: bool) {
        self.pane_header.set_visible(split_visible);
        if split_visible {
            self.root.add_css_class("split-mode");
            if active {
                self.root.add_css_class("active-pane");
            } else {
                self.root.remove_css_class("active-pane");
            }
        } else {
            self.root.remove_css_class("split-mode");
            self.root.remove_css_class("active-pane");
        }
    }

    pub fn set_view_mode(&self, mode: ViewMode) {
        let name = match mode {
            ViewMode::Details => "details",
            ViewMode::Icons => "icons",
            ViewMode::Compact => "compact",
        };
        self.view_stack.set_visible_child_name(name);
    }

    pub fn apply_preferences(&self, click_mode: ClickActivation, icon_px: u32) {
        let single = click_mode == ClickActivation::SingleClick;
        self.details_view.set_single_click_activate(single);
        self.icons_view.set_single_click_activate(single);
        self.compact_view.set_single_click_activate(single);
        self.icon_size_px.set(icon_px.clamp(24, 128));
    }

    pub fn set_entries(
        &self,
        loc: &VirtualLocation,
        entries: &[FileEntry],
        notice: Option<&str>,
        search_summary: Option<&str>,
    ) {
        *self.current_location.borrow_mut() = loc.clone();
        self.pane_title_lbl.set_text(&loc.display_uri());
        self.thumb_targets.borrow_mut().clear();

        let is_search = search_summary.is_some();
        self.is_search_mode.set(is_search);
        self.trash_banner
            .set_visible(!is_search && matches!(loc, VirtualLocation::Trash));
        self.network_banner
            .set_visible(!is_search && matches!(loc, VirtualLocation::Network));

        if let Some(summary) = search_summary {
            self.search_banner_lbl.set_text(summary);
            self.search_banner.set_visible(true);
        } else {
            self.search_banner.set_visible(false);
        }

        *self.base_notice.borrow_mut() = notice.map(str::to_string);
        *self.unfiltered_entries.borrow_mut() = entries.to_vec();
        self.apply_quick_filter_in_memory();
    }

    pub fn toggle_quick_filter(&self) {
        if self.filter_bar.is_visible() {
            self.clear_quick_filter();
        } else {
            self.open_quick_filter();
        }
    }

    pub fn open_quick_filter(&self) {
        self.filter_bar.set_visible(true);
        self.apply_quick_filter_in_memory();
        self.filter_entry.grab_focus();
    }

    pub fn set_quick_filter_text(&self, text: &str) {
        if text.is_empty() {
            self.clear_quick_filter();
        } else {
            self.filter_bar.set_visible(true);
            self.filter_entry.set_text(text);
        }
    }

    pub fn clear_quick_filter(&self) {
        let had_text = !self.filter_entry.text().is_empty();
        if had_text {
            self.filter_entry.set_text("");
        }
        self.filter_bar.set_visible(false);
        if !had_text {
            self.apply_quick_filter_in_memory();
        }
    }

    fn apply_quick_filter_in_memory(&self) {
        let all = self.unfiltered_entries.borrow();
        let needle = if self.filter_bar.is_visible() {
            self.filter_entry.text().trim().to_ascii_lowercase()
        } else {
            String::new()
        };

        let objects: Vec<FileEntryObject> = if needle.is_empty() {
            all.iter().cloned().map(FileEntryObject::new).collect()
        } else {
            all.iter()
                .filter(|e| {
                    e.name.to_ascii_lowercase().contains(&needle)
                        || e.category.type_label().to_ascii_lowercase().contains(&needle)
                })
                .cloned()
                .map(FileEntryObject::new)
                .collect()
        };

        let matched = objects.len();
        let total = all.len();
        let loc_is_network = matches!(*self.current_location.borrow(), VirtualLocation::Network);
        let notice = self.base_notice.borrow().clone();

        if let Some(msg) = notice {
            self.notice_lbl.set_text(&msg);
            self.notice_bar.set_visible(true);
        } else if matched == 0 && !loc_is_network {
            if !needle.is_empty() && total > 0 {
                self.notice_lbl.set_text("No items match quick filter");
            } else {
                self.notice_lbl.set_text("Folder is empty");
            }
            self.notice_bar.set_visible(true);
        } else {
            self.notice_bar.set_visible(false);
        }

        if self.filter_bar.is_visible() {
            if needle.is_empty() {
                self.filter_count_lbl.set_text(&format!("{total} items"));
            } else {
                self.filter_count_lbl
                    .set_text(&format!("{matched} / {total}"));
            }
        }

        self.store.remove_all();
        if !objects.is_empty() {
            self.store.extend_from_slice(&objects);
        }
    }

    pub fn entry_count(&self) -> u32 {
        self.store.n_items()
    }

    pub fn is_in_search_mode(&self) -> bool {
        self.is_search_mode.get()
    }

    pub fn folder_and_file_counts(&self) -> (usize, usize, u64) {
        let n = self.store.n_items();
        let mut folders = 0usize;
        let mut files = 0usize;
        let mut total_bytes = 0u64;
        for i in 0..n {
            if let Some(obj) = self.store.item(i).and_downcast::<FileEntryObject>() {
                let e = obj.entry();
                if e.is_dir {
                    folders += 1;
                } else {
                    files += 1;
                    total_bytes = total_bytes.saturating_add(e.size_bytes);
                }
            }
        }
        (folders, files, total_bytes)
    }

    pub fn selected_entries(&self) -> Vec<FileEntry> {
        let bitset = self.selection.selection();
        let n = bitset.size();
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let pos = bitset.nth(i as u32);
            if let Some(obj) = self.store.item(pos).and_downcast::<FileEntryObject>() {
                out.push(obj.entry());
            }
        }
        out
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries()
            .into_iter()
            .map(|e| e.path)
            .collect()
    }

    pub fn select_all(&self) {
        self.selection.select_all();
    }

    pub fn select_only_index(&self, index: u32) {
        if index < self.store.n_items() {
            self.selection.select_item(index, true);
        }
    }

    pub fn clear_selection(&self) {
        self.selection.unselect_all();
    }

    pub fn invert_selection(&self) {
        let total = self.store.n_items();
        for pos in 0..total {
            if self.selection.is_selected(pos) {
                self.selection.unselect_item(pos);
            } else {
                self.selection.select_item(pos, false);
            }
        }
    }

    pub fn cleanup_popovers(&self) {
        if let Some(prev) = self.active_context_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
    }

    fn open_context_menu(&self, core: &FileManagerCore, cb: &Rc<PaneCallbacks>, x: f64, y: f64) {
        if let Some(prev) = self.active_context_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }

        let pop = Popover::new();
        pop.set_parent(&self.view_stack);
        pop.set_has_arrow(false);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

        let menu_box = GtkBox::new(Orientation::Vertical, 2);
        menu_box.set_margin_top(6);
        menu_box.set_margin_bottom(6);
        menu_box.set_margin_start(6);
        menu_box.set_margin_end(6);
        menu_box.set_width_request(224);

        let loc = self.current_location.borrow().clone();
        let selected = self.selected_entries();
        let selected_paths: Vec<PathBuf> = selected.iter().map(|e| e.path.clone()).collect();
        let pop_ref = pop.clone();

        let add_item = |label: &str, action: PaneContextAction, danger: bool| {
            let btn = Button::with_label(label);
            btn.add_css_class("bx-place-row");
            if danger {
                btn.add_css_class("bx-danger-btn");
            }
            if let Some(lbl) = btn.child().and_downcast::<Label>() {
                lbl.set_xalign(0.0);
            }
            let cb_a = cb.clone();
            let p_close = pop_ref.clone();
            btn.connect_clicked(move |_| {
                p_close.popdown();
                (cb_a.on_context_action)(action.clone());
            });
            menu_box.append(&btn);
        };

        let add_sep = |b: &GtkBox| {
            b.append(&Separator::new(Orientation::Horizontal));
        };

        if matches!(loc, VirtualLocation::Trash) {
            if !selected.is_empty() {
                add_item(
                    "Restore Selected",
                    PaneContextAction::RestoreTrash(selected.clone()),
                    false,
                );
                add_item(
                    "Delete Permanently...",
                    PaneContextAction::DeletePermanently(selected_paths.clone()),
                    true,
                );
                if selected.len() == 1 {
                    add_item(
                        "Properties",
                        PaneContextAction::Properties(selected[0].path.clone()),
                        false,
                    );
                }
                add_sep(&menu_box);
            }
            add_item("Empty Trash...", PaneContextAction::EmptyTrash, true);
            add_item("Select All", PaneContextAction::SelectAll, false);
        } else if selected.is_empty() {
            if let Some(cur_dir) = loc.as_filesystem_path().map(Path::to_path_buf) {
                add_item("New Folder...", PaneContextAction::NewFolder, false);
                add_item("New Empty File...", PaneContextAction::NewEmptyFile, false);
                add_item(
                    "New Shell Script (.sh)...",
                    PaneContextAction::NewFromTemplate(FileTemplateKind::ShellScript),
                    false,
                );
                add_item(
                    "New Python Script (.py)...",
                    PaneContextAction::NewFromTemplate(FileTemplateKind::PythonScript),
                    false,
                );
                add_item(
                    "New Markdown (.md)...",
                    PaneContextAction::NewFromTemplate(FileTemplateKind::Markdown),
                    false,
                );
                if (cb.has_clipboard_items)() {
                    add_item(
                        "Paste",
                        PaneContextAction::PasteInto(cur_dir.clone()),
                        false,
                    );
                }
                if clipboard_has_image() {
                    add_item(
                        "Paste Clipboard Image (.png)",
                        PaneContextAction::PasteClipboardImage(cur_dir.clone()),
                        false,
                    );
                }
                add_sep(&menu_box);
                add_item(
                    "Open in New Tab",
                    PaneContextAction::OpenInNewTab(VirtualLocation::Filesystem(cur_dir.clone())),
                    false,
                );
                add_item(
                    "Open in Split Pane",
                    PaneContextAction::OpenInSplitPane(VirtualLocation::Filesystem(
                        cur_dir.clone(),
                    )),
                    false,
                );
                add_item(
                    "Open in Terminal",
                    PaneContextAction::OpenInTerminal(cur_dir.clone()),
                    false,
                );
                add_item(
                    "Bookmark This Folder",
                    PaneContextAction::BookmarkFolder(cur_dir.clone()),
                    false,
                );
                add_item(
                    "Copy Folder Path",
                    PaneContextAction::CopyPaths(vec![cur_dir.clone()]),
                    false,
                );
                add_sep(&menu_box);
                add_item("Select All", PaneContextAction::SelectAll, false);
                add_item("Reload", PaneContextAction::Reload, false);
                add_item(
                    "Folder Properties",
                    PaneContextAction::Properties(cur_dir),
                    false,
                );
            } else {
                add_item("Reload", PaneContextAction::Reload, false);
            }
        } else if selected.len() == 1 {
            let item = &selected[0];
            add_item("Open", PaneContextAction::Open(item.clone()), false);
            if item.is_dir {
                let dir_loc = VirtualLocation::Filesystem(item.path.clone());
                add_item(
                    "Open in New Tab",
                    PaneContextAction::OpenInNewTab(dir_loc.clone()),
                    false,
                );
                add_item(
                    "Open in Split Pane",
                    PaneContextAction::OpenInSplitPane(dir_loc),
                    false,
                );
                add_item(
                    "Open in Terminal",
                    PaneContextAction::OpenInTerminal(item.path.clone()),
                    false,
                );
                add_item(
                    "Bookmark Folder",
                    PaneContextAction::BookmarkFolder(item.path.clone()),
                    false,
                );
            } else {
                add_item(
                    "Open With...",
                    PaneContextAction::OpenWith(item.clone()),
                    false,
                );
                let is_exec = (item.mode_raw & 0o111) != 0 && !item.is_symlink;
                let lower_name = item.name.to_ascii_lowercase();
                let script_like = lower_name.ends_with(".sh")
                    || lower_name.ends_with(".py")
                    || lower_name.ends_with(".appimage")
                    || lower_name.ends_with(".mkti")
                    || lower_name.ends_with(".run");
                if is_exec {
                    add_item(
                        "Run in Terminal",
                        PaneContextAction::RunExecutableInTerminal(item.path.clone()),
                        false,
                    );
                }
                if !item.is_symlink && (is_exec || script_like) {
                    let lbl = if is_exec {
                        "Remove Executable (-x)"
                    } else {
                        "Make Executable (+x)"
                    };
                    add_item(
                        lbl,
                        PaneContextAction::ToggleExecutable(item.path.clone(), !is_exec),
                        false,
                    );
                }
            }
            if self.is_search_mode.get()
                || matches!(loc, VirtualLocation::RecentFiles | VirtualLocation::Recent)
            {
                add_item(
                    "Reveal in Parent Folder",
                    PaneContextAction::RevealInParent(item.path.clone()),
                    false,
                );
            }

            add_sep(&menu_box);
            add_item(
                "Cut",
                PaneContextAction::Cut(vec![item.path.clone()]),
                false,
            );
            add_item(
                "Copy",
                PaneContextAction::Copy(vec![item.path.clone()]),
                false,
            );
            if item.is_dir && (cb.has_clipboard_items)() {
                add_item(
                    "Paste Into Folder",
                    PaneContextAction::PasteInto(item.path.clone()),
                    false,
                );
            }
            add_item("Rename...", PaneContextAction::Rename(item.clone()), false);
            add_item(
                "Duplicate",
                PaneContextAction::Duplicate(item.path.clone()),
                false,
            );
            add_item(
                "Create Symbolic Link...",
                PaneContextAction::CreateSymlink(item.clone()),
                false,
            );

            add_sep(&menu_box);
            add_item(
                "Compress to Archive...",
                PaneContextAction::Compress(vec![item.path.clone()]),
                false,
            );
            if !item.is_dir && detect_archive_format(&item.path).is_some() {
                add_item(
                    "Extract Here",
                    PaneContextAction::ExtractHere(item.path.clone()),
                    false,
                );
                add_item(
                    "Extract To...",
                    PaneContextAction::ExtractTo(item.path.clone()),
                    false,
                );
            }

            add_sep(&menu_box);
            add_item(
                "Copy Path",
                PaneContextAction::CopyPaths(vec![item.path.clone()]),
                false,
            );
            add_item(
                "Copy URI",
                PaneContextAction::CopyUris(vec![item.path.clone()]),
                false,
            );

            for spec in core.config().custom_actions {
                if (item.is_dir && spec.for_directories) || (!item.is_dir && spec.for_files) {
                    let lbl = spec.label.clone();
                    add_item(
                        &lbl,
                        PaneContextAction::CustomAction(spec, vec![item.path.clone()]),
                        false,
                    );
                }
            }

            add_sep(&menu_box);
            add_item(
                "Move to Trash",
                PaneContextAction::MoveToTrash(vec![item.path.clone()]),
                false,
            );
            add_item(
                "Delete Permanently...",
                PaneContextAction::DeletePermanently(vec![item.path.clone()]),
                true,
            );
            if !item.is_dir {
                add_item(
                    "Checksums (SHA-256 / MD5)...",
                    PaneContextAction::VerifyChecksums(item.path.clone()),
                    false,
                );
            }
            add_item(
                "Properties & Permissions",
                PaneContextAction::Properties(item.path.clone()),
                false,
            );
        } else {
            add_item(
                "Cut Selected",
                PaneContextAction::Cut(selected_paths.clone()),
                false,
            );
            add_item(
                "Copy Selected",
                PaneContextAction::Copy(selected_paths.clone()),
                false,
            );
            add_item(
                "Bulk Rename...",
                PaneContextAction::BulkRename(selected_paths.clone()),
                false,
            );
            add_item(
                "Compress Selected...",
                PaneContextAction::Compress(selected_paths.clone()),
                false,
            );
            add_item(
                "Copy Paths",
                PaneContextAction::CopyPaths(selected_paths.clone()),
                false,
            );
            add_item(
                "Copy URIs",
                PaneContextAction::CopyUris(selected_paths.clone()),
                false,
            );

            let any_dir = selected.iter().any(|e| e.is_dir);
            let any_file = selected.iter().any(|e| !e.is_dir);
            for spec in core.config().custom_actions {
                let multi_ok = spec.args.is_empty() || spec.args.iter().any(|a| a == "%F");
                if multi_ok && ((!any_dir || spec.for_directories) && (!any_file || spec.for_files))
                {
                    let lbl = spec.label.clone();
                    add_item(
                        &lbl,
                        PaneContextAction::CustomAction(spec, selected_paths.clone()),
                        false,
                    );
                }
            }

            add_sep(&menu_box);
            add_item(
                "Move Selected to Trash",
                PaneContextAction::MoveToTrash(selected_paths.clone()),
                false,
            );
            add_item(
                "Delete Permanently...",
                PaneContextAction::DeletePermanently(selected_paths),
                true,
            );
        }

        pop.set_child(Some(&menu_box));
        *self.active_context_popover.borrow_mut() = Some(pop.clone());
        pop.popup();
    }
}

fn for_each_activate(
    details: &ColumnView,
    icons: &GridView,
    compact: &GridView,
    store: &gio::ListStore,
    cb: Rc<PaneCallbacks>,
) {
    {
        let st = store.clone();
        let cb_d = cb.clone();
        details.connect_activate(move |_, pos| {
            if let Some(obj) = st.item(pos).and_downcast::<FileEntryObject>() {
                (cb_d.on_activate_entry)(obj.entry());
            }
        });
    }
    {
        let st = store.clone();
        let cb_i = cb.clone();
        icons.connect_activate(move |_, pos| {
            if let Some(obj) = st.item(pos).and_downcast::<FileEntryObject>() {
                (cb_i.on_activate_entry)(obj.entry());
            }
        });
    }
    {
        let st = store.clone();
        compact.connect_activate(move |_, pos| {
            if let Some(obj) = st.item(pos).and_downcast::<FileEntryObject>() {
                (cb.on_activate_entry)(obj.entry());
            }
        });
    }
}

fn format_folder_count_or_size(entry: &FileEntry) -> String {
    if entry.is_dir {
        match entry.folder_item_count {
            Some(1) => "1 item".to_string(),
            Some(n) => format!("{n} items"),
            None => "Folder".to_string(),
        }
    } else {
        format_bytes(entry.size_bytes)
    }
}

fn concise_card_type_label(entry: &FileEntry) -> String {
    if entry.is_dir {
        return "Folder".to_string();
    }
    if let Some(fmt) = detect_archive_format(&entry.path) {
        return match fmt {
            files_core::archive::ArchiveFormat::Zip => "Zip archive".to_string(),
            files_core::archive::ArchiveFormat::Tar => "Tar archive".to_string(),
            files_core::archive::ArchiveFormat::TarGz => "Tar.gz archive".to_string(),
            files_core::archive::ArchiveFormat::TarXz => "Tar.xz archive".to_string(),
            files_core::archive::ArchiveFormat::TarZst => "Tar.zst archive".to_string(),
            files_core::archive::ArchiveFormat::SevenZip => "7-Zip archive".to_string(),
        };
    }
    entry.category.type_label().to_string()
}

fn attach_item_pointer_controllers(
    widget: &impl IsA<Widget>,
    item: &ListItem,
    selection: &MultiSelection,
    store: &gio::ListStore,
    right_click_hit: &Rc<Cell<bool>>,
    attach_drag: bool,
) {
    let rc_capture = GestureClick::builder()
        .button(3)
        .propagation_phase(PropagationPhase::Capture)
        .build();
    {
        let weak_item = item.downgrade();
        let weak_sel = selection.downgrade();
        let hit_flag = right_click_hit.clone();
        rc_capture.connect_pressed(move |_, _, _, _| {
            hit_flag.set(true);
            let (Some(li), Some(sel)) = (weak_item.upgrade(), weak_sel.upgrade()) else {
                return;
            };
            let pos = li.position();
            if pos != gtk4::INVALID_LIST_POSITION && !sel.is_selected(pos) {
                sel.select_item(pos, true);
            }
        });
    }
    widget.as_ref().add_controller(rc_capture);

    if attach_drag {
        let drag_src = DragSource::builder()
            .actions(gdk::DragAction::COPY | gdk::DragAction::MOVE)
            .button(gdk::BUTTON_PRIMARY)
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        {
            let weak_item = item.downgrade();
            let weak_sel = selection.downgrade();
            let weak_store = store.downgrade();
            drag_src.connect_prepare(move |_, _, _| {
                let (Some(li), Some(sel), Some(st)) = (
                    weak_item.upgrade(),
                    weak_sel.upgrade(),
                    weak_store.upgrade(),
                ) else {
                    return None;
                };
                let pos = li.position();
                if pos != gtk4::INVALID_LIST_POSITION && !sel.is_selected(pos) {
                    sel.select_item(pos, true);
                }
                let bitset = sel.selection();
                let count = bitset.size();
                if count == 0 {
                    return None;
                }
                let mut paths = Vec::with_capacity(count as usize);
                for idx in 0..count {
                    let p_idx = bitset.nth(idx as u32);
                    if let Some(obj) = st.item(p_idx).and_downcast::<FileEntryObject>() {
                        paths.push(obj.entry().path);
                    }
                }
                build_drag_content_provider(&paths)
            });
        }
        {
            let weak_sel = selection.downgrade();
            let weak_store = store.downgrade();
            let weak_widget = widget.as_ref().downgrade();
            drag_src.connect_drag_begin(move |src, _| {
                let (Some(sel), Some(st)) = (weak_sel.upgrade(), weak_store.upgrade()) else {
                    return;
                };
                let bitset = sel.selection();
                let count = bitset.size();
                let icon_name = if count > 1 {
                    "emblem-documents"
                } else if count == 1 {
                    let p_idx = bitset.nth(0);
                    match st.item(p_idx).and_downcast::<FileEntryObject>() {
                        Some(obj) if obj.entry().is_dir => "folder",
                        _ => "text-x-generic",
                    }
                } else {
                    return;
                };
                let display_opt = weak_widget
                    .upgrade()
                    .map(|w| w.display())
                    .or_else(gdk::Display::default);
                if let Some(display) = display_opt {
                    let paintable = IconTheme::for_display(&display).lookup_icon(
                        icon_name,
                        &[],
                        36,
                        1,
                        TextDirection::None,
                        IconLookupFlags::empty(),
                    );
                    src.set_icon(Some(&paintable), 16, 16);
                }
            });
        }
        widget.as_ref().add_controller(drag_src);
    }
}

fn target_folder_for_list_item(
    item: &ListItem,
    weak_loc: &Weak<RefCell<VirtualLocation>>,
) -> Option<PathBuf> {
    if let Some(loc) = weak_loc.upgrade() {
        if matches!(*loc.borrow(), VirtualLocation::Trash) {
            return None;
        }
    }
    let obj = item.item().and_downcast::<FileEntryObject>()?;
    let entry = obj.entry();
    (entry.is_dir && !entry.is_broken_symlink).then_some(entry.path)
}

fn attach_folder_item_drop_target(
    widget: &impl IsA<Widget>,
    item: &ListItem,
    weak_loc: Weak<RefCell<VirtualLocation>>,
    on_drop_paths: Rc<dyn Fn(Vec<PathBuf>, PathBuf, bool)>,
) {
    let dt = DropTarget::new(
        glib::Type::INVALID,
        gdk::DragAction::COPY | gdk::DragAction::MOVE,
    );
    dt.set_types(&supported_drop_types());

    {
        let weak_item = item.downgrade();
        let wl = weak_loc.clone();
        dt.connect_accept(move |_, _| {
            weak_item
                .upgrade()
                .and_then(|li| target_folder_for_list_item(&li, &wl))
                .is_some()
        });
    }
    {
        let weak_item = item.downgrade();
        let wl = weak_loc.clone();
        let weak_w = widget.as_ref().downgrade();
        dt.connect_enter(move |target, _, _| {
            let is_dir = weak_item
                .upgrade()
                .and_then(|li| target_folder_for_list_item(&li, &wl))
                .is_some();
            if is_dir {
                if let Some(w) = weak_w.upgrade() {
                    w.add_css_class("bx-drop-hover");
                }
                if target
                    .current_drop()
                    .is_some_and(|d| d.actions().contains(gdk::DragAction::COPY))
                {
                    gdk::DragAction::COPY
                } else {
                    gdk::DragAction::MOVE
                }
            } else {
                gdk::DragAction::empty()
            }
        });
    }
    {
        let weak_w = widget.as_ref().downgrade();
        dt.connect_leave(move |_| {
            if let Some(w) = weak_w.upgrade() {
                w.remove_css_class("bx-drop-hover");
            }
        });
    }
    {
        let weak_item = item.downgrade();
        let wl = weak_loc;
        let weak_w = widget.as_ref().downgrade();
        dt.connect_drop(move |target, val, _, _| {
            if let Some(w) = weak_w.upgrade() {
                w.remove_css_class("bx-drop-hover");
            }
            let Some(dest_dir) = weak_item
                .upgrade()
                .and_then(|li| target_folder_for_list_item(&li, &wl))
            else {
                return false;
            };
            let parsed = extract_paths_from_drop_value(val);
            let is_move = target
                .current_drop()
                .map(|d| {
                    d.actions().contains(gdk::DragAction::MOVE)
                        && !d.actions().contains(gdk::DragAction::COPY)
                })
                .unwrap_or(false);
            let valid = filter_valid_drop_sources(parsed, &dest_dir, is_move);
            if valid.is_empty() {
                return false;
            }
            on_drop_paths(valid, dest_dir, is_move);
            true
        });
    }
    widget.as_ref().add_controller(dt);
}

#[allow(clippy::too_many_arguments)]
fn build_details_column_view(
    selection: &MultiSelection,
    store: &gio::ListStore,
    click_mode: ClickActivation,
    right_click_hit: Rc<Cell<bool>>,
    on_sort_changed: Rc<dyn Fn(SortKey, SortOrder)>,
    on_drop_paths: Rc<dyn Fn(Vec<PathBuf>, PathBuf, bool)>,
    weak_loc: Weak<RefCell<VirtualLocation>>,
) -> ColumnView {
    let cv = ColumnView::new(Some(selection.clone()));
    cv.set_show_row_separators(false);
    cv.set_show_column_separators(false);
    cv.set_enable_rubberband(true);
    cv.set_single_click_activate(click_mode == ClickActivation::SingleClick);

    // Column 1: Full-Color Icon + Name + Symlink Emblem
    let name_factory = SignalListItemFactory::new();
    {
        let sel_c = selection.clone();
        let st_c = store.clone();
        let hit_c = right_click_hit.clone();
        let drop_c = on_drop_paths.clone();
        let wl_c = weak_loc.clone();
        name_factory.connect_setup(move |_, obj| {
            let Some(item) = obj.downcast_ref::<ListItem>() else {
                return;
            };
            let row = GtkBox::new(Orientation::Horizontal, 8);
            row.set_margin_top(3);
            row.set_margin_bottom(3);
            row.set_margin_start(6);
            row.set_size_request(165, -1);
            let icon = Image::new();
            let lbl = Label::new(None);
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            let sym_badge = Image::from_icon_name("emblem-symbolic-link");
            sym_badge.set_pixel_size(12);
            sym_badge.set_visible(false);
            row.append(&icon);
            row.append(&lbl);
            row.append(&sym_badge);
            attach_item_pointer_controllers(&row, item, &sel_c, &st_c, &hit_c, true);
            attach_folder_item_drop_target(&row, item, wl_c.clone(), drop_c.clone());
            item.set_child(Some(&row));
        });
    }
    name_factory.connect_bind(|_, obj| {
        let Some(item) = obj.downcast_ref::<ListItem>() else {
            return;
        };
        let Some(entry_obj) = item.item().and_downcast::<FileEntryObject>() else {
            return;
        };
        let Some(row) = item.child().and_downcast::<GtkBox>() else {
            return;
        };
        let entry = entry_obj.entry();
        if let Some(icon) = row.first_child().and_downcast::<Image>() {
            apply_rich_icon_to_image(&icon, &entry, 20);
            if let Some(lbl) = icon.next_sibling().and_downcast::<Label>() {
                let display_name = if entry.is_broken_symlink {
                    format!("{} (broken link)", entry.name)
                } else {
                    entry.name.clone()
                };
                lbl.set_text(&display_name);
                row.set_tooltip_text(Some(&entry.path.to_string_lossy()));
                if let Some(sym) = lbl.next_sibling().and_downcast::<Image>() {
                    sym.set_visible(entry.is_symlink);
                }
            }
        }
    });
    let col_name = ColumnViewColumn::new(Some("Name"), Some(name_factory));
    col_name.set_expand(true);
    col_name.set_resizable(true);
    let sorter_name = CustomSorter::new(|_, _| gtk4::Ordering::Equal);
    col_name.set_sorter(Some(&sorter_name));
    cv.append_column(&col_name);

    // Column 2: Size / Folder Item Count
    let col_size = build_text_column(
        "Size",
        Align::End,
        true,
        selection,
        store,
        &right_click_hit,
        on_drop_paths.clone(),
        weak_loc.clone(),
        |e| format_folder_count_or_size(&e),
    );
    col_size.set_fixed_width(86);
    col_size.set_resizable(true);
    let sorter_size = CustomSorter::new(|_, _| gtk4::Ordering::Equal);
    col_size.set_sorter(Some(&sorter_size));
    cv.append_column(&col_size);

    // Column 3: Type
    let col_type = build_text_column(
        "Type",
        Align::Start,
        true,
        selection,
        store,
        &right_click_hit,
        on_drop_paths.clone(),
        weak_loc.clone(),
        |e| concise_card_type_label(&e),
    );
    col_type.set_fixed_width(106);
    col_type.set_resizable(true);
    let sorter_type = CustomSorter::new(|_, _| gtk4::Ordering::Equal);
    col_type.set_sorter(Some(&sorter_type));
    cv.append_column(&col_type);

    // Column 4: Modified
    let col_mod = build_text_column(
        "Modified",
        Align::Start,
        true,
        selection,
        store,
        &right_click_hit,
        on_drop_paths.clone(),
        weak_loc.clone(),
        |e| format_timestamp_local(e.modified_epoch),
    );
    col_mod.set_fixed_width(134);
    col_mod.set_resizable(true);
    let sorter_mod = CustomSorter::new(|_, _| gtk4::Ordering::Equal);
    col_mod.set_sorter(Some(&sorter_mod));
    cv.append_column(&col_mod);

    // Column 5: Permissions
    let col_perm = build_text_column(
        "Permissions",
        Align::Start,
        true,
        selection,
        store,
        &right_click_hit,
        on_drop_paths,
        weak_loc,
        |e| e.permissions_rwx,
    );
    col_perm.set_fixed_width(96);
    cv.append_column(&col_perm);

    if let Some(cv_sorter) = cv.sorter().and_downcast::<ColumnViewSorter>() {
        let c_name = col_name;
        let c_size = col_size;
        let c_type = col_type;
        let c_mod = col_mod;
        cv_sorter.connect_changed(move |sorter, _| {
            let Some(active_col) = sorter.primary_sort_column() else {
                return;
            };
            let key = if active_col == c_name {
                SortKey::Name
            } else if active_col == c_size {
                SortKey::Size
            } else if active_col == c_type {
                SortKey::Type
            } else if active_col == c_mod {
                SortKey::Modified
            } else {
                return;
            };
            let order = match sorter.primary_sort_order() {
                SortType::Descending => SortOrder::Descending,
                _ => SortOrder::Ascending,
            };
            on_sort_changed(key, order);
        });
    }

    cv
}

#[allow(clippy::too_many_arguments)]
fn build_text_column<F>(
    title: &str,
    align: Align,
    muted: bool,
    selection: &MultiSelection,
    store: &gio::ListStore,
    right_click_hit: &Rc<Cell<bool>>,
    on_drop_paths: Rc<dyn Fn(Vec<PathBuf>, PathBuf, bool)>,
    weak_loc: Weak<RefCell<VirtualLocation>>,
    extractor: F,
) -> ColumnViewColumn
where
    F: Fn(FileEntry) -> String + 'static,
{
    let factory = SignalListItemFactory::new();
    {
        let sel_c = selection.clone();
        let st_c = store.clone();
        let hit_c = right_click_hit.clone();
        let drop_c = on_drop_paths;
        let wl_c = weak_loc;
        factory.connect_setup(move |_, obj| {
            let Some(item) = obj.downcast_ref::<ListItem>() else {
                return;
            };
            let lbl = Label::new(None);
            lbl.set_halign(align);
            lbl.set_hexpand(true);
            lbl.set_margin_start(6);
            lbl.set_margin_end(6);
            if muted {
                lbl.add_css_class("bx-muted");
            }
            attach_item_pointer_controllers(&lbl, item, &sel_c, &st_c, &hit_c, true);
            attach_folder_item_drop_target(&lbl, item, wl_c.clone(), drop_c.clone());
            item.set_child(Some(&lbl));
        });
    }
    factory.connect_bind(move |_, obj| {
        let Some(item) = obj.downcast_ref::<ListItem>() else {
            return;
        };
        let Some(entry_obj) = item.item().and_downcast::<FileEntryObject>() else {
            return;
        };
        let Some(lbl) = item.child().and_downcast::<Label>() else {
            return;
        };
        lbl.set_text(&extractor(entry_obj.entry()));
    });
    ColumnViewColumn::new(Some(title), Some(factory))
}

#[allow(clippy::too_many_arguments)]
fn build_icons_grid_view(
    selection: &MultiSelection,
    store: &gio::ListStore,
    click_mode: ClickActivation,
    icon_size_px: Rc<Cell<u32>>,
    right_click_hit: Rc<Cell<bool>>,
    core: FileManagerCore,
    thumb_tx: mpsc::Sender<(PathBuf, PathBuf)>,
    thumb_rx: Rc<RefCell<mpsc::Receiver<(PathBuf, PathBuf)>>>,
    thumb_targets: Rc<RefCell<Vec<ThumbTarget>>>,
    thumb_workers: Arc<AtomicUsize>,
    thumb_timer_running: Rc<Cell<bool>>,
    on_drop_paths: Rc<dyn Fn(Vec<PathBuf>, PathBuf, bool)>,
    weak_loc: Weak<RefCell<VirtualLocation>>,
) -> GridView {
    let factory = SignalListItemFactory::new();
    {
        let sel_c = selection.clone();
        let st_c = store.clone();
        let hit_c = right_click_hit;
        let drop_c = on_drop_paths;
        let wl_c = weak_loc;
        factory.connect_setup(move |_, obj| {
            let Some(item) = obj.downcast_ref::<ListItem>() else {
                return;
            };
            let card = GtkBox::new(Orientation::Vertical, 3);
            card.add_css_class("bx-icon-card");
            card.set_halign(Align::Center);
            card.set_width_request(126);

            let img = Image::new();
            img.set_halign(Align::Center);
            img.set_margin_bottom(2);

            let pic = Picture::new();
            pic.set_can_shrink(true);
            pic.set_halign(Align::Center);
            pic.set_margin_bottom(2);
            pic.set_visible(false);

            let title_lbl = Label::new(None);
            title_lbl.add_css_class("bx-card-title");
            title_lbl.set_justify(gtk4::Justification::Center);
            title_lbl.set_wrap(true);
            title_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            title_lbl.set_lines(2);
            title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            title_lbl.set_max_width_chars(15);

            let sub_lbl = Label::new(None);
            sub_lbl.add_css_class("bx-card-sub");
            sub_lbl.set_justify(gtk4::Justification::Center);
            sub_lbl.set_lines(2);

            card.append(&img);
            card.append(&pic);
            card.append(&title_lbl);
            card.append(&sub_lbl);
            attach_item_pointer_controllers(&card, item, &sel_c, &st_c, &hit_c, true);
            attach_folder_item_drop_target(&card, item, wl_c.clone(), drop_c.clone());
            item.set_child(Some(&card));
        });
    }

    factory.connect_bind(move |_, obj| {
        let Some(item) = obj.downcast_ref::<ListItem>() else {
            return;
        };
        let Some(entry_obj) = item.item().and_downcast::<FileEntryObject>() else {
            return;
        };
        let Some(card) = item.child().and_downcast::<GtkBox>() else {
            return;
        };
        let entry = entry_obj.entry();
        let px = icon_size_px.get() as i32;
        card.set_width_request((px + 42).clamp(96, 176));

        let Some(img_w) = card.first_child() else {
            return;
        };
        let Some(pic_w) = img_w.next_sibling() else {
            return;
        };
        let Some(title_w) = pic_w.next_sibling() else {
            return;
        };
        let Some(sub_w) = title_w.next_sibling() else {
            return;
        };
        let (Some(img), Some(pic), Some(title_lbl), Some(sub_lbl)) = (
            img_w.downcast::<Image>().ok(),
            pic_w.downcast::<Picture>().ok(),
            title_w.downcast::<Label>().ok(),
            sub_w.downcast::<Label>().ok(),
        ) else {
            return;
        };

        apply_rich_icon_to_image(&img, &entry, px);
        img.set_visible(true);

        pic.set_size_request(px, px);
        pic.set_visible(false);
        let path_str = entry.path.to_string_lossy().into_owned();
        pic.set_tooltip_text(Some(&path_str));
        card.set_tooltip_text(Some(&path_str));

        title_lbl.set_text(&entry.name);
        let subtitle = format!(
            "{}\n{}",
            concise_card_type_label(&entry),
            format_folder_count_or_size(&entry)
        );
        sub_lbl.set_text(&subtitle);

        let cfg = core.config();
        let eligible_thumb = cfg.enable_thumbnails
            && !entry.is_special_file
            && !entry.is_broken_symlink
            && (entry.category == EntryCategory::Image
                || (cfg.enable_media_pdf_thumbnails
                    && matches!(entry.category, EntryCategory::Pdf | EntryCategory::Video)));

        if eligible_thumb {
            let weak_pic = pic.downgrade();
            let weak_img = img.downgrade();
            thumb_targets.borrow_mut().push((weak_pic, weak_img));

            if thumb_workers.load(Ordering::Relaxed) < 2 {
                thumb_workers.fetch_add(1, Ordering::SeqCst);
                let thumbs = core.thumbnails.clone();
                let src_path = entry.path.clone();
                let cat = entry.category;
                let max_src = cfg.max_thumbnail_source_mib;
                let max_cache = cfg.thumbnail_cache_limit_mib;
                let edge = (px as u32).max(96);
                let tx = thumb_tx.clone();
                let workers_done = thumb_workers.clone();

                std::thread::spawn(move || {
                    if let Ok(tp) = thumbs
                        .get_or_generate_for_category(&src_path, cat, edge, max_src, max_cache)
                    {
                        let _ = tx.send((src_path, tp));
                    }
                    workers_done.fetch_sub(1, Ordering::SeqCst);
                });

                ensure_thumb_drain_timer(
                    &thumb_rx,
                    &thumb_targets,
                    &thumb_workers,
                    &thumb_timer_running,
                );
            }
        }
    });

    let gv = GridView::new(Some(selection.clone()), Some(factory));
    gv.set_min_columns(2);
    gv.set_max_columns(14);
    gv.set_enable_rubberband(true);
    gv.set_single_click_activate(click_mode == ClickActivation::SingleClick);
    gv
}

fn ensure_thumb_drain_timer(
    rx: &Rc<RefCell<mpsc::Receiver<(PathBuf, PathBuf)>>>,
    targets: &Rc<RefCell<Vec<ThumbTarget>>>,
    workers: &Arc<AtomicUsize>,
    running: &Rc<Cell<bool>>,
) {
    if running.get() {
        return;
    }
    running.set(true);
    let rx_c = rx.clone();
    let targets_c = targets.clone();
    let workers_c = workers.clone();
    let running_c = running.clone();

    glib::timeout_add_local(Duration::from_millis(45), move || {
        let mut drained = false;
        while let Ok((src_path, thumb_path)) = rx_c.borrow().try_recv() {
            drained = true;
            let want = src_path.to_string_lossy();
            targets_c.borrow_mut().retain(|(wp, wi)| {
                let (Some(pic), Some(img)) = (wp.upgrade(), wi.upgrade()) else {
                    return false;
                };
                if pic.tooltip_text().as_deref() == Some(want.as_ref()) {
                    pic.set_filename(Some(&thumb_path));
                    pic.set_visible(true);
                    img.set_visible(false);
                }
                true
            });
        }
        if !drained && workers_c.load(Ordering::SeqCst) == 0 {
            running_c.set(false);
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

fn build_compact_grid_view(
    selection: &MultiSelection,
    store: &gio::ListStore,
    click_mode: ClickActivation,
    right_click_hit: Rc<Cell<bool>>,
    on_drop_paths: Rc<dyn Fn(Vec<PathBuf>, PathBuf, bool)>,
    weak_loc: Weak<RefCell<VirtualLocation>>,
) -> GridView {
    let factory = SignalListItemFactory::new();
    {
        let sel_c = selection.clone();
        let st_c = store.clone();
        let hit_c = right_click_hit;
        let drop_c = on_drop_paths;
        let wl_c = weak_loc;
        factory.connect_setup(move |_, obj| {
            let Some(item) = obj.downcast_ref::<ListItem>() else {
                return;
            };
            let row = GtkBox::new(Orientation::Horizontal, 7);
            row.add_css_class("bx-compact-card");
            row.set_width_request(220);

            let icon = Image::new();

            let name_lbl = Label::new(None);
            name_lbl.set_xalign(0.0);
            name_lbl.set_hexpand(true);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            name_lbl.set_max_width_chars(22);

            let size_lbl = Label::new(None);
            size_lbl.add_css_class("bx-muted");
            size_lbl.set_xalign(1.0);

            row.append(&icon);
            row.append(&name_lbl);
            row.append(&size_lbl);
            attach_item_pointer_controllers(&row, item, &sel_c, &st_c, &hit_c, true);
            attach_folder_item_drop_target(&row, item, wl_c.clone(), drop_c.clone());
            item.set_child(Some(&row));
        });
    }

    factory.connect_bind(|_, obj| {
        let Some(item) = obj.downcast_ref::<ListItem>() else {
            return;
        };
        let Some(entry_obj) = item.item().and_downcast::<FileEntryObject>() else {
            return;
        };
        let Some(row) = item.child().and_downcast::<GtkBox>() else {
            return;
        };
        let entry = entry_obj.entry();
        row.set_tooltip_text(Some(&entry.path.to_string_lossy()));

        let Some(icon_w) = row.first_child() else {
            return;
        };
        let Some(name_w) = icon_w.next_sibling() else {
            return;
        };
        let Some(size_w) = name_w.next_sibling() else {
            return;
        };
        if let (Some(icon), Some(name_lbl), Some(size_lbl)) = (
            icon_w.downcast::<Image>().ok(),
            name_w.downcast::<Label>().ok(),
            size_w.downcast::<Label>().ok(),
        ) {
            apply_rich_icon_to_image(&icon, &entry, 20);
            name_lbl.set_text(&entry.name);
            size_lbl.set_text(&format_folder_count_or_size(&entry));
        }
    });

    let gv = GridView::new(Some(selection.clone()), Some(factory));
    gv.set_min_columns(1);
    gv.set_max_columns(5);
    gv.set_enable_rubberband(true);
    gv.set_single_click_activate(click_mode == ClickActivation::SingleClick);
    gv
}
