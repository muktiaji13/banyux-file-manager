// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Main BANYUX File Manager Window:
// - Ergonomic 2-tier top chrome with 1-click [Icons | Compact | Details] switcher
// - Center-docked Tab Strip directly above the file canvas (Dolphin-style layout)
// - Rich Sidebar with full-color Places, Remote Network (GVFS), Freedesktop Recent Files
//   (`recently-used.xbel`), Bookmarks, and Devices with live Cobalt disk capacity bars
// - Multi-backend Async Search (Filename, Content grep, Tag filter, SQLite/plocate Index)
// - Dual-Pane Split View (`F3`) and Right Information/Preview + `xattr` Metadata Panel.

use crate::dialogs::{
    show_bulk_rename_dialog, show_checksum_dialog, show_confirm_move_to_trash_dialog,
    show_confirm_permanent_delete_dialog, show_create_archive_dialog, show_extract_to_dialog,
    show_message_dialog, show_open_with_dialog, show_properties_dialog, show_settings_window,
    show_text_prompt_dialog,
};
use crate::dnd_clipboard::{
    build_clipboard_files_provider, clipboard_has_pasteable_content, extract_paths_from_drop_value,
    filter_valid_drop_sources, parse_gnome_copied_files, parse_uri_or_path_lines,
    save_texture_to_png_file, supported_drop_types,
};
use crate::pane_view::{FilePaneView, PaneCallbacks, PaneContextAction};
use crate::panels::{build_transfer_queue_popover, clear_box, InfoPreviewPanel};
use crate::theme::apply_theme;
use files_core::config::{FolderOpenBehavior, SortKey, SortOrder, ViewMode};
use files_core::desktop::{
    connect_remote_gvfs_uri, discover_standard_places, eject_device_by_name_or_uuid,
    execute_custom_action, list_active_gvfs_mounts, list_mounted_and_removable_devices,
    mount_unmounted_volume, open_directory_in_terminal, open_executable_in_terminal,
    open_path_with_default_app, parse_freedesktop_recently_used_xbel, unmount_device_by_path,
};
use files_core::fs_listing::{
    format_bytes, inspect_path, query_disk_space, read_directory, sort_entries, DirectorySnapshot,
    FileEntry,
};
use files_core::navigation::{
    build_breadcrumbs, parse_location_input, ActivePane, VirtualLocation, WorkspaceTabs,
};
use files_core::ops::{
    create_empty_file, create_file_from_template, create_folder, create_symbolic_link,
    duplicate_item, rename_item, toggle_executable_bit, CollisionPolicy, FileTemplateKind,
};
use files_core::search::{
    rebuild_search_index_for_directory, reveal_parent_directory, spawn_search, SearchHandle,
    SearchQuery, SearchScope, SearchTypeFilter,
};
use files_core::transfer::{TransferOpKind, TransferRequest};
use files_core::trash::{
    delete_trash_item_permanently, empty_trash, list_trash_entries, restore_from_trash,
};
use files_core::FileManagerCore;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, Button, CheckButton, DropDown, DropTarget,
    Entry, EventControllerKey, GestureClick, HeaderBar, Image, Label, Orientation, Paned,
    PolicyType, Popover, ProgressBar, PropagationPhase, ScrolledWindow, Separator, Stack,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClipboardMode {
    Copy,
    Cut,
}

#[derive(Debug, Clone, Default)]
struct InternalClipboard {
    paths: Vec<PathBuf>,
    mode: Option<ClipboardMode>,
}

#[derive(Clone)]
struct CachedDirSnapshot {
    dir_mtime: Option<SystemTime>,
    show_hidden: bool,
    sort_key: SortKey,
    sort_order: SortOrder,
    folders_first: bool,
    snap: DirectorySnapshot,
}

#[derive(Clone)]
pub struct BanyuxFilesWindow {
    inner: Rc<WindowState>,
}

struct WindowState {
    app: Application,
    window: ApplicationWindow,
    core: FileManagerCore,
    tabs: RefCell<WorkspaceTabs>,
    view_mode: Cell<ViewMode>,
    sort_key: Cell<SortKey>,
    sort_order: Cell<SortOrder>,
    clipboard: RefCell<InternalClipboard>,

    // Top chrome & navigation bar
    toolbar_box: GtkBox,
    btn_back: Button,
    btn_forward: Button,
    btn_up: Button,
    seg_icons_btn: Button,
    seg_compact_btn: Button,
    seg_details_btn: Button,
    btn_split: Button,
    btn_transfers: Button,
    btn_info: Button,
    btn_view_menu: Button,
    btn_menu: Button,
    view_popover: RefCell<Option<Popover>>,
    menu_popover: RefCell<Option<Popover>>,
    transfer_popover: RefCell<Option<Popover>>,
    split_ops_box: GtkBox,
    location_stack: Stack,
    crumbs_scroll: ScrolledWindow,
    crumbs_box: GtkBox,
    location_entry: Entry,

    // Center-docked Tab Strip & Search bar
    tab_list_box: GtkBox,
    search_bar: GtkBox,
    search_entry: Entry,
    search_content_entry: Entry,
    search_tag_entry: Entry,
    search_ext_entry: Entry,
    search_scope_dd: DropDown,
    search_type_dd: DropDown,
    search_size_dd: DropDown,
    search_date_dd: DropDown,
    search_index_cb: CheckButton,
    active_search: RefCell<Option<SearchHandle>>,

    // Main 3-column workspace
    sidebar_scroll: ScrolledWindow,
    places_box: GtkBox,
    remote_box: GtkBox,
    recent_box: GtkBox,
    bookmarks_box: GtkBox,
    devices_box: GtkBox,
    sidebar_nav_buttons: RefCell<Vec<(VirtualLocation, Button)>>,
    sidebar_context_pop: RefCell<Option<Popover>>,
    dir_cache: RefCell<HashMap<PathBuf, CachedDirSnapshot>>,
    split_paned: Paned,
    primary_pane: RefCell<Option<FilePaneView>>,
    secondary_pane: RefCell<Option<FilePaneView>>,
    info_panel: InfoPreviewPanel,

    // Live directory monitors
    primary_monitor: RefCell<Option<gio::FileMonitor>>,
    secondary_monitor: RefCell<Option<gio::FileMonitor>>,
    monitor_debounce_armed: Cell<bool>,
    transfer_timer_running: Cell<bool>,
    volume_monitor_hold: RefCell<Option<gio::VolumeMonitor>>,

    // Status bar
    status_lbl: Label,
    disk_bar: ProgressBar,
    disk_lbl: Label,
    last_hidden_count: Cell<usize>,
    alive_probe: Rc<()>,
}

impl BanyuxFilesWindow {
    pub fn build(
        app: &Application,
        core: FileManagerCore,
        initial_locations: Vec<VirtualLocation>,
    ) -> Self {
        let cfg = core.config();
        apply_theme(cfg.theme);

        let home_dir = core.paths.home_dir.clone();
        let default_start = cfg
            .startup_location
            .as_deref()
            .and_then(|s| parse_location_input(s, &home_dir, None).ok())
            .unwrap_or_else(|| VirtualLocation::Filesystem(home_dir.clone()));

        let workspace_tabs = if !initial_locations.is_empty() {
            let mut iter = initial_locations.into_iter();
            let first = iter.next().unwrap_or_else(|| default_start.clone());
            let mut ws = WorkspaceTabs::new(first);
            for extra in iter {
                ws.open_tab(extra);
            }
            ws.switch_to(0);
            ws
        } else if cfg.restore_session_tabs {
            core.db
                .load_tab_session()
                .ok()
                .and_then(|recs| WorkspaceTabs::from_persisted_session(&recs, &home_dir))
                .unwrap_or_else(|| WorkspaceTabs::new(default_start))
        } else {
            WorkspaceTabs::new(default_start)
        };

        let (def_w, def_h) = gdk::Display::default()
            .and_then(|d| d.monitors().item(0))
            .and_downcast::<gdk::Monitor>()
            .map(|m| {
                let g = m.geometry();
                (g.width().clamp(760, 1280), g.height().clamp(480, 750))
            })
            .unwrap_or((1280, 750));

        let window = ApplicationWindow::builder()
            .application(app)
            .title("BANYUX File Manager")
            .default_width(def_w)
            .default_height(def_h)
            .build();
        window.set_size_request(720, 460);
        window.add_css_class("bx-files-window");

        // Tier 1: Slim Executive HeaderBar
        let header = HeaderBar::new();
        header.add_css_class("bx-headerbar");
        header.set_show_title_buttons(true);

        let brand_lbl = Label::new(Some("BANYUX FILES"));
        brand_lbl.add_css_class("bx-brand-badge");
        header.pack_start(&brand_lbl);

        let btn_sidebar_toggle = Button::from_icon_name("sidebar-show-symbolic");
        btn_sidebar_toggle.set_tooltip_text(Some("Toggle Places Sidebar (F9)"));
        header.pack_start(&btn_sidebar_toggle);

        // Prominent top-left View / Sort / Show Hidden Files menu (where users expect View options)
        let btn_view_menu = Button::new();
        let view_btn_box = GtkBox::new(Orientation::Horizontal, 5);
        view_btn_box.append(&Image::from_icon_name("view-sort-ascending-symbolic"));
        view_btn_box.append(&Label::new(Some("View")));
        btn_view_menu.set_child(Some(&view_btn_box));
        btn_view_menu.set_tooltip_text(Some("View Mode, Sort By & Hidden Files"));
        header.pack_start(&btn_view_menu);

        let btn_menu = Button::from_icon_name("open-menu-symbolic");
        btn_menu.set_tooltip_text(Some("Menu, Sorting & Settings"));
        header.pack_end(&btn_menu);

        let btn_info = Button::from_icon_name("dialog-information-symbolic");
        btn_info.set_tooltip_text(Some("Toggle Information & Preview Panel (F11)"));
        header.pack_end(&btn_info);

        let btn_transfers = Button::with_label("Transfers");
        btn_transfers.set_tooltip_text(Some("Background Transfer Queue & Archive Jobs"));
        header.pack_end(&btn_transfers);

        let btn_search_toggle = Button::from_icon_name("system-search-symbolic");
        btn_search_toggle.set_tooltip_text(Some("Search Files & Content (Ctrl+F)"));
        header.pack_end(&btn_search_toggle);

        let btn_split = Button::with_label("Split");
        btn_split.set_tooltip_text(Some("Toggle Dual-Pane Split View (F3)"));
        header.pack_end(&btn_split);

        window.set_titlebar(Some(&header));

        let root_vbox = GtkBox::new(Orientation::Vertical, 0);

        // Tier 2: Single Unified Navigation, View Switcher & Breadcrumb Bar
        let toolbar_box = GtkBox::new(Orientation::Horizontal, 6);
        toolbar_box.add_css_class("bx-toolbar");
        toolbar_box.set_visible(cfg.show_toolbar);

        let btn_back = Button::from_icon_name("go-previous-symbolic");
        btn_back.set_tooltip_text(Some("Back (Alt+Left)"));
        let btn_forward = Button::from_icon_name("go-next-symbolic");
        btn_forward.set_tooltip_text(Some("Forward (Alt+Right)"));
        let btn_up = Button::from_icon_name("go-up-symbolic");
        btn_up.set_tooltip_text(Some("Parent Folder (Alt+Up)"));
        let btn_reload = Button::from_icon_name("view-refresh-symbolic");
        btn_reload.set_tooltip_text(Some("Reload (Ctrl+R)"));

        toolbar_box.append(&btn_back);
        toolbar_box.append(&btn_forward);
        toolbar_box.append(&btn_up);
        toolbar_box.append(&btn_reload);

        // 1-Click Segmented View Mode Switcher [Icons | Compact | Details]
        let seg_box = GtkBox::new(Orientation::Horizontal, 1);
        seg_box.add_css_class("bx-segmented");
        let seg_icons_btn = Button::with_label("Icons");
        seg_icons_btn.add_css_class("bx-seg-btn");
        seg_icons_btn.set_tooltip_text(Some("Icon Grid View (Ctrl+1)"));
        let seg_compact_btn = Button::with_label("Compact");
        seg_compact_btn.add_css_class("bx-seg-btn");
        seg_compact_btn.set_tooltip_text(Some("Compact List View (Ctrl+2)"));
        let seg_details_btn = Button::with_label("Details");
        seg_details_btn.add_css_class("bx-seg-btn");
        seg_details_btn.set_tooltip_text(Some("Detailed Table View (Ctrl+3)"));
        seg_box.append(&seg_icons_btn);
        seg_box.append(&seg_compact_btn);
        seg_box.append(&seg_details_btn);
        toolbar_box.append(&seg_box);

        // Hybrid Breadcrumb + Editable Location Capsule
        let loc_capsule = GtkBox::new(Orientation::Horizontal, 4);
        loc_capsule.add_css_class("bx-location-capsule");
        loc_capsule.set_hexpand(true);

        let location_stack = Stack::new();
        location_stack.set_hhomogeneous(false);
        location_stack.set_vhomogeneous(false);
        location_stack.set_hexpand(true);

        let crumbs_scroll = ScrolledWindow::new();
        crumbs_scroll.set_hexpand(true);
        crumbs_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
        let crumbs_box = GtkBox::new(Orientation::Horizontal, 2);
        crumbs_scroll.set_child(Some(&crumbs_box));

        let location_entry = Entry::new();
        location_entry.set_hexpand(true);
        location_entry.set_placeholder_text(Some(
            "Enter path, ~/folder, file://, trash://, recent-files://, or network://",
        ));

        location_stack.add_named(&crumbs_scroll, Some("crumbs"));
        location_stack.add_named(&location_entry, Some("entry"));
        location_stack.set_visible_child_name("crumbs");
        loc_capsule.append(&location_stack);

        let btn_edit_path = Button::from_icon_name("document-edit-symbolic");
        btn_edit_path.add_css_class("bx-tab-btn");
        btn_edit_path.set_tooltip_text(Some("Edit Location Path (Ctrl+L)"));
        loc_capsule.append(&btn_edit_path);
        toolbar_box.append(&loc_capsule);

        // Contextual Split-Pane Quick Transfer Controls
        let split_ops_box = GtkBox::new(Orientation::Horizontal, 4);
        split_ops_box.set_visible(false);
        let btn_copy_split = Button::with_label("Copy -> Split");
        btn_copy_split.set_tooltip_text(Some("Copy selected items to opposite split pane (F5)"));
        let btn_move_split = Button::with_label("Move -> Split");
        btn_move_split.set_tooltip_text(Some("Move selected items to opposite split pane (F6)"));
        split_ops_box.append(&btn_copy_split);
        split_ops_box.append(&btn_move_split);
        toolbar_box.append(&split_ops_box);

        let btn_new_folder = Button::from_icon_name("folder-new-symbolic");
        btn_new_folder.set_tooltip_text(Some("Create New Folder (Ctrl+Shift+N)"));
        let btn_terminal = Button::from_icon_name("utilities-terminal-symbolic");
        btn_terminal.set_tooltip_text(Some("Open Current Folder in Terminal (F4)"));
        toolbar_box.append(&btn_new_folder);
        toolbar_box.append(&btn_terminal);

        root_vbox.append(&toolbar_box);

        // Main 3-Column Workspace: [Sidebar] | [Center Tabs + Search + File Panes] | [Info & Preview]
        let workspace_row = GtkBox::new(Orientation::Horizontal, 0);
        workspace_row.set_hexpand(true);
        workspace_row.set_vexpand(true);

        // Left Sidebar (`154px` fixed Dolphin-proportioned width, zero horizontal expansion)
        let sidebar_scroll = ScrolledWindow::new();
        sidebar_scroll.set_width_request(154);
        sidebar_scroll.set_min_content_width(154);
        sidebar_scroll.set_max_content_width(154);
        sidebar_scroll.set_propagate_natural_width(false);
        sidebar_scroll.set_hexpand(false);
        sidebar_scroll.set_hexpand_set(true);
        sidebar_scroll.set_vexpand(true);
        sidebar_scroll.set_policy(PolicyType::Automatic, PolicyType::Automatic);
        sidebar_scroll.set_visible(cfg.show_sidebar);

        let sidebar_vbox = GtkBox::new(Orientation::Vertical, 1);
        sidebar_vbox.add_css_class("bx-sidebar");
        sidebar_vbox.set_hexpand(false);
        sidebar_vbox.set_hexpand_set(true);

        let places_title = Label::new(Some("Places"));
        places_title.add_css_class("bx-section-title");
        places_title.set_xalign(0.0);
        let places_box = GtkBox::new(Orientation::Vertical, 1);

        let remote_title = Label::new(Some("Remote"));
        remote_title.add_css_class("bx-section-title");
        remote_title.set_xalign(0.0);
        let remote_box = GtkBox::new(Orientation::Vertical, 1);

        let recent_title = Label::new(Some("Recent"));
        recent_title.add_css_class("bx-section-title");
        recent_title.set_xalign(0.0);
        let recent_box = GtkBox::new(Orientation::Vertical, 1);

        let bm_hdr = GtkBox::new(Orientation::Horizontal, 4);
        let bm_title = Label::new(Some("Bookmarks"));
        bm_title.add_css_class("bx-section-title");
        bm_title.set_xalign(0.0);
        bm_title.set_hexpand(true);
        let btn_add_bookmark = Button::from_icon_name("list-add-symbolic");
        btn_add_bookmark.add_css_class("bx-tab-btn");
        btn_add_bookmark.set_tooltip_text(Some("Bookmark Current Folder (or drag folder here)"));
        bm_hdr.append(&bm_title);
        bm_hdr.append(&btn_add_bookmark);
        let bookmarks_box = GtkBox::new(Orientation::Vertical, 1);

        let dev_title = Label::new(Some("Devices"));
        dev_title.add_css_class("bx-section-title");
        dev_title.set_xalign(0.0);
        let devices_box = GtkBox::new(Orientation::Vertical, 2);

        sidebar_vbox.append(&places_title);
        sidebar_vbox.append(&places_box);
        sidebar_vbox.append(&remote_title);
        sidebar_vbox.append(&remote_box);
        sidebar_vbox.append(&recent_title);
        sidebar_vbox.append(&recent_box);
        sidebar_vbox.append(&bm_hdr);
        sidebar_vbox.append(&bookmarks_box);
        sidebar_vbox.append(&dev_title);
        sidebar_vbox.append(&devices_box);
        sidebar_scroll.set_child(Some(&sidebar_vbox));
        workspace_row.append(&sidebar_scroll);

        // Center Column: Docked Tab Strip + Collapsible Search Bar + Dual-Pane File Canvas
        let center_vbox = GtkBox::new(Orientation::Vertical, 0);
        center_vbox.set_hexpand(true);
        center_vbox.set_hexpand_set(true);
        center_vbox.set_vexpand(true);

        let tab_strip = GtkBox::new(Orientation::Horizontal, 4);
        tab_strip.add_css_class("bx-tab-strip");

        let tab_scroller = ScrolledWindow::new();
        tab_scroller.set_hexpand(true);
        tab_scroller.set_policy(PolicyType::Automatic, PolicyType::Never);
        let tab_list_box = GtkBox::new(Orientation::Horizontal, 4);
        tab_scroller.set_child(Some(&tab_list_box));
        tab_strip.append(&tab_scroller);

        let btn_reopen_tab = Button::from_icon_name("edit-undo-symbolic");
        btn_reopen_tab.add_css_class("bx-tab-btn");
        btn_reopen_tab.set_tooltip_text(Some("Reopen Closed Tab (Ctrl+Shift+T)"));
        tab_strip.append(&btn_reopen_tab);
        center_vbox.append(&tab_strip);

        // Multi-Backend Collapsible Async Search Bar (2 compact rows inside center workspace)
        let search_bar = GtkBox::new(Orientation::Vertical, 5);
        search_bar.add_css_class("bx-search-bar");
        search_bar.set_visible(false);

        let s_row1 = GtkBox::new(Orientation::Horizontal, 6);
        let search_entry = Entry::new();
        search_entry.set_hexpand(true);
        search_entry.set_placeholder_text(Some("Filename contains..."));

        let search_content_entry = Entry::new();
        search_content_entry.set_width_chars(16);
        search_content_entry.set_placeholder_text(Some("Contains text..."));

        let search_tag_entry = Entry::new();
        search_tag_entry.set_width_chars(10);
        search_tag_entry.set_placeholder_text(Some("Tag"));

        let search_ext_entry = Entry::new();
        search_ext_entry.set_width_chars(6);
        search_ext_entry.set_placeholder_text(Some("ext"));

        let btn_run_search = Button::with_label("Search");
        btn_run_search.add_css_class("bx-primary-btn");
        let btn_stop_search = Button::with_label("Stop");
        btn_stop_search.add_css_class("bx-danger-btn");
        let btn_close_search = Button::from_icon_name("window-close-symbolic");

        s_row1.append(&search_entry);
        s_row1.append(&search_content_entry);
        s_row1.append(&search_tag_entry);
        s_row1.append(&search_ext_entry);
        s_row1.append(&btn_run_search);
        s_row1.append(&btn_stop_search);
        s_row1.append(&btn_close_search);

        let s_row2 = GtkBox::new(Orientation::Horizontal, 6);
        let search_scope_dd =
            DropDown::from_strings(&["Recursive", "Current Folder", "Home", "Custom Path..."]);
        search_scope_dd.set_selected(0);

        let search_type_dd = DropDown::from_strings(&[
            "Any Type",
            "Folders",
            "Files",
            "Images",
            "Documents",
            "Audio",
            "Video",
            "Archives",
            "Code",
        ]);
        search_type_dd.set_selected(0);

        let search_size_dd = DropDown::from_strings(&[
            "Any Size",
            ">= 100 KiB",
            ">= 1 MiB",
            ">= 10 MiB",
            ">= 100 MiB",
        ]);
        search_size_dd.set_selected(0);

        let search_date_dd =
            DropDown::from_strings(&["Any Date", "Last 24h", "Last 7 Days", "Last 30 Days"]);
        search_date_dd.set_selected(0);

        let search_index_cb = CheckButton::with_label("Fast SQLite/Locate Index");
        search_index_cb.set_active(cfg.enable_search_index);

        s_row2.append(&search_scope_dd);
        s_row2.append(&search_type_dd);
        s_row2.append(&search_size_dd);
        s_row2.append(&search_date_dd);
        s_row2.append(&search_index_cb);

        let s_row2_scroll = ScrolledWindow::new();
        s_row2_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
        s_row2_scroll.set_propagate_natural_width(false);
        s_row2_scroll.set_child(Some(&s_row2));

        search_bar.append(&s_row1);
        search_bar.append(&s_row2_scroll);
        center_vbox.append(&search_bar);

        // Dual-Pane File Canvas
        let split_paned = Paned::new(Orientation::Horizontal);
        split_paned.set_hexpand(true);
        split_paned.set_hexpand_set(true);
        split_paned.set_vexpand(true);
        split_paned.set_shrink_start_child(true);
        split_paned.set_shrink_end_child(true);
        split_paned.set_wide_handle(true);
        center_vbox.append(&split_paned);

        workspace_row.append(&center_vbox);

        // Right Column: On-Demand Information & Preview + Metadata Panel (`212px` fixed Dolphin width)
        let info_panel = InfoPreviewPanel::new();
        info_panel.root.set_visible(cfg.show_info_panel);
        if cfg.show_info_panel {
            btn_info.add_css_class("bx-primary-btn");
        }
        workspace_row.append(&info_panel.root);

        root_vbox.append(&workspace_row);

        // Bottom Status Bar
        let status_bar = GtkBox::new(Orientation::Horizontal, 10);
        status_bar.add_css_class("bx-statusbar");

        let status_lbl = Label::new(Some("Ready"));
        status_lbl.set_xalign(0.0);
        status_lbl.set_hexpand(true);
        status_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        status_bar.append(&status_lbl);

        let zoom_out_btn = Button::with_label("-");
        zoom_out_btn.set_tooltip_text(Some("Decrease Icon Size"));
        let zoom_in_btn = Button::with_label("+");
        zoom_in_btn.set_tooltip_text(Some("Increase Icon Size"));
        status_bar.append(&zoom_out_btn);
        status_bar.append(&zoom_in_btn);

        let disk_bar = ProgressBar::new();
        disk_bar.add_css_class("bx-device-meter");
        disk_bar.set_width_request(110);
        disk_bar.set_valign(gtk4::Align::Center);
        let disk_lbl = Label::new(None);
        status_bar.append(&disk_bar);
        status_bar.append(&disk_lbl);

        root_vbox.append(&status_bar);
        window.set_child(Some(&root_vbox));

        let state = Rc::new(WindowState {
            app: app.clone(),
            window,
            core,
            tabs: RefCell::new(workspace_tabs),
            view_mode: Cell::new(cfg.default_view_mode),
            sort_key: Cell::new(cfg.default_sort_key),
            sort_order: Cell::new(cfg.default_sort_order),
            clipboard: RefCell::new(InternalClipboard::default()),
            toolbar_box,
            btn_back,
            btn_forward,
            btn_up,
            seg_icons_btn,
            seg_compact_btn,
            seg_details_btn,
            btn_split,
            btn_transfers,
            btn_info: btn_info.clone(),
            btn_view_menu,
            btn_menu,
            view_popover: RefCell::new(None),
            menu_popover: RefCell::new(None),
            transfer_popover: RefCell::new(None),
            split_ops_box,
            location_stack,
            crumbs_scroll,
            crumbs_box,
            location_entry,
            tab_list_box,
            search_bar,
            search_entry,
            search_content_entry,
            search_tag_entry,
            search_ext_entry,
            search_scope_dd,
            search_type_dd,
            search_size_dd,
            search_date_dd,
            search_index_cb,
            active_search: RefCell::new(None),
            sidebar_scroll,
            places_box,
            remote_box,
            recent_box,
            bookmarks_box,
            devices_box,
            sidebar_nav_buttons: RefCell::new(Vec::new()),
            sidebar_context_pop: RefCell::new(None),
            dir_cache: RefCell::new(HashMap::new()),
            split_paned,
            primary_pane: RefCell::new(None),
            secondary_pane: RefCell::new(None),
            info_panel,
            primary_monitor: RefCell::new(None),
            secondary_monitor: RefCell::new(None),
            monitor_debounce_armed: Cell::new(false),
            transfer_timer_running: Cell::new(false),
            volume_monitor_hold: RefCell::new(None),
            status_lbl,
            disk_bar,
            disk_lbl,
            last_hidden_count: Cell::new(0),
            alive_probe: Rc::new(()),
        });

        let handle = Self { inner: state };
        handle.init_panes();
        handle.set_view_mode(cfg.default_view_mode);
        handle.wire_chrome_controls(
            &btn_sidebar_toggle,
            &btn_info,
            &btn_new_folder,
            &btn_search_toggle,
            &btn_reopen_tab,
            &btn_reload,
            &btn_edit_path,
            &btn_copy_split,
            &btn_move_split,
            &btn_terminal,
            &btn_run_search,
            &btn_stop_search,
            &btn_close_search,
            &btn_add_bookmark,
            &zoom_out_btn,
            &zoom_in_btn,
        );
        handle.wire_keyboard_shortcuts();
        handle.wire_volume_monitor();
        handle.refresh_all();

        // Anchor strong `Rc<WindowState>` lifetime to the GTK `ApplicationWindow` so all
        // `Weak<WindowState>` widget callbacks stay live after `connect_activate` returns,
        // and release cleanly with zero reference-cycle leak when the window closes.
        // Uses `Cell` (by-value swap) so re-entrant GTK `destroy` signals can never borrow-conflict.
        let keep_alive: Rc<Cell<Option<Self>>> = Rc::new(Cell::new(Some(handle.clone())));
        {
            let w_close = handle.downgrade();
            let ka_close = keep_alive.clone();
            handle.inner.window.connect_close_request(move |_| {
                if let Some(win) = Self::from_weak(&w_close) {
                    win.cancel_active_search();
                    win.persist_session();
                    win.teardown_popovers_and_monitors();
                }
                let ka_idle = ka_close.clone();
                glib::idle_add_local_once(move || {
                    drop(ka_idle.take());
                });
                glib::Propagation::Proceed
            });
        }
        {
            let ka_destroy = keep_alive;
            handle.inner.window.connect_destroy(move |_| {
                if let Some(win) = ka_destroy.take() {
                    win.teardown_popovers_and_monitors();
                    drop(win);
                }
            });
        }

        handle
    }

    pub fn gtk_window(&self) -> &ApplicationWindow {
        &self.inner.window
    }

    pub fn alive_probe(&self) -> Weak<()> {
        Rc::downgrade(&self.inner.alive_probe)
    }

    pub fn present(&self) {
        self.inner.window.present();
    }

    pub fn navigate_to(&self, loc: VirtualLocation) {
        self.cancel_active_search();
        self.inner.location_stack.set_visible_child_name("crumbs");
        if let VirtualLocation::Filesystem(p) = &loc {
            let _ = self.inner.core.db.record_recent_location(p, true);
        }
        self.inner
            .tabs
            .borrow_mut()
            .current_tab_mut()
            .active_pane_state_mut()
            .navigate_to(loc);
        self.persist_session();
        self.refresh_navigation_fast();
    }

    pub fn toggle_split_view(&self) {
        self.inner
            .tabs
            .borrow_mut()
            .current_tab_mut()
            .toggle_split();
        self.persist_session();
        self.refresh_all();
    }

    pub fn switch_split_focus(&self) {
        self.inner
            .tabs
            .borrow_mut()
            .current_tab_mut()
            .switch_active_pane();
        self.persist_session();
        self.sync_split_visuals_and_chrome();
    }

    pub fn new_tab(&self, loc: Option<VirtualLocation>) {
        let target = loc.unwrap_or_else(|| self.active_location());
        self.inner.tabs.borrow_mut().open_tab(target);
        self.persist_session();
        self.refresh_navigation_fast();
    }

    pub fn close_current_tab(&self) {
        let idx = self.inner.tabs.borrow().current_index();
        self.close_tab_index(idx);
    }

    pub fn reopen_closed_tab(&self) {
        if let Ok(Some(rec)) = self.inner.core.db.pop_closed_tab() {
            let home = self.inner.core.paths.home_dir.clone();
            if self
                .inner
                .tabs
                .borrow_mut()
                .restore_closed_record(&rec, &home)
                .is_some()
            {
                self.persist_session();
                self.refresh_navigation_fast();
            }
        }
    }

    pub fn set_view_mode(&self, mode: ViewMode) {
        self.inner.view_mode.set(mode);
        if let Some(p) = self.inner.primary_pane.borrow().as_ref() {
            p.set_view_mode(mode);
        }
        if let Some(s) = self.inner.secondary_pane.borrow().as_ref() {
            s.set_view_mode(mode);
        }
        let set_seg = |btn: &Button, on: bool| {
            if on {
                btn.add_css_class("active-seg");
            } else {
                btn.remove_css_class("active-seg");
            }
        };
        set_seg(&self.inner.seg_icons_btn, mode == ViewMode::Icons);
        set_seg(&self.inner.seg_compact_btn, mode == ViewMode::Compact);
        set_seg(&self.inner.seg_details_btn, mode == ViewMode::Details);
    }

    pub fn active_entry_count(&self) -> u32 {
        self.with_active_pane(|p| p.entry_count()).unwrap_or(0)
    }

    pub fn tab_count(&self) -> usize {
        self.inner.tabs.borrow().len()
    }

    pub fn is_split_active(&self) -> bool {
        self.inner.tabs.borrow().current_tab().split_enabled
    }

    pub fn active_location(&self) -> VirtualLocation {
        self.inner
            .tabs
            .borrow()
            .current_tab()
            .active_pane_state()
            .current()
            .clone()
    }

    pub fn select_first_item(&self) {
        self.with_active_pane(|p| {
            let total = p.entry_count();
            if total == 0 {
                return;
            }
            p.select_only_index(0);
            for idx in 0..total {
                p.select_only_index(idx);
                if let Some(sel) = p.selected_entries().first() {
                    if !sel.is_dir {
                        self.inner
                            .info_panel
                            .update_for_path(&self.inner.core, &sel.path);
                        return;
                    }
                }
            }
            p.select_only_index(0);
            if let Some(first) = p.selected_entries().first() {
                self.inner
                    .info_panel
                    .update_for_path(&self.inner.core, &first.path);
            }
        });
    }

    pub fn open_search_with_query(&self, needle: &str) {
        self.inner.search_bar.set_visible(true);
        self.inner.search_entry.set_text(needle);
        self.start_async_search();
    }

    pub fn set_quick_filter(&self, text: &str) {
        self.with_active_pane(|p| p.set_quick_filter_text(text));
    }

    pub fn clear_quick_filter(&self) {
        self.with_active_pane(|p| p.clear_quick_filter());
    }

    fn downgrade(&self) -> Weak<WindowState> {
        Rc::downgrade(&self.inner)
    }

    fn from_weak(w: &Weak<WindowState>) -> Option<Self> {
        w.upgrade().map(|inner| Self { inner })
    }

    fn with_active_pane<R>(&self, f: impl FnOnce(&FilePaneView) -> R) -> Option<R> {
        let active_which = {
            let tabs = self.inner.tabs.borrow();
            let cur = tabs.current_tab();
            if cur.split_enabled && cur.active_pane == ActivePane::Secondary {
                ActivePane::Secondary
            } else {
                ActivePane::Primary
            }
        };
        match active_which {
            ActivePane::Primary => self.inner.primary_pane.borrow().as_ref().map(f),
            ActivePane::Secondary => self.inner.secondary_pane.borrow().as_ref().map(f),
        }
    }

    fn init_panes(&self) {
        let init_loc = self.active_location();
        let pri_cb = self.build_pane_callbacks(ActivePane::Primary);
        let sec_cb = self.build_pane_callbacks(ActivePane::Secondary);

        let pri = FilePaneView::new(self.inner.core.clone(), init_loc.clone(), pri_cb);
        let sec = FilePaneView::new(self.inner.core.clone(), init_loc, sec_cb);

        self.inner.split_paned.set_start_child(Some(&pri.root));
        self.inner.split_paned.set_end_child(Some(&sec.root));
        self.inner.split_paned.set_position(415);

        *self.inner.primary_pane.borrow_mut() = Some(pri);
        *self.inner.secondary_pane.borrow_mut() = Some(sec);
    }

    fn build_pane_callbacks(&self, which: ActivePane) -> Rc<PaneCallbacks> {
        let w_focus = self.downgrade();
        let w_act = self.downgrade();
        let w_sel = self.downgrade();
        let w_ctx = self.downgrade();
        let w_close = self.downgrade();
        let w_exit = self.downgrade();
        let w_net = self.downgrade();
        let w_drop = self.downgrade();
        let w_sort = self.downgrade();
        let w_zoom = self.downgrade();
        let w_clip = self.downgrade();

        Rc::new(PaneCallbacks {
            on_focus: Rc::new(move || {
                if let Some(win) = Self::from_weak(&w_focus) {
                    if win.inner.location_stack.visible_child_name().as_deref() == Some("entry") {
                        win.inner.location_stack.set_visible_child_name("crumbs");
                    }
                    let changed = {
                        let mut tabs = win.inner.tabs.borrow_mut();
                        let cur = tabs.current_tab_mut();
                        if cur.split_enabled && cur.active_pane != which {
                            cur.active_pane = which;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        win.sync_split_visuals_and_chrome();
                    }
                }
            }),
            on_activate_entry: Rc::new(move |entry| {
                if let Some(win) = Self::from_weak(&w_act) {
                    win.activate_file_entry(entry);
                }
            }),
            on_selection_changed: Rc::new(move |selected| {
                if let Some(win) = Self::from_weak(&w_sel) {
                    win.handle_selection_changed(which, selected);
                }
            }),
            on_context_action: Rc::new(move |action| {
                if let Some(win) = Self::from_weak(&w_ctx) {
                    win.execute_context_action(action);
                }
            }),
            on_close_split: Rc::new(move || {
                if let Some(win) = Self::from_weak(&w_close) {
                    win.inner
                        .tabs
                        .borrow_mut()
                        .current_tab_mut()
                        .set_split_enabled(false, None);
                    win.persist_session();
                    win.refresh_all();
                }
            }),
            on_exit_search: Rc::new(move || {
                if let Some(win) = Self::from_weak(&w_exit) {
                    win.cancel_active_search();
                    win.refresh_active_pane();
                }
            }),
            on_connect_remote: Rc::new(move || {
                if let Some(win) = Self::from_weak(&w_net) {
                    win.prompt_connect_remote_server();
                }
            }),
            on_drop_paths: Rc::new(move |sources, dest_dir, is_move| {
                if let Some(win) = Self::from_weak(&w_drop) {
                    let kind = if is_move {
                        TransferOpKind::Move
                    } else {
                        TransferOpKind::Copy
                    };
                    win.enqueue_transfer(kind, sources, Some(dest_dir), false);
                }
            }),
            on_sort_changed: Rc::new(move |new_key, new_order| {
                if let Some(win) = Self::from_weak(&w_sort) {
                    if win.inner.sort_key.get() != new_key
                        || win.inner.sort_order.get() != new_order
                    {
                        win.inner.sort_key.set(new_key);
                        win.inner.sort_order.set(new_order);
                        win.refresh_all();
                    }
                }
            }),
            on_zoom_delta: Rc::new(move |delta| {
                if let Some(win) = Self::from_weak(&w_zoom) {
                    win.adjust_icon_zoom(delta);
                }
            }),
            has_clipboard_items: Rc::new(move || {
                let has_local = Self::from_weak(&w_clip)
                    .map(|win| !win.inner.clipboard.borrow().paths.is_empty())
                    .unwrap_or(false);
                clipboard_has_pasteable_content(has_local)
            }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn wire_chrome_controls(
        &self,
        btn_sidebar_toggle: &Button,
        btn_info: &Button,
        btn_new_folder: &Button,
        btn_search_toggle: &Button,
        btn_reopen_tab: &Button,
        btn_reload: &Button,
        btn_edit_path: &Button,
        btn_copy_split: &Button,
        btn_move_split: &Button,
        btn_terminal: &Button,
        btn_run_search: &Button,
        btn_stop_search: &Button,
        btn_close_search: &Button,
        btn_add_bookmark: &Button,
        zoom_out_btn: &Button,
        zoom_in_btn: &Button,
    ) {
        {
            let w = self.downgrade();
            btn_sidebar_toggle.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_sidebar();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_info.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_info_panel();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_new_folder.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.prompt_new_folder();
                }
            });
        }
        // Top-left View / Sort / Hidden Files Menu
        {
            let w = self.downgrade();
            self.inner.btn_view_menu.connect_clicked(move |btn| {
                if let Some(win) = Self::from_weak(&w) {
                    win.open_view_menu(btn);
                }
            });
        }
        // Workspace Hamburger Menu (`≡`)
        {
            let w = self.downgrade();
            self.inner.btn_menu.connect_clicked(move |btn| {
                if let Some(win) = Self::from_weak(&w) {
                    win.open_workspace_menu(btn);
                }
            });
        }
        // Transfer Queue Popover
        {
            let w = self.downgrade();
            self.inner.btn_transfers.connect_clicked(move |btn| {
                if let Some(win) = Self::from_weak(&w) {
                    if let Some(prev) = win.inner.transfer_popover.borrow_mut().take() {
                        prev.popdown();
                        prev.unparent();
                    }
                    let w_cb = win.downgrade();
                    let pop = build_transfer_queue_popover(
                        btn,
                        &win.inner.core,
                        Rc::new(move || {
                            if let Some(win2) = Self::from_weak(&w_cb) {
                                win2.ensure_transfer_monitor_timer();
                                win2.refresh_all();
                            }
                        }),
                    );
                    *win.inner.transfer_popover.borrow_mut() = Some(pop.clone());
                    pop.popup();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_search_toggle.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_search_bar();
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.btn_split.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_split_view();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_reopen_tab.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.reopen_closed_tab();
                }
            });
        }
        // 1-Click Segmented View Switcher
        {
            let w = self.downgrade();
            self.inner.seg_icons_btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.set_view_mode(ViewMode::Icons);
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.seg_compact_btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.set_view_mode(ViewMode::Compact);
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.seg_details_btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.set_view_mode(ViewMode::Details);
                }
            });
        }
        // Navigation controls
        {
            let w = self.downgrade();
            self.inner.btn_back.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.go_back();
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.btn_forward.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.go_forward();
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.btn_up.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.go_up();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_reload.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.cancel_active_search();
                    win.refresh_all();
                }
            });
        }
        // Editable Location Bar (toggle via edit button, or click empty space in breadcrumb bar)
        {
            let w = self.downgrade();
            btn_edit_path.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    if win.inner.location_stack.visible_child_name().as_deref() == Some("entry") {
                        win.inner.location_stack.set_visible_child_name("crumbs");
                    } else {
                        win.focus_location_entry();
                    }
                }
            });
        }
        {
            let click_empty_crumbs = GestureClick::builder()
                .button(1)
                .propagation_phase(PropagationPhase::Bubble)
                .build();
            let w = self.downgrade();
            click_empty_crumbs.connect_released(move |gesture, _, _, _| {
                if let Some(win) = Self::from_weak(&w) {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    win.focus_location_entry();
                }
            });
            self.inner.crumbs_scroll.add_controller(click_empty_crumbs);
        }
        {
            let w = self.downgrade();
            self.inner.location_entry.connect_activate(move |entry| {
                if let Some(win) = Self::from_weak(&w) {
                    let raw = entry.text().to_string();
                    if raw.starts_with("sftp://")
                        || raw.starts_with("smb://")
                        || raw.starts_with("ftp://")
                        || raw.starts_with("ftps://")
                        || raw.starts_with("dav://")
                        || raw.starts_with("davs://")
                    {
                        win.inner.location_stack.set_visible_child_name("crumbs");
                        win.mount_and_open_remote(&raw);
                        return;
                    }
                    let home = win.inner.core.paths.home_dir.clone();
                    let cur_base = win
                        .active_location()
                        .as_filesystem_path()
                        .map(Path::to_path_buf);
                    match parse_location_input(&raw, &home, cur_base.as_deref()) {
                        Ok(loc) => {
                            win.inner.location_stack.set_visible_child_name("crumbs");
                            win.navigate_to(loc);
                        }
                        Err(e) => {
                            show_message_dialog(
                                &win.inner.window,
                                "Invalid Location",
                                &e.to_string(),
                            );
                        }
                    }
                }
            });
        }
        {
            let w = self.downgrade();
            let esc_ctrl = EventControllerKey::new();
            esc_ctrl.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner.location_stack.set_visible_child_name("crumbs");
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            self.inner.location_entry.add_controller(esc_ctrl);
        }
        // Split quick copy / move
        {
            let w = self.downgrade();
            btn_copy_split.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.transfer_selection_to_opposite_pane(TransferOpKind::Copy);
                }
            });
        }
        {
            let w = self.downgrade();
            btn_move_split.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.transfer_selection_to_opposite_pane(TransferOpKind::Move);
                }
            });
        }
        // Open in Terminal
        {
            let w = self.downgrade();
            btn_terminal.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.open_current_in_terminal();
                }
            });
        }
        // Search bar controls
        {
            let w = self.downgrade();
            btn_run_search.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.start_async_search();
                }
            });
        }
        for ent in [
            &self.inner.search_entry,
            &self.inner.search_content_entry,
            &self.inner.search_tag_entry,
            &self.inner.search_ext_entry,
        ] {
            let w = self.downgrade();
            ent.connect_activate(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.start_async_search();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_stop_search.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.cancel_active_search();
                }
            });
        }
        {
            let w = self.downgrade();
            btn_close_search.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.cancel_active_search();
                    win.inner.search_bar.set_visible(false);
                    win.refresh_active_pane();
                }
            });
        }
        // Add bookmark & drag-folder-to-bookmark
        {
            let w = self.downgrade();
            btn_add_bookmark.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    if let Some(dir) = win.active_location().as_filesystem_path() {
                        win.add_folder_bookmark(dir);
                    }
                }
            });
        }
        {
            let drop_bm = DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
            drop_bm.set_types(&supported_drop_types());
            let w = self.downgrade();
            drop_bm.connect_drop(move |_, val, _, _| {
                let Some(win) = Self::from_weak(&w) else {
                    return false;
                };
                let mut added = false;
                for p in extract_paths_from_drop_value(val) {
                    if p.is_dir() {
                        win.add_folder_bookmark(&p);
                        added = true;
                    }
                }
                added
            });
            self.inner.bookmarks_box.add_controller(drop_bm);
        }
        // Icon size zoom controls
        {
            let w = self.downgrade();
            zoom_out_btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.adjust_icon_zoom(-8);
                }
            });
        }
        {
            let w = self.downgrade();
            zoom_in_btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.adjust_icon_zoom(8);
                }
            });
        }
    }

    fn teardown_popovers_and_monitors(&self) {
        if let Some(prev) = self.inner.view_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        if let Some(prev) = self.inner.menu_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        if let Some(prev) = self.inner.transfer_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        if let Some(prev) = self.inner.sidebar_context_pop.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        if let Some(pri) = self.inner.primary_pane.borrow().as_ref() {
            pri.cleanup_popovers();
        }
        if let Some(sec) = self.inner.secondary_pane.borrow().as_ref() {
            sec.cleanup_popovers();
        }
        *self.inner.primary_monitor.borrow_mut() = None;
        *self.inner.secondary_monitor.borrow_mut() = None;
        *self.inner.volume_monitor_hold.borrow_mut() = None;
    }

    fn open_view_menu(&self, anchor: &Button) {
        if let Some(prev) = self.inner.view_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        let pop = Popover::new();
        pop.set_parent(anchor);
        pop.set_has_arrow(false);

        let vbox = GtkBox::new(Orientation::Vertical, 2);
        vbox.set_margin_top(4);
        vbox.set_margin_bottom(4);
        vbox.set_margin_start(4);
        vbox.set_margin_end(4);
        vbox.set_width_request(264);

        let add_row = |icon: &str, text: &str, active: bool, cb: Box<dyn Fn()>| {
            let btn = build_popover_menu_button(icon, text);
            if active {
                btn.add_css_class("bx-menu-active");
            }
            let p_c = pop.clone();
            btn.connect_clicked(move |_| {
                p_c.popdown();
                cb();
            });
            vbox.append(&btn);
        };

        let mode_head = Label::new(Some("VIEW MODE"));
        mode_head.add_css_class("bx-section-title");
        mode_head.set_xalign(0.0);
        vbox.append(&mode_head);

        let cur_mode = self.inner.view_mode.get();
        for (mode, icon, label) in [
            (ViewMode::Icons, "view-grid-symbolic", "Icons (Ctrl+1)"),
            (ViewMode::Compact, "view-list-symbolic", "Compact (Ctrl+2)"),
            (
                ViewMode::Details,
                "view-columns-symbolic",
                "Details (Ctrl+3)",
            ),
        ] {
            let w = self.downgrade();
            add_row(
                icon,
                label,
                cur_mode == mode,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.set_view_mode(mode);
                    }
                }),
            );
        }

        vbox.append(&Separator::new(Orientation::Horizontal));

        let sort_head = Label::new(Some("SORT BY"));
        sort_head.add_css_class("bx-section-title");
        sort_head.set_xalign(0.0);
        vbox.append(&sort_head);

        let cur_sk = self.inner.sort_key.get();
        for (sk, label) in [
            (SortKey::Name, "Name"),
            (SortKey::Size, "Size"),
            (SortKey::Type, "Type"),
            (SortKey::Modified, "Modified Date"),
        ] {
            let icon = if cur_sk == sk {
                "object-select-symbolic"
            } else {
                "view-sort-ascending-symbolic"
            };
            let w = self.downgrade();
            add_row(
                icon,
                label,
                cur_sk == sk,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner.sort_key.set(sk);
                        win.refresh_all();
                    }
                }),
            );
        }

        let cur_ord = self.inner.sort_order.get();
        for (ord, icon, label) in [
            (
                SortOrder::Ascending,
                "view-sort-ascending-symbolic",
                "Ascending",
            ),
            (
                SortOrder::Descending,
                "view-sort-descending-symbolic",
                "Descending",
            ),
        ] {
            let w = self.downgrade();
            add_row(
                icon,
                label,
                cur_ord == ord,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner.sort_order.set(ord);
                        win.refresh_all();
                    }
                }),
            );
        }

        vbox.append(&Separator::new(Orientation::Horizontal));

        let vis_head = Label::new(Some("DISPLAY"));
        vis_head.add_css_class("bx-section-title");
        vis_head.set_xalign(0.0);
        vbox.append(&vis_head);

        let showing_hidden = self.inner.core.config().show_hidden_files;
        {
            let w = self.downgrade();
            let hidden_txt = if showing_hidden {
                "Show Hidden Files (On) (Ctrl+H)"
            } else {
                "Show Hidden Files (Ctrl+H)"
            };
            add_row(
                "view-reveal-symbolic",
                hidden_txt,
                showing_hidden,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.toggle_hidden_files();
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_row(
                "edit-find-symbolic",
                "Quick Filter Current Folder (Ctrl+I)",
                false,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.with_active_pane(|p| p.open_quick_filter());
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_row(
                "zoom-in-symbolic",
                "Increase Icon Size (Ctrl++)",
                false,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.adjust_icon_zoom(12);
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_row(
                "zoom-out-symbolic",
                "Decrease Icon Size",
                false,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.adjust_icon_zoom(-12);
                    }
                }),
            );
        }

        pop.set_child(Some(&vbox));
        *self.inner.view_popover.borrow_mut() = Some(pop.clone());
        pop.popup();
    }

    fn open_workspace_menu(&self, anchor: &Button) {
        if let Some(prev) = self.inner.menu_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        let pop = Popover::new();
        pop.set_parent(anchor);
        pop.set_has_arrow(false);

        let vbox = GtkBox::new(Orientation::Vertical, 2);
        vbox.set_margin_top(4);
        vbox.set_margin_bottom(4);
        vbox.set_margin_start(4);
        vbox.set_margin_end(4);
        vbox.set_width_request(264);

        let add_menu_row = |icon: &str, text: &str, cb: Box<dyn Fn()>| {
            let btn = build_popover_menu_button(icon, text);
            let p_c = pop.clone();
            btn.connect_clicked(move |_| {
                p_c.popdown();
                cb();
            });
            vbox.append(&btn);
        };

        {
            let w = self.downgrade();
            add_menu_row(
                "tab-new-symbolic",
                "New Tab (Ctrl+T)",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.new_tab(None);
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_menu_row(
                "edit-copy-symbolic",
                "Duplicate Current Tab",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner.tabs.borrow_mut().duplicate_current_tab();
                        win.persist_session();
                        win.refresh_navigation_fast();
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_menu_row(
                "folder-new-symbolic",
                "New Folder... (Ctrl+Shift+N)",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.prompt_new_folder();
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_menu_row(
                "document-new-symbolic",
                "New Empty File...",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.prompt_new_empty_file();
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_menu_row(
                "network-server-symbolic",
                "Connect to Remote Server...",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.prompt_connect_remote_server();
                    }
                }),
            );
        }

        vbox.append(&Separator::new(Orientation::Horizontal));

        let sort_head = Label::new(Some("SORT BY"));
        sort_head.add_css_class("bx-section-title");
        sort_head.set_xalign(0.0);
        vbox.append(&sort_head);

        let cur_sk = self.inner.sort_key.get();
        for (sk, label) in [
            (SortKey::Name, "Sort by Name"),
            (SortKey::Size, "Sort by Size"),
            (SortKey::Type, "Sort by Type"),
            (SortKey::Modified, "Sort by Modified Date"),
        ] {
            let icon = if cur_sk == sk {
                "object-select-symbolic"
            } else {
                "view-sort-ascending-symbolic"
            };
            let w = self.downgrade();
            add_menu_row(
                icon,
                label,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner.sort_key.set(sk);
                        win.refresh_all();
                    }
                }),
            );
        }
        {
            let cur_ord = self.inner.sort_order.get();
            let ord_txt = match cur_ord {
                SortOrder::Ascending => "Direction: Ascending (Switch to Desc)",
                SortOrder::Descending => "Direction: Descending (Switch to Asc)",
            };
            let w = self.downgrade();
            add_menu_row(
                "view-sort-descending-symbolic",
                ord_txt,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        let next = match win.inner.sort_order.get() {
                            SortOrder::Ascending => SortOrder::Descending,
                            SortOrder::Descending => SortOrder::Ascending,
                        };
                        win.inner.sort_order.set(next);
                        win.refresh_all();
                    }
                }),
            );
        }

        vbox.append(&Separator::new(Orientation::Horizontal));

        {
            let showing_hidden = self.inner.core.config().show_hidden_files;
            let txt = if showing_hidden {
                "Hide Dotfiles (Ctrl+H)"
            } else {
                "Show Hidden Dotfiles (Ctrl+H)"
            };
            let w = self.downgrade();
            add_menu_row(
                "view-reveal-symbolic",
                txt,
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.toggle_hidden_files();
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_menu_row(
                "system-search-symbolic",
                "Build Search Index for Current Folder",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        if let Some(dir) = win
                            .active_location()
                            .as_filesystem_path()
                            .map(Path::to_path_buf)
                        {
                            let db = win.inner.core.db.clone();
                            let w_msg = win.downgrade();
                            std::thread::spawn(move || {
                                let cancel = AtomicBool::new(false);
                                let _ = rebuild_search_index_for_directory(&db, &dir, &cancel);
                            });
                            if let Some(w2) = Self::from_weak(&w_msg) {
                                w2.inner.status_lbl.set_text(
                                    "Indexing current folder into SQLite search cache...",
                                );
                            }
                        }
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            add_menu_row(
                "emblem-system-symbolic",
                "Settings...",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        let w_apply = win.downgrade();
                        show_settings_window(
                            &win.inner.window,
                            win.inner.core.clone(),
                            Rc::new(move || {
                                if let Some(win2) = Self::from_weak(&w_apply) {
                                    win2.apply_updated_config();
                                }
                            }),
                        );
                    }
                }),
            );
        }

        pop.set_child(Some(&vbox));
        *self.inner.menu_popover.borrow_mut() = Some(pop.clone());
        pop.popup();
    }

    fn wire_keyboard_shortcuts(&self) {
        let key_ctrl = EventControllerKey::new();
        let w = self.downgrade();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let Some(win) = Self::from_weak(&w) else {
                return glib::Propagation::Proceed;
            };
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let alt = mods.contains(gdk::ModifierType::ALT_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);

            let in_text_entry = gtk4::prelude::RootExt::focus(&win.inner.window)
                .map(|fw| fw.is::<Entry>() || fw.parent().map(|p| p.is::<Entry>()).unwrap_or(false))
                .unwrap_or(false);

            if ctrl && !shift && !alt {
                match key {
                    gdk::Key::l | gdk::Key::L => {
                        win.focus_location_entry();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::t | gdk::Key::T => {
                        win.new_tab(None);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::w | gdk::Key::W => {
                        win.close_current_tab();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::r | gdk::Key::R => {
                        win.cancel_active_search();
                        win.refresh_all();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::h | gdk::Key::H => {
                        win.toggle_hidden_files();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::f | gdk::Key::F => {
                        win.toggle_search_bar();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::i | gdk::Key::I => {
                        win.with_active_pane(|p| p.toggle_quick_filter());
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add if !in_text_entry => {
                        win.adjust_icon_zoom(8);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::minus | gdk::Key::KP_Subtract if !in_text_entry => {
                        win.adjust_icon_zoom(-8);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_0 | gdk::Key::KP_0 if !in_text_entry => {
                        win.set_icon_zoom(64);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::n | gdk::Key::N => {
                        let extra = BanyuxFilesWindow::build(
                            &win.inner.app,
                            win.inner.core.clone(),
                            vec![win.active_location()],
                        );
                        extra.present();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Tab | gdk::Key::Page_Down => {
                        win.inner.tabs.borrow_mut().cycle(1);
                        win.persist_session();
                        win.refresh_navigation_fast();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Page_Up => {
                        win.inner.tabs.borrow_mut().cycle(-1);
                        win.persist_session();
                        win.refresh_navigation_fast();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_1 => {
                        win.set_view_mode(ViewMode::Icons);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_2 => {
                        win.set_view_mode(ViewMode::Compact);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_3 => {
                        win.set_view_mode(ViewMode::Details);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            if ctrl && shift && !alt {
                match key {
                    gdk::Key::T | gdk::Key::t => {
                        win.reopen_closed_tab();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::N | gdk::Key::n => {
                        win.prompt_new_folder();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::I | gdk::Key::i if !in_text_entry => {
                        win.with_active_pane(|p| p.invert_selection());
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::ISO_Left_Tab | gdk::Key::Tab => {
                        win.inner.tabs.borrow_mut().cycle(-1);
                        win.persist_session();
                        win.refresh_navigation_fast();
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            if alt && !ctrl && !shift {
                match key {
                    gdk::Key::Left => {
                        win.go_back();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Right => {
                        win.go_forward();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Up => {
                        win.go_up();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Home => {
                        let home = win.inner.core.paths.home_dir.clone();
                        win.navigate_to(VirtualLocation::Filesystem(home));
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Return => {
                        let sel = win.selected_paths_active();
                        if let Some(first) = sel.first() {
                            win.open_properties(first);
                        }
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            if !ctrl && !alt && !shift {
                match key {
                    gdk::Key::F2 if !in_text_entry => {
                        let entries = win
                            .with_active_pane(|p| p.selected_entries())
                            .unwrap_or_default();
                        if entries.len() == 1 {
                            win.prompt_rename(entries[0].clone());
                        } else if entries.len() >= 2 {
                            let paths = entries.into_iter().map(|e| e.path).collect();
                            let w_done = win.downgrade();
                            show_bulk_rename_dialog(
                                &win.inner.window,
                                paths,
                                Rc::new(move || {
                                    if let Some(w2) = Self::from_weak(&w_done) {
                                        w2.refresh_all();
                                    }
                                }),
                            );
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::F3 => {
                        win.toggle_split_view();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::F4 => {
                        win.open_current_in_terminal();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::F5 => {
                        if win.is_split_active() {
                            win.transfer_selection_to_opposite_pane(TransferOpKind::Copy);
                        } else {
                            win.refresh_all();
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::F6 if win.is_split_active() => {
                        win.transfer_selection_to_opposite_pane(TransferOpKind::Move);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::F9 => {
                        win.toggle_sidebar();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::F11 => {
                        win.toggle_info_panel();
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            if in_text_entry {
                return glib::Propagation::Proceed;
            }

            if !ctrl && !alt && !shift && key == gdk::Key::slash {
                win.with_active_pane(|p| p.open_quick_filter());
                return glib::Propagation::Stop;
            }
            if !ctrl && !alt && !shift && key == gdk::Key::Tab && win.is_split_active() {
                win.switch_split_focus();
                return glib::Propagation::Stop;
            }
            if !ctrl && !alt && !shift && key == gdk::Key::Delete {
                let paths = win.selected_paths_active();
                if !paths.is_empty() {
                    win.trash_or_delete_in_trash(paths);
                    return glib::Propagation::Stop;
                }
            }
            if !ctrl && !alt && shift && key == gdk::Key::Delete {
                let paths = win.selected_paths_active();
                if !paths.is_empty() {
                    win.confirm_and_delete_permanently(paths);
                    return glib::Propagation::Stop;
                }
            }
            if ctrl && !alt && !shift {
                match key {
                    gdk::Key::c | gdk::Key::C => {
                        let paths = win.selected_paths_active();
                        if !paths.is_empty() {
                            win.set_clipboard(paths, ClipboardMode::Copy);
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::x | gdk::Key::X => {
                        let paths = win.selected_paths_active();
                        if !paths.is_empty() {
                            win.set_clipboard(paths, ClipboardMode::Cut);
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::v | gdk::Key::V => {
                        if let Some(dir) = win.active_location().as_filesystem_path() {
                            win.paste_clipboard_into(dir.to_path_buf());
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::a | gdk::Key::A => {
                        win.with_active_pane(|p| p.select_all());
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            glib::Propagation::Proceed
        });
        self.inner.window.add_controller(key_ctrl);
    }

    fn wire_volume_monitor(&self) {
        let vm = gio::VolumeMonitor::get();
        {
            let w = self.downgrade();
            vm.connect_mount_added(move |_, _| {
                if let Some(win) = Self::from_weak(&w) {
                    win.refresh_sidebar();
                }
            });
        }
        {
            let w = self.downgrade();
            vm.connect_mount_removed(move |_, _| {
                if let Some(win) = Self::from_weak(&w) {
                    win.refresh_sidebar();
                }
            });
        }
        {
            let w = self.downgrade();
            vm.connect_volume_added(move |_, _| {
                if let Some(win) = Self::from_weak(&w) {
                    win.refresh_sidebar();
                }
            });
        }
        {
            let w = self.downgrade();
            vm.connect_volume_removed(move |_, _| {
                if let Some(win) = Self::from_weak(&w) {
                    win.refresh_sidebar();
                }
            });
        }
        *self.inner.volume_monitor_hold.borrow_mut() = Some(vm);
    }

    fn focus_location_entry(&self) {
        let uri = self.active_location().display_uri();
        self.inner.location_entry.set_text(&uri);
        self.inner.location_stack.set_visible_child_name("entry");
        self.inner.location_entry.grab_focus();
        self.inner.location_entry.select_region(0, -1);
    }

    fn go_back(&self) {
        self.cancel_active_search();
        self.inner.location_stack.set_visible_child_name("crumbs");
        let moved = self
            .inner
            .tabs
            .borrow_mut()
            .current_tab_mut()
            .active_pane_state_mut()
            .go_back()
            .is_some();
        if moved {
            self.persist_session();
            self.refresh_navigation_fast();
        }
    }

    fn go_forward(&self) {
        self.cancel_active_search();
        self.inner.location_stack.set_visible_child_name("crumbs");
        let moved = self
            .inner
            .tabs
            .borrow_mut()
            .current_tab_mut()
            .active_pane_state_mut()
            .go_forward()
            .is_some();
        if moved {
            self.persist_session();
            self.refresh_navigation_fast();
        }
    }

    fn go_up(&self) {
        self.cancel_active_search();
        self.inner.location_stack.set_visible_child_name("crumbs");
        let moved = self
            .inner
            .tabs
            .borrow_mut()
            .current_tab_mut()
            .active_pane_state_mut()
            .go_up()
            .is_some();
        if moved {
            self.persist_session();
            self.refresh_navigation_fast();
        }
    }

    fn close_tab_index(&self, idx: usize) {
        let closed = self.inner.tabs.borrow_mut().close_tab_at(idx);
        if let Some((pri, sec, split)) = closed {
            let _ = self
                .inner
                .core
                .db
                .push_closed_tab(&pri, sec.as_deref(), split);
            self.persist_session();
            self.refresh_navigation_fast();
        }
    }

    fn persist_session(&self) {
        if self.inner.core.config().restore_session_tabs {
            let exported = self.inner.tabs.borrow().export_session();
            let _ = self.inner.core.db.save_tab_session(&exported);
        }
    }

    fn prompt_connect_remote_server(&self) {
        let w = self.downgrade();
        show_text_prompt_dialog(
            &self.inner.window,
            "Connect to Remote Server (GVFS)",
            "Enter remote URI (sftp://user@host/path, smb://server/share, ftp://host, davs://host):",
            "sftp://",
            "Connect",
            move |uri| {
                if let Some(win) = Self::from_weak(&w) {
                    win.mount_and_open_remote(&uri);
                }
                Ok(())
            },
        );
    }

    fn mount_and_open_remote(&self, raw_uri: &str) {
        match connect_remote_gvfs_uri(raw_uri) {
            Ok(Some(local_gvfs_path)) => {
                self.refresh_sidebar();
                self.navigate_to(VirtualLocation::Filesystem(local_gvfs_path));
            }
            Ok(None) => {
                self.refresh_sidebar();
                self.navigate_to(VirtualLocation::Network);
            }
            Err(err) => {
                show_message_dialog(&self.inner.window, "Remote Connection", &err.to_string());
            }
        }
    }

    pub fn refresh_sidebar(&self) {
        self.inner.sidebar_nav_buttons.borrow_mut().clear();
        clear_box(&self.inner.places_box);
        clear_box(&self.inner.remote_box);
        clear_box(&self.inner.recent_box);
        clear_box(&self.inner.bookmarks_box);
        clear_box(&self.inner.devices_box);

        let active_loc = self.active_location();
        let cfg_root = self
            .inner
            .core
            .paths
            .config_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.inner.core.paths.home_dir.join(".config"));

        // 1. Standard XDG Places (Full-color icons!)
        for place in discover_standard_places(&self.inner.core.paths.home_dir, &cfg_root) {
            self.append_sidebar_nav_entry(
                &self.inner.places_box,
                &place.icon_name,
                &place.label,
                place.location,
                &active_loc,
                None,
            );
        }

        // 2. Remote Network (GVFS)
        self.append_sidebar_nav_entry(
            &self.inner.remote_box,
            "folder-remote",
            "Network",
            VirtualLocation::Network,
            &active_loc,
            None,
        );

        // 3. Recent (Freedesktop `recently-used.xbel` Recent Files + Recent Locations)
        self.append_sidebar_nav_entry(
            &self.inner.recent_box,
            "document-open-recent",
            "Recent Files",
            VirtualLocation::RecentFiles,
            &active_loc,
            None,
        );
        self.append_sidebar_nav_entry(
            &self.inner.recent_box,
            "folder-recent",
            "Recent Locations",
            VirtualLocation::Recent,
            &active_loc,
            None,
        );

        // 4. User Bookmarks
        let bookmarks = self.inner.core.db.list_bookmarks().unwrap_or_default();
        if bookmarks.is_empty() {
            let hint = Label::new(Some("Drag folder here"));
            hint.add_css_class("bx-card-sub");
            hint.set_xalign(0.0);
            hint.set_margin_start(10);
            self.inner.bookmarks_box.append(&hint);
        } else {
            let all_ids: Vec<i64> = bookmarks.iter().map(|b| b.id).collect();
            for (idx, bm) in bookmarks.into_iter().enumerate() {
                let bm_loc = VirtualLocation::Filesystem(PathBuf::from(&bm.path));
                let icon = if bm.icon_name == "folder-symbolic" {
                    "folder"
                } else {
                    &bm.icon_name
                };
                self.append_sidebar_nav_entry(
                    &self.inner.bookmarks_box,
                    icon,
                    &bm.label,
                    bm_loc,
                    &active_loc,
                    Some((bm.id, bm.label.clone(), idx, all_ids.clone())),
                );
            }
        }

        // 5. Storage Partitions & Removable Devices with Dolphin-style Disk Capacity Bars
        let devices = list_mounted_and_removable_devices();
        for dev in devices {
            let dev_card = GtkBox::new(Orientation::Vertical, 2);
            dev_card.add_css_class("bx-device-card");

            let top_row = GtkBox::new(Orientation::Horizontal, 4);
            let icon_name = if dev.is_network_mount {
                "folder-remote"
            } else if dev.is_system_partition {
                "drive-harddisk"
            } else {
                "drive-removable-media"
            };
            let main_btn = build_sidebar_row_button(icon_name, &dev.name);
            main_btn.set_hexpand(true);

            if let Some(ref mp) = dev.mount_path {
                let mp_loc = VirtualLocation::Filesystem(mp.clone());
                if mp_loc == active_loc {
                    main_btn.add_css_class("active-place");
                }
                self.inner
                    .sidebar_nav_buttons
                    .borrow_mut()
                    .push((mp_loc, main_btn.clone()));
                let tip = if dev.total_bytes > 0 {
                    format!(
                        "{} ({})\n{} free of {}",
                        mp.display(),
                        dev.fs_type.as_deref().unwrap_or("volume"),
                        format_bytes(dev.available_bytes),
                        format_bytes(dev.total_bytes)
                    )
                } else {
                    mp.display().to_string()
                };
                main_btn.set_tooltip_text(Some(&tip));
            }

            let mount_path = dev.mount_path.clone();
            let dev_id = dev.uuid_or_id.clone();
            let is_mounted = dev.is_mounted;
            let w_dev = self.downgrade();
            main_btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w_dev) {
                    if let Some(mp) = &mount_path {
                        win.navigate_to(VirtualLocation::Filesystem(mp.clone()));
                    } else if !is_mounted {
                        match mount_unmounted_volume(&dev_id) {
                            Ok(()) => win.refresh_sidebar(),
                            Err(e) => show_message_dialog(
                                &win.inner.window,
                                "Mount Volume",
                                &e.to_string(),
                            ),
                        }
                    }
                }
            });
            top_row.append(&main_btn);

            if dev.can_eject {
                let ej_btn = Button::from_icon_name("media-eject-symbolic");
                ej_btn.add_css_class("bx-tab-btn");
                ej_btn.set_tooltip_text(Some("Eject Device"));
                let uid = dev.uuid_or_id.clone();
                let w_ej = self.downgrade();
                ej_btn.connect_clicked(move |_| {
                    if let Some(win) = Self::from_weak(&w_ej) {
                        if let Err(e) = eject_device_by_name_or_uuid(&uid) {
                            show_message_dialog(&win.inner.window, "Eject", &e.to_string());
                        }
                        win.refresh_sidebar();
                    }
                });
                top_row.append(&ej_btn);
            } else if dev.can_unmount && !dev.is_system_partition {
                if let Some(mp) = dev.mount_path.clone() {
                    let um_btn = Button::from_icon_name("media-eject-symbolic");
                    um_btn.add_css_class("bx-tab-btn");
                    um_btn.set_tooltip_text(Some("Unmount Volume"));
                    let w_um = self.downgrade();
                    um_btn.connect_clicked(move |_| {
                        if let Some(win) = Self::from_weak(&w_um) {
                            if let Err(e) = unmount_device_by_path(&mp) {
                                show_message_dialog(&win.inner.window, "Unmount", &e.to_string());
                            }
                            win.refresh_sidebar();
                        }
                    });
                    top_row.append(&um_btn);
                }
            }

            dev_card.append(&top_row);

            if dev.is_mounted && dev.total_bytes > 0 {
                let meter = ProgressBar::new();
                meter.add_css_class("bx-device-meter");
                meter.set_margin_start(8);
                meter.set_margin_end(8);
                meter.set_fraction(dev.used_fraction());
                dev_card.append(&meter);
            }

            self.inner.devices_box.append(&dev_card);
        }
    }

    fn append_sidebar_nav_entry(
        &self,
        container: &GtkBox,
        icon_name: &str,
        label: &str,
        loc: VirtualLocation,
        active_loc: &VirtualLocation,
        bookmark_meta: Option<(i64, String, usize, Vec<i64>)>,
    ) {
        let row_btn = build_sidebar_row_button(icon_name, label);
        if &loc == active_loc {
            row_btn.add_css_class("active-place");
        }
        self.inner
            .sidebar_nav_buttons
            .borrow_mut()
            .push((loc.clone(), row_btn.clone()));
        let loc_click = loc.clone();
        let w_click = self.downgrade();
        row_btn.connect_clicked(move |_| {
            if let Some(win) = Self::from_weak(&w_click) {
                if win.inner.core.config().folder_open_behavior == FolderOpenBehavior::NewTab {
                    win.new_tab(Some(loc_click.clone()));
                } else {
                    win.navigate_to(loc_click.clone());
                }
            }
        });

        let rc = GestureClick::builder().button(3).build();
        let w_rc = self.downgrade();
        let btn_anchor = row_btn.clone();
        let loc_rc = loc.clone();
        rc.connect_pressed(move |g, _, _, _| {
            g.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(win) = Self::from_weak(&w_rc) {
                win.open_place_context_popover(&btn_anchor, loc_rc.clone(), bookmark_meta.clone());
            }
        });
        row_btn.add_controller(rc);

        match &loc {
            VirtualLocation::Filesystem(dest_dir) if dest_dir.is_dir() => {
                let dt = DropTarget::new(
                    glib::Type::INVALID,
                    gdk::DragAction::COPY | gdk::DragAction::MOVE,
                );
                dt.set_types(&supported_drop_types());
                let w_btn_enter = row_btn.downgrade();
                dt.connect_enter(move |t, _, _| {
                    if let Some(b) = w_btn_enter.upgrade() {
                        b.add_css_class("bx-drop-hover");
                    }
                    if t.current_drop()
                        .is_some_and(|d| d.actions().contains(gdk::DragAction::COPY))
                    {
                        gdk::DragAction::COPY
                    } else {
                        gdk::DragAction::MOVE
                    }
                });
                let w_btn_leave = row_btn.downgrade();
                dt.connect_leave(move |_| {
                    if let Some(b) = w_btn_leave.upgrade() {
                        b.remove_css_class("bx-drop-hover");
                    }
                });
                let dest = dest_dir.clone();
                let w_drop = self.downgrade();
                let w_btn_drop = row_btn.downgrade();
                dt.connect_drop(move |target, val, _, _| {
                    if let Some(b) = w_btn_drop.upgrade() {
                        b.remove_css_class("bx-drop-hover");
                    }
                    let Some(win) = Self::from_weak(&w_drop) else {
                        return false;
                    };
                    let is_move = target
                        .current_drop()
                        .map(|d| {
                            d.actions().contains(gdk::DragAction::MOVE)
                                && !d.actions().contains(gdk::DragAction::COPY)
                        })
                        .unwrap_or(false);
                    let valid = filter_valid_drop_sources(
                        extract_paths_from_drop_value(val),
                        &dest,
                        is_move,
                    );
                    if valid.is_empty() {
                        return false;
                    }
                    let kind = if is_move {
                        TransferOpKind::Move
                    } else {
                        TransferOpKind::Copy
                    };
                    win.enqueue_transfer(kind, valid, Some(dest.clone()), false);
                    true
                });
                row_btn.add_controller(dt);
            }
            VirtualLocation::Trash => {
                let dt = DropTarget::new(
                    glib::Type::INVALID,
                    gdk::DragAction::MOVE | gdk::DragAction::COPY,
                );
                dt.set_types(&supported_drop_types());
                let w_btn_enter = row_btn.downgrade();
                dt.connect_enter(move |_, _, _| {
                    if let Some(b) = w_btn_enter.upgrade() {
                        b.add_css_class("bx-drop-hover");
                    }
                    gdk::DragAction::MOVE
                });
                let w_btn_leave = row_btn.downgrade();
                dt.connect_leave(move |_| {
                    if let Some(b) = w_btn_leave.upgrade() {
                        b.remove_css_class("bx-drop-hover");
                    }
                });
                let w_drop = self.downgrade();
                let w_btn_drop = row_btn.downgrade();
                dt.connect_drop(move |_, val, _, _| {
                    if let Some(b) = w_btn_drop.upgrade() {
                        b.remove_css_class("bx-drop-hover");
                    }
                    let Some(win) = Self::from_weak(&w_drop) else {
                        return false;
                    };
                    let paths = extract_paths_from_drop_value(val);
                    if paths.is_empty() {
                        return false;
                    }
                    win.trash_or_delete_in_trash(paths);
                    true
                });
                row_btn.add_controller(dt);
            }
            _ => {}
        }

        container.append(&row_btn);
    }

    fn open_place_context_popover(
        &self,
        anchor: &Button,
        loc: VirtualLocation,
        bookmark_meta: Option<(i64, String, usize, Vec<i64>)>,
    ) {
        if let Some(prev) = self.inner.sidebar_context_pop.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        let pop = Popover::new();
        pop.set_parent(anchor);

        let vbox = GtkBox::new(Orientation::Vertical, 2);
        vbox.set_margin_top(6);
        vbox.set_margin_bottom(6);
        vbox.set_margin_start(6);
        vbox.set_margin_end(6);

        let add_btn = |text: &str, cb: Box<dyn Fn()>| {
            let b = Button::with_label(text);
            b.add_css_class("bx-place-row");
            let p_c = pop.clone();
            b.connect_clicked(move |_| {
                p_c.popdown();
                cb();
            });
            vbox.append(&b);
        };

        {
            let w = self.downgrade();
            let l = loc.clone();
            add_btn(
                "Open",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.navigate_to(l.clone());
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            let l = loc.clone();
            add_btn(
                "Open in New Tab",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.new_tab(Some(l.clone()));
                    }
                }),
            );
        }
        {
            let w = self.downgrade();
            let l = loc;
            add_btn(
                "Open in Split Pane",
                Box::new(move || {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner
                            .tabs
                            .borrow_mut()
                            .current_tab_mut()
                            .set_split_enabled(true, Some(l.clone()));
                        win.persist_session();
                        win.refresh_all();
                    }
                }),
            );
        }

        if let Some((bm_id, old_label, idx, all_ids)) = bookmark_meta {
            vbox.append(&Separator::new(Orientation::Horizontal));
            {
                let w = self.downgrade();
                add_btn(
                    "Rename Bookmark...",
                    Box::new(move || {
                        if let Some(win) = Self::from_weak(&w) {
                            let w2 = win.downgrade();
                            let core = win.inner.core.clone();
                            show_text_prompt_dialog(
                                &win.inner.window,
                                "Rename Bookmark",
                                "New Bookmark Label:",
                                &old_label,
                                "Save",
                                move |new_lbl| {
                                    core.db
                                        .rename_bookmark(bm_id, &new_lbl)
                                        .map(|_| {
                                            if let Some(win2) = Self::from_weak(&w2) {
                                                win2.refresh_sidebar();
                                            }
                                        })
                                        .map_err(|e| e.to_string())
                                },
                            );
                        }
                    }),
                );
            }
            if idx > 0 {
                let w = self.downgrade();
                let mut reordered = all_ids.clone();
                reordered.swap(idx, idx - 1);
                add_btn(
                    "Move Up",
                    Box::new(move || {
                        if let Some(win) = Self::from_weak(&w) {
                            let _ = win.inner.core.db.reorder_bookmarks(&reordered);
                            win.refresh_sidebar();
                        }
                    }),
                );
            }
            if idx + 1 < all_ids.len() {
                let w = self.downgrade();
                let mut reordered = all_ids;
                reordered.swap(idx, idx + 1);
                add_btn(
                    "Move Down",
                    Box::new(move || {
                        if let Some(win) = Self::from_weak(&w) {
                            let _ = win.inner.core.db.reorder_bookmarks(&reordered);
                            win.refresh_sidebar();
                        }
                    }),
                );
            }
            {
                let w = self.downgrade();
                add_btn(
                    "Remove Bookmark",
                    Box::new(move || {
                        if let Some(win) = Self::from_weak(&w) {
                            let _ = win.inner.core.db.remove_bookmark(bm_id);
                            win.refresh_sidebar();
                        }
                    }),
                );
            }
        }

        pop.set_child(Some(&vbox));
        *self.inner.sidebar_context_pop.borrow_mut() = Some(pop.clone());
        pop.popup();
    }

    pub fn refresh_all(&self) {
        self.inner.dir_cache.borrow_mut().clear();
        self.rebuild_tab_strip();
        self.load_panes_from_current_tab();
        self.sync_split_visuals_and_chrome();
        self.refresh_sidebar();
    }

    fn refresh_navigation_fast(&self) {
        self.rebuild_tab_strip();
        self.load_panes_from_current_tab();
        self.sync_split_visuals_and_chrome();
        self.update_sidebar_active_highlight();
    }

    fn update_sidebar_active_highlight(&self) {
        let active_loc = self.active_location();
        for (loc, btn) in self.inner.sidebar_nav_buttons.borrow().iter() {
            if loc == &active_loc {
                btn.add_css_class("active-place");
            } else {
                btn.remove_css_class("active-place");
            }
        }
    }

    fn refresh_active_pane(&self) {
        self.load_panes_from_current_tab();
        self.sync_split_visuals_and_chrome();
    }

    fn rebuild_tab_strip(&self) {
        clear_box(&self.inner.tab_list_box);
        let (tab_summaries, current_idx) = {
            let tabs = self.inner.tabs.borrow();
            let list: Vec<(usize, String, bool)> = tabs
                .tabs()
                .iter()
                .enumerate()
                .map(|(i, t)| (i, t.title(), t.split_enabled))
                .collect();
            (list, tabs.current_index())
        };
        let total = tab_summaries.len();

        for (idx, title, is_split) in tab_summaries {
            let pill = GtkBox::new(Orientation::Horizontal, 2);
            pill.add_css_class("bx-tab-item");
            if idx == current_idx {
                pill.add_css_class("active-tab");
            }

            let tab_icon = Image::from_icon_name("folder");
            tab_icon.set_pixel_size(14);
            tab_icon.set_margin_start(4);
            pill.append(&tab_icon);

            let label_txt = if is_split {
                format!("{title} [Split]")
            } else {
                title
            };
            let sel_btn = Button::with_label(&label_txt);
            sel_btn.add_css_class("bx-tab-btn");
            {
                let w = self.downgrade();
                sel_btn.connect_clicked(move |_| {
                    if let Some(win) = Self::from_weak(&w) {
                        if win.inner.tabs.borrow_mut().switch_to(idx) {
                            win.persist_session();
                            win.refresh_navigation_fast();
                        }
                    }
                });
            }
            pill.append(&sel_btn);

            if total > 1 {
                let close_btn = Button::from_icon_name("window-close-symbolic");
                close_btn.add_css_class("bx-tab-btn");
                close_btn.set_tooltip_text(Some("Close Tab (Ctrl+W)"));
                let w_c = self.downgrade();
                close_btn.connect_clicked(move |_| {
                    if let Some(win) = Self::from_weak(&w_c) {
                        win.close_tab_index(idx);
                    }
                });
                pill.append(&close_btn);

                let mid_close = GestureClick::builder().button(2).build();
                let w_mid = self.downgrade();
                mid_close.connect_pressed(move |gesture, _, _, _| {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    if let Some(win) = Self::from_weak(&w_mid) {
                        win.close_tab_index(idx);
                    }
                });
                pill.add_controller(mid_close);
            }
            self.inner.tab_list_box.append(&pill);
        }

        // Put `+` New Tab button directly adjacent to the last tab pill (Dolphin/modern browser ergonomics)
        let btn_new_tab = Button::from_icon_name("list-add-symbolic");
        btn_new_tab.add_css_class("bx-tab-btn");
        btn_new_tab.set_tooltip_text(Some("New Tab (Ctrl+T)"));
        {
            let w = self.downgrade();
            btn_new_tab.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.new_tab(None);
                }
            });
        }
        self.inner.tab_list_box.append(&btn_new_tab);
    }

    fn load_panes_from_current_tab(&self) {
        let (pri_loc, sec_loc_opt, split_on, active_which) = {
            let tabs = self.inner.tabs.borrow();
            let cur = tabs.current_tab();
            (
                cur.primary.current().clone(),
                cur.secondary.as_ref().map(|s| s.current().clone()),
                cur.split_enabled,
                cur.active_pane,
            )
        };

        let mut active_hidden = 0usize;
        if let Some(pri_pane) = self.inner.primary_pane.borrow().as_ref() {
            let hidden = self.populate_single_pane(pri_pane, &pri_loc, true);
            if !split_on || active_which == ActivePane::Primary {
                active_hidden = hidden;
            }
        }

        if let Some(sec_pane) = self.inner.secondary_pane.borrow().as_ref() {
            if split_on {
                sec_pane.root.set_visible(true);
                let loc = sec_loc_opt.unwrap_or(pri_loc);
                let hidden = self.populate_single_pane(sec_pane, &loc, false);
                if active_which == ActivePane::Secondary {
                    active_hidden = hidden;
                }
            } else {
                sec_pane.root.set_visible(false);
                *self.inner.secondary_monitor.borrow_mut() = None;
            }
        }

        self.inner.last_hidden_count.set(active_hidden);
    }

    fn populate_single_pane(
        &self,
        pane: &FilePaneView,
        loc: &VirtualLocation,
        is_primary: bool,
    ) -> usize {
        let cfg = self.inner.core.config();
        let sk = self.inner.sort_key.get();
        let so = self.inner.sort_order.get();

        match loc {
            VirtualLocation::Filesystem(dir_path) => {
                self.install_directory_monitor(dir_path, is_primary);
                let dir_mtime = std::fs::metadata(dir_path).and_then(|m| m.modified()).ok();
                let cached_snap = if let Some(mtime) = dir_mtime {
                    self.inner.dir_cache.borrow().get(dir_path).and_then(|c| {
                        if c.dir_mtime == Some(mtime)
                            && c.show_hidden == cfg.show_hidden_files
                            && c.sort_key == sk
                            && c.sort_order == so
                            && c.folders_first == cfg.folders_first
                        {
                            Some(c.snap.clone())
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                let res = if let Some(snap) = cached_snap {
                    Ok(snap)
                } else {
                    match read_directory(dir_path, cfg.show_hidden_files, sk, so, cfg.folders_first)
                    {
                        Ok(snap) => {
                            let mut cache = self.inner.dir_cache.borrow_mut();
                            if cache.len() >= 32 {
                                cache.clear();
                            }
                            cache.insert(
                                dir_path.to_path_buf(),
                                CachedDirSnapshot {
                                    dir_mtime,
                                    show_hidden: cfg.show_hidden_files,
                                    sort_key: sk,
                                    sort_order: so,
                                    folders_first: cfg.folders_first,
                                    snap: snap.clone(),
                                },
                            );
                            Ok(snap)
                        }
                        Err(err) => Err(err),
                    }
                };
                match res {
                    Ok(snap) => {
                        pane.set_entries(loc, &snap.entries, None, None);
                        snap.hidden_omitted
                    }
                    Err(err) => {
                        let msg = format!("Cannot open '{}': {}", dir_path.display(), err);
                        pane.set_entries(loc, &[], Some(&msg), None);
                        0
                    }
                }
            }
            VirtualLocation::Trash => {
                self.clear_pane_monitor(is_primary);
                match list_trash_entries(&self.inner.core.paths.trash_dir) {
                    Ok(mut entries) => {
                        sort_entries(&mut entries, sk, so, cfg.folders_first);
                        pane.set_entries(loc, &entries, None, None);
                    }
                    Err(err) => {
                        let msg = format!("Unable to inspect Trash: {err}");
                        pane.set_entries(loc, &[], Some(&msg), None);
                    }
                }
                0
            }
            VirtualLocation::Recent => {
                self.clear_pane_monitor(is_primary);
                let recs = self
                    .inner
                    .core
                    .db
                    .list_recent_locations(60)
                    .unwrap_or_default();
                let mut entries = Vec::new();
                for rec in recs.into_iter().filter(|r| r.is_dir) {
                    let p = PathBuf::from(&rec.path);
                    if let Ok(mut e) = inspect_path(&p, false) {
                        if !e.is_hidden || cfg.show_hidden_files {
                            e.folder_item_count = files_core::fs_listing::count_dir_items_fast(
                                &p,
                                cfg.show_hidden_files,
                            );
                            entries.push(e);
                        }
                    }
                }
                pane.set_entries(loc, &entries, None, None);
                0
            }
            VirtualLocation::RecentFiles => {
                self.clear_pane_monitor(is_primary);
                let data_root = self
                    .inner
                    .core
                    .paths
                    .data_dir
                    .parent()
                    .unwrap_or(&self.inner.core.paths.home_dir);
                let mut seen = HashSet::new();
                let mut entries = Vec::new();

                for p in parse_freedesktop_recently_used_xbel(data_root, 80) {
                    if seen.insert(p.clone()) {
                        if let Ok(e) = inspect_path(&p, false) {
                            if !e.is_dir && (!e.is_hidden || cfg.show_hidden_files) {
                                entries.push(e);
                            }
                        }
                    }
                }
                for rec in self
                    .inner
                    .core
                    .db
                    .list_recent_locations(60)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| !r.is_dir)
                {
                    let p = PathBuf::from(rec.path);
                    if seen.insert(p.clone()) {
                        if let Ok(e) = inspect_path(&p, false) {
                            if !e.is_hidden || cfg.show_hidden_files {
                                entries.push(e);
                            }
                        }
                    }
                }
                pane.set_entries(loc, &entries, None, None);
                0
            }
            VirtualLocation::Network => {
                self.clear_pane_monitor(is_primary);
                let mut entries = Vec::new();
                for mount in list_active_gvfs_mounts() {
                    if let Some(mp) = mount.mount_path {
                        if let Ok(mut e) = inspect_path(&mp, false) {
                            e.name = mount.name;
                            entries.push(e);
                        }
                    }
                }
                let notice = entries
                    .is_empty()
                    .then_some("No active remote mounts. Click 'Connect to Server...' above to mount SFTP, SMB, FTP, or WebDAV.");
                pane.set_entries(loc, &entries, notice, None);
                0
            }
        }
    }

    fn clear_pane_monitor(&self, is_primary: bool) {
        if is_primary {
            *self.inner.primary_monitor.borrow_mut() = None;
        } else {
            *self.inner.secondary_monitor.borrow_mut() = None;
        }
    }

    fn is_any_pane_in_search_mode(&self) -> bool {
        let pri = self
            .inner
            .primary_pane
            .borrow()
            .as_ref()
            .is_some_and(FilePaneView::is_in_search_mode);
        let sec = self
            .inner
            .secondary_pane
            .borrow()
            .as_ref()
            .is_some_and(FilePaneView::is_in_search_mode);
        pri || sec
    }

    fn install_directory_monitor(&self, dir_path: &Path, is_primary: bool) {
        let gfile = gio::File::for_path(dir_path);
        let monitor = gfile
            .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            .ok();
        if let Some(m) = &monitor {
            let w = self.downgrade();
            m.connect_changed(move |_, _, _, _| {
                let Some(win) = Self::from_weak(&w) else {
                    return;
                };
                if win.inner.monitor_debounce_armed.get() {
                    return;
                }
                win.inner.monitor_debounce_armed.set(true);
                let w_tick = win.downgrade();
                glib::timeout_add_local(Duration::from_millis(280), move || {
                    if let Some(win2) = Self::from_weak(&w_tick) {
                        win2.inner.monitor_debounce_armed.set(false);
                        win2.inner.dir_cache.borrow_mut().clear();
                        if win2.inner.active_search.borrow().is_none()
                            && !win2.is_any_pane_in_search_mode()
                        {
                            win2.load_panes_from_current_tab();
                            win2.update_status_and_disk_bar();
                        }
                    }
                    glib::ControlFlow::Break
                });
            });
        }
        if is_primary {
            *self.inner.primary_monitor.borrow_mut() = monitor;
        } else {
            *self.inner.secondary_monitor.borrow_mut() = monitor;
        }
    }

    fn sync_split_visuals_and_chrome(&self) {
        let (split_on, active_which, can_back, can_fwd, can_up, active_loc) = {
            let tabs = self.inner.tabs.borrow();
            let cur = tabs.current_tab();
            let st = cur.active_pane_state();
            (
                cur.split_enabled,
                cur.active_pane,
                st.can_go_back(),
                st.can_go_forward(),
                st.can_go_up(),
                st.current().clone(),
            )
        };

        if let Some(pri) = self.inner.primary_pane.borrow().as_ref() {
            pri.set_active_visual(active_which == ActivePane::Primary, split_on);
        }
        if let Some(sec) = self.inner.secondary_pane.borrow().as_ref() {
            sec.set_active_visual(active_which == ActivePane::Secondary, split_on);
        }

        self.inner.split_ops_box.set_visible(split_on);
        if split_on {
            self.inner.btn_split.add_css_class("bx-primary-btn");
        } else {
            self.inner.btn_split.remove_css_class("bx-primary-btn");
        }

        self.inner.btn_back.set_sensitive(can_back);
        self.inner.btn_forward.set_sensitive(can_fwd);
        self.inner.btn_up.set_sensitive(can_up);

        self.inner.window.set_title(Some(&format!(
            "{} - BANYUX File Manager",
            active_loc.short_title()
        )));

        self.rebuild_breadcrumbs(&active_loc);
        self.update_status_and_disk_bar();

        let selected = self
            .with_active_pane(|p| p.selected_entries())
            .unwrap_or_default();
        if let Some(first) = selected.first() {
            self.inner
                .info_panel
                .update_for_path(&self.inner.core, &first.path);
        } else {
            self.inner
                .info_panel
                .show_empty_state(Some(&self.inner.core), active_loc.as_filesystem_path());
        }
    }

    fn rebuild_breadcrumbs(&self, loc: &VirtualLocation) {
        clear_box(&self.inner.crumbs_box);
        let segs = build_breadcrumbs(loc, &self.inner.core.paths.home_dir);
        let last_idx = segs.len().saturating_sub(1);

        for (idx, seg) in segs.into_iter().enumerate() {
            if idx > 0 {
                let sep = Label::new(Some(">"));
                sep.add_css_class("bx-muted");
                self.inner.crumbs_box.append(&sep);
            }
            let btn = Button::with_label(&seg.label);
            btn.add_css_class("bx-crumb");
            if idx == last_idx {
                btn.add_css_class("current-crumb");
            }
            let target = seg.target;
            let w = self.downgrade();
            btn.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.navigate_to(target.clone());
                }
            });
            self.inner.crumbs_box.append(&btn);
        }
    }

    fn handle_selection_changed(&self, which: ActivePane, selected: Vec<FileEntry>) {
        let is_active = {
            let mut tabs = self.inner.tabs.borrow_mut();
            let cur = tabs.current_tab_mut();
            let paths: Vec<PathBuf> = selected.iter().map(|e| e.path.clone()).collect();
            match which {
                ActivePane::Primary => cur.primary.selected_paths = paths,
                ActivePane::Secondary => {
                    if let Some(sec) = &mut cur.secondary {
                        sec.selected_paths = paths;
                    }
                }
            }
            !cur.split_enabled || cur.active_pane == which
        };

        if !is_active {
            return;
        }
        if let Some(first) = selected.first() {
            self.inner
                .info_panel
                .update_for_path(&self.inner.core, &first.path);
        } else {
            let loc = self.active_location();
            self.inner
                .info_panel
                .show_empty_state(Some(&self.inner.core), loc.as_filesystem_path());
        }
        self.update_status_and_disk_bar();
    }

    fn update_status_and_disk_bar(&self) {
        let (folders, files, total_bytes) = self
            .with_active_pane(|p| p.folder_and_file_counts())
            .unwrap_or((0, 0, 0));
        let hidden = self.inner.last_hidden_count.get();
        let selected = self
            .with_active_pane(|p| p.selected_entries())
            .unwrap_or_default();

        let mut summary = if files > 0 {
            format!(
                "{folders} folder(s), {files} file(s) ({})",
                format_bytes(total_bytes)
            )
        } else {
            format!("{folders} folder(s)")
        };
        if hidden > 0 {
            summary.push_str(&format!("  [{hidden} hidden]"));
        }

        if !selected.is_empty() {
            let sel_bytes: u64 = selected
                .iter()
                .filter(|e| !e.is_dir)
                .map(|e| e.size_bytes)
                .sum();
            summary.push_str(&format!(
                "  |  {} selected ({})",
                selected.len(),
                format_bytes(sel_bytes)
            ));
        }

        let active_transfers = self.inner.core.transfers.active_count();
        if active_transfers > 0 {
            self.inner
                .btn_transfers
                .set_label(&format!("Transfers ({active_transfers})"));
            summary.push_str(&format!("  |  {active_transfers} active job(s)"));
        } else {
            self.inner.btn_transfers.set_label("Transfers");
        }
        self.inner.status_lbl.set_text(&summary);

        let disk_probe = self
            .active_location()
            .as_filesystem_path()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());
        if let Some(ds) = query_disk_space(&disk_probe) {
            let frac = if ds.total_bytes > 0 {
                (ds.used_bytes as f64 / ds.total_bytes as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.inner.disk_bar.set_fraction(frac);
            self.inner.disk_lbl.set_text(&format!(
                "{} free of {}",
                format_bytes(ds.available_bytes),
                format_bytes(ds.total_bytes)
            ));
            self.inner.disk_bar.set_visible(true);
            self.inner.disk_lbl.set_visible(true);
        } else {
            self.inner.disk_bar.set_visible(false);
            self.inner.disk_lbl.set_visible(false);
        }
    }

    fn activate_file_entry(&self, entry: FileEntry) {
        if matches!(self.active_location(), VirtualLocation::Trash) {
            show_properties_dialog(&self.inner.window, &entry.path, Rc::new(|| {}));
            return;
        }
        if entry.is_broken_symlink {
            show_message_dialog(
                &self.inner.window,
                "Broken Symbolic Link",
                &format!(
                    "'{}' points to a missing target ({}).",
                    entry.name,
                    entry
                        .symlink_target
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "unknown".to_string())
                ),
            );
            return;
        }
        if entry.is_dir {
            let loc = VirtualLocation::Filesystem(entry.path);
            if self.inner.core.config().folder_open_behavior == FolderOpenBehavior::NewTab {
                self.new_tab(Some(loc));
            } else {
                self.navigate_to(loc);
            }
        } else if entry.is_special_file {
            show_message_dialog(
                &self.inner.window,
                "Special Device / FIFO",
                "Special device, socket, and FIFO nodes are not opened directly as documents for safety.",
            );
        } else {
            let _ = self
                .inner
                .core
                .db
                .record_recent_location(&entry.path, false);
            if let Err(e) = open_path_with_default_app(&entry.path) {
                show_message_dialog(&self.inner.window, "Open File", &e.to_string());
            }
        }
    }

    fn execute_context_action(&self, action: PaneContextAction) {
        match action {
            PaneContextAction::Open(entry) => self.activate_file_entry(entry),
            PaneContextAction::OpenWith(entry) => {
                show_open_with_dialog(&self.inner.window, entry.path, entry.mime_type);
            }
            PaneContextAction::OpenInNewTab(loc) => self.new_tab(Some(loc)),
            PaneContextAction::OpenInSplitPane(loc) => {
                self.inner
                    .tabs
                    .borrow_mut()
                    .current_tab_mut()
                    .set_split_enabled(true, Some(loc));
                self.persist_session();
                self.refresh_all();
            }
            PaneContextAction::OpenInTerminal(dir) => {
                let term_cfg = self.inner.core.config().terminal_executable;
                if let Err(e) = open_directory_in_terminal(&dir, term_cfg.as_deref()) {
                    show_message_dialog(&self.inner.window, "Open in Terminal", &e.to_string());
                }
            }
            PaneContextAction::RevealInParent(path) => {
                if let Some(parent) = reveal_parent_directory(&path) {
                    self.inner.search_bar.set_visible(false);
                    self.navigate_to(VirtualLocation::Filesystem(parent));
                }
            }
            PaneContextAction::BookmarkFolder(dir) => self.add_folder_bookmark(&dir),
            PaneContextAction::NewFolder => self.prompt_new_folder(),
            PaneContextAction::NewEmptyFile => self.prompt_new_empty_file(),
            PaneContextAction::NewFromTemplate(kind) => self.prompt_new_from_template(kind),
            PaneContextAction::Cut(paths) => self.set_clipboard(paths, ClipboardMode::Cut),
            PaneContextAction::Copy(paths) => self.set_clipboard(paths, ClipboardMode::Copy),
            PaneContextAction::PasteInto(dest) => self.paste_clipboard_into(dest),
            PaneContextAction::PasteClipboardImage(dest) => self.paste_clipboard_image_into(dest),
            PaneContextAction::Rename(entry) => self.prompt_rename(entry),
            PaneContextAction::BulkRename(paths) => {
                let w_done = self.downgrade();
                show_bulk_rename_dialog(
                    &self.inner.window,
                    paths,
                    Rc::new(move || {
                        if let Some(win) = Self::from_weak(&w_done) {
                            win.refresh_all();
                        }
                    }),
                );
            }
            PaneContextAction::Duplicate(path) => {
                if let Err(e) = duplicate_item(&path) {
                    show_message_dialog(&self.inner.window, "Duplicate", &e.to_string());
                }
                self.refresh_all();
            }
            PaneContextAction::CreateSymlink(entry) => self.prompt_create_symlink(entry),
            PaneContextAction::ToggleExecutable(path, make_exec) => {
                match toggle_executable_bit(&path, make_exec) {
                    Ok(next_mode) => {
                        let flag_lbl = if make_exec { "+x" } else { "-x" };
                        self.inner.status_lbl.set_text(&format!(
                            "Updated executable permission ({flag_lbl}, mode {:04o}).",
                            next_mode & 0o7777
                        ));
                        self.inner.info_panel.invalidate_cache();
                        self.refresh_all();
                    }
                    Err(e) => {
                        show_message_dialog(
                            &self.inner.window,
                            "Executable Permission",
                            &e.to_string(),
                        );
                    }
                }
            }
            PaneContextAction::RunExecutableInTerminal(path) => {
                let term_cfg = self.inner.core.config().terminal_executable;
                if let Err(e) = open_executable_in_terminal(&path, term_cfg.as_deref()) {
                    show_message_dialog(&self.inner.window, "Run in Terminal", &e.to_string());
                }
            }
            PaneContextAction::Compress(paths) => {
                let dest = self
                    .active_location()
                    .as_filesystem_path()
                    .map(Path::to_path_buf)
                    .or_else(|| paths[0].parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());
                let w_done = self.downgrade();
                show_create_archive_dialog(
                    &self.inner.window,
                    self.inner.core.clone(),
                    paths,
                    dest,
                    Rc::new(move || {
                        if let Some(win) = Self::from_weak(&w_done) {
                            win.ensure_transfer_monitor_timer();
                            win.update_status_and_disk_bar();
                        }
                    }),
                );
            }
            PaneContextAction::ExtractHere(archive_path) => {
                let stem = archive_path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "extracted".to_string());
                let clean_stem = stem.strip_suffix(".tar").unwrap_or(&stem);
                let parent = archive_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());
                let out_dir = parent.join(clean_stem);
                self.enqueue_transfer(
                    TransferOpKind::ExtractArchive,
                    vec![archive_path],
                    Some(out_dir),
                    false,
                );
            }
            PaneContextAction::ExtractTo(archive_path) => {
                let parent = archive_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());
                let w_done = self.downgrade();
                show_extract_to_dialog(
                    &self.inner.window,
                    self.inner.core.clone(),
                    archive_path,
                    parent,
                    Rc::new(move || {
                        if let Some(win) = Self::from_weak(&w_done) {
                            win.ensure_transfer_monitor_timer();
                            win.update_status_and_disk_bar();
                        }
                    }),
                );
            }
            PaneContextAction::MoveToTrash(paths) => self.trash_or_delete_in_trash(paths),
            PaneContextAction::DeletePermanently(paths) => {
                self.confirm_and_delete_permanently(paths);
            }
            PaneContextAction::RestoreTrash(entries) => {
                let mut errors = Vec::new();
                for e in entries {
                    if let Some(tid) = e.trash_id {
                        if let Err(err) = restore_from_trash(
                            &self.inner.core.paths.trash_dir,
                            &tid,
                            CollisionPolicy::AutoRename,
                        ) {
                            errors.push(err.to_string());
                        }
                    }
                }
                if !errors.is_empty() {
                    show_message_dialog(
                        &self.inner.window,
                        "Restore from Trash",
                        &errors.join("\n"),
                    );
                }
                self.refresh_all();
            }
            PaneContextAction::EmptyTrash => {
                let w = self.downgrade();
                show_confirm_permanent_delete_dialog(
                    &self.inner.window,
                    "all items currently in the Trash",
                    move || {
                        if let Some(win) = Self::from_weak(&w) {
                            if let Err(e) = empty_trash(&win.inner.core.paths.trash_dir, true) {
                                show_message_dialog(
                                    &win.inner.window,
                                    "Empty Trash",
                                    &e.to_string(),
                                );
                            }
                            win.refresh_all();
                        }
                    },
                );
            }
            PaneContextAction::CopyPaths(paths) => {
                let text = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.copy_text_to_system_clipboard(&text);
            }
            PaneContextAction::CopyUris(paths) => {
                let text = paths
                    .iter()
                    .map(|p| gio::File::for_path(p).uri().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.copy_text_to_system_clipboard(&text);
            }
            PaneContextAction::CustomAction(spec, paths) => {
                let cur_dir = self
                    .active_location()
                    .as_filesystem_path()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());
                if let Err(e) = execute_custom_action(&spec, &paths, &cur_dir) {
                    show_message_dialog(&self.inner.window, &spec.label, &e.to_string());
                }
            }
            PaneContextAction::VerifyChecksums(path) => {
                show_checksum_dialog(&self.inner.window, &path);
            }
            PaneContextAction::Properties(path) => self.open_properties(&path),
            PaneContextAction::SelectAll => {
                self.with_active_pane(|p| p.select_all());
            }
            PaneContextAction::Reload => {
                self.cancel_active_search();
                self.refresh_all();
            }
        }
    }

    fn selected_paths_active(&self) -> Vec<PathBuf> {
        self.with_active_pane(|p| p.selected_paths())
            .unwrap_or_default()
    }

    fn add_folder_bookmark(&self, dir: &Path) {
        let label = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dir.display().to_string());
        if let Err(e) = self.inner.core.db.add_bookmark(&label, dir, "folder") {
            show_message_dialog(&self.inner.window, "Bookmark", &e.to_string());
        } else {
            self.refresh_sidebar();
        }
    }

    fn prompt_new_folder(&self) {
        let Some(cur_dir) = self
            .active_location()
            .as_filesystem_path()
            .map(Path::to_path_buf)
        else {
            return;
        };
        let w = self.downgrade();
        show_text_prompt_dialog(
            &self.inner.window,
            "Create New Folder",
            "Folder Name:",
            "New Folder",
            "Create",
            move |name| {
                create_folder(&cur_dir, &name)
                    .map(|_| {
                        if let Some(win) = Self::from_weak(&w) {
                            win.refresh_all();
                        }
                    })
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn prompt_new_empty_file(&self) {
        self.prompt_new_from_template(FileTemplateKind::Empty);
    }

    fn prompt_new_from_template(&self, kind: FileTemplateKind) {
        let Some(cur_dir) = self
            .active_location()
            .as_filesystem_path()
            .map(Path::to_path_buf)
        else {
            return;
        };
        let (title, initial_name) = match kind {
            FileTemplateKind::Empty => ("Create Empty File", "untitled.txt"),
            FileTemplateKind::ShellScript => ("Create Shell Script", "script.sh"),
            FileTemplateKind::PythonScript => ("Create Python Script", "script.py"),
            FileTemplateKind::Markdown => ("Create Markdown File", "notes.md"),
            FileTemplateKind::Json => ("Create JSON File", "data.json"),
            FileTemplateKind::MukutistWorkflow => ("Create MukutistSh Workflow", "workflow.mkti"),
        };
        let w = self.downgrade();
        show_text_prompt_dialog(
            &self.inner.window,
            title,
            "File Name:",
            initial_name,
            "Create",
            move |name| {
                if kind == FileTemplateKind::Empty {
                    create_empty_file(&cur_dir, &name)
                } else {
                    create_file_from_template(&cur_dir, &name, kind)
                }
                .map(|created| {
                    if let Some(win) = Self::from_weak(&w) {
                        win.inner.status_lbl.set_text(&format!(
                            "Created {}",
                            created
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| created.display().to_string())
                        ));
                        win.refresh_all();
                    }
                })
                .map_err(|e| e.to_string())
            },
        );
    }

    fn prompt_rename(&self, entry: FileEntry) {
        let path = entry.path.clone();
        let w = self.downgrade();
        show_text_prompt_dialog(
            &self.inner.window,
            "Rename Item",
            "New Name:",
            &entry.name,
            "Rename",
            move |new_name| {
                rename_item(&path, &new_name)
                    .map(|_| {
                        if let Some(win) = Self::from_weak(&w) {
                            win.inner.info_panel.invalidate_cache();
                            win.refresh_all();
                        }
                    })
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn prompt_create_symlink(&self, entry: FileEntry) {
        let Some(parent) = entry.path.parent().map(Path::to_path_buf) else {
            return;
        };
        let target = entry.path.clone();
        let default_link = format!("{}_link", entry.name);
        let w = self.downgrade();
        show_text_prompt_dialog(
            &self.inner.window,
            "Create Symbolic Link",
            &format!("Link name in {}:", parent.display()),
            &default_link,
            "Create Link",
            move |name| {
                if name.trim().is_empty() || name.contains('/') {
                    return Err("Enter a valid link filename without '/'.".into());
                }
                let link_path = parent.join(name.trim());
                create_symbolic_link(&target, &link_path)
                    .map(|_| {
                        if let Some(win) = Self::from_weak(&w) {
                            win.refresh_all();
                        }
                    })
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn open_properties(&self, path: &Path) {
        let w = self.downgrade();
        show_properties_dialog(
            &self.inner.window,
            path,
            Rc::new(move || {
                if let Some(win) = Self::from_weak(&w) {
                    win.inner.info_panel.invalidate_cache();
                    win.refresh_all();
                }
            }),
        );
    }

    fn open_current_in_terminal(&self) {
        let Some(dir) = self
            .active_location()
            .as_filesystem_path()
            .map(Path::to_path_buf)
        else {
            show_message_dialog(
                &self.inner.window,
                "Open in Terminal",
                "Virtual locations cannot be opened directly in a shell terminal.",
            );
            return;
        };
        let term_cfg = self.inner.core.config().terminal_executable;
        if let Err(e) = open_directory_in_terminal(&dir, term_cfg.as_deref()) {
            show_message_dialog(&self.inner.window, "Open in Terminal", &e.to_string());
        }
    }

    fn set_clipboard(&self, paths: Vec<PathBuf>, mode: ClipboardMode) {
        if let Some(display) = gdk::Display::default() {
            if let Some(provider) =
                build_clipboard_files_provider(&paths, mode == ClipboardMode::Cut)
            {
                let _ = display.clipboard().set_content(Some(&provider));
            }
        }
        let count = paths.len();
        let verb = match mode {
            ClipboardMode::Copy => "Copied",
            ClipboardMode::Cut => "Cut",
        };
        *self.inner.clipboard.borrow_mut() = InternalClipboard {
            paths,
            mode: Some(mode),
        };
        self.inner
            .status_lbl
            .set_text(&format!("{verb} {count} item(s) to clipboard."));
    }

    fn paste_clipboard_into(&self, dest_dir: PathBuf) {
        let is_local_clip = gdk::Display::default()
            .map(|d| d.clipboard().is_local())
            .unwrap_or(true);
        if is_local_clip {
            let local_pair = {
                let mut clip = self.inner.clipboard.borrow_mut();
                if let Some(m) = clip.mode.clone() {
                    if !clip.paths.is_empty() {
                        let p = clip.paths.clone();
                        if m == ClipboardMode::Cut {
                            clip.paths.clear();
                            clip.mode = None;
                        }
                        Some((p, m))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some((paths, mode)) = local_pair {
                let kind = match mode {
                    ClipboardMode::Copy => TransferOpKind::Copy,
                    ClipboardMode::Cut => TransferOpKind::Move,
                };
                self.enqueue_transfer(kind, paths, Some(dest_dir), false);
                return;
            }
        }

        let Some(display) = gdk::Display::default() else {
            return;
        };
        let clipboard = display.clipboard();
        let formats = clipboard.formats();
        let w = self.downgrade();

        if formats.contain_mime_type("x-special/gnome-copied-files") {
            glib::MainContext::default().spawn_local(async move {
                if let Ok((stream, _)) = clipboard
                    .read_future(&["x-special/gnome-copied-files"], glib::Priority::DEFAULT)
                    .await
                {
                    if let Ok(bytes) = stream
                        .read_bytes_future(1024 * 1024, glib::Priority::DEFAULT)
                        .await
                    {
                        if let Some((is_cut, paths)) = parse_gnome_copied_files(bytes.as_ref()) {
                            if let Some(win) = Self::from_weak(&w) {
                                let kind = if is_cut {
                                    TransferOpKind::Move
                                } else {
                                    TransferOpKind::Copy
                                };
                                win.enqueue_transfer(kind, paths, Some(dest_dir), false);
                            }
                        }
                    }
                }
            });
        } else if formats.contains_type(gdk::FileList::static_type()) {
            glib::MainContext::default().spawn_local(async move {
                if let Ok(val) = clipboard
                    .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                    .await
                {
                    if let Ok(fl) = val.get::<gdk::FileList>() {
                        let paths: Vec<PathBuf> =
                            fl.files().into_iter().filter_map(|f| f.path()).collect();
                        if !paths.is_empty() {
                            if let Some(win) = Self::from_weak(&w) {
                                win.enqueue_transfer(
                                    TransferOpKind::Copy,
                                    paths,
                                    Some(dest_dir),
                                    false,
                                );
                            }
                        }
                    }
                }
            });
        } else if formats.contain_mime_type("text/uri-list") {
            glib::MainContext::default().spawn_local(async move {
                if let Ok((stream, _)) = clipboard
                    .read_future(&["text/uri-list"], glib::Priority::DEFAULT)
                    .await
                {
                    if let Ok(bytes) = stream
                        .read_bytes_future(1024 * 1024, glib::Priority::DEFAULT)
                        .await
                    {
                        if let Ok(text) = std::str::from_utf8(bytes.as_ref()) {
                            let paths = parse_uri_or_path_lines(text);
                            if !paths.is_empty() {
                                if let Some(win) = Self::from_weak(&w) {
                                    win.enqueue_transfer(
                                        TransferOpKind::Copy,
                                        paths,
                                        Some(dest_dir),
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }
            });
        } else if formats.contains_type(gdk::Texture::static_type())
            || formats.contain_mime_type("image/png")
            || formats.contain_mime_type("image/jpeg")
        {
            self.paste_clipboard_image_into(dest_dir);
        }
    }

    fn paste_clipboard_image_into(&self, dest_dir: PathBuf) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let clipboard = display.clipboard();
        let w = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Some(win) = Self::from_weak(&w) else {
                return;
            };
            match clipboard.read_texture_future().await {
                Ok(Some(tex)) => match save_texture_to_png_file(&tex, &dest_dir) {
                    Ok(saved_path) => {
                        let fname = saved_path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| saved_path.display().to_string());
                        win.inner
                            .status_lbl
                            .set_text(&format!("Saved clipboard image as {fname}"));
                        win.refresh_all();
                    }
                    Err(e) => {
                        show_message_dialog(&win.inner.window, "Paste Clipboard Image", &e);
                    }
                },
                Ok(None) => {
                    show_message_dialog(
                        &win.inner.window,
                        "Paste Clipboard Image",
                        "No image found on the system clipboard.",
                    );
                }
                Err(e) => {
                    show_message_dialog(
                        &win.inner.window,
                        "Paste Clipboard Image",
                        &e.to_string(),
                    );
                }
            }
        });
    }

    fn copy_text_to_system_clipboard(&self, text: &str) {
        if let Some(display) = gdk::Display::default() {
            display.clipboard().set_text(text);
        }
    }

    fn transfer_selection_to_opposite_pane(&self, kind: TransferOpKind) {
        let paths = self.selected_paths_active();
        if paths.is_empty() {
            return;
        }
        let target_dir = self
            .inner
            .tabs
            .borrow()
            .current_tab()
            .inactive_pane_location()
            .and_then(|l| l.as_filesystem_path().map(Path::to_path_buf));
        let Some(dest) = target_dir else {
            show_message_dialog(
                &self.inner.window,
                "Split Transfer",
                "The opposite split pane is not currently showing a writable filesystem folder.",
            );
            return;
        };
        self.enqueue_transfer(kind, paths, Some(dest), false);
    }

    fn trash_or_delete_in_trash(&self, paths: Vec<PathBuf>) {
        if matches!(self.active_location(), VirtualLocation::Trash) {
            self.confirm_and_delete_permanently(paths);
            return;
        }
        if self.inner.core.config().confirm_trash {
            let summary = format!("{} item(s) to Trash", paths.len());
            let w = self.downgrade();
            show_confirm_move_to_trash_dialog(&self.inner.window, &summary, move || {
                if let Some(win) = Self::from_weak(&w) {
                    win.enqueue_transfer(TransferOpKind::Trash, paths.clone(), None, false);
                }
            });
        } else {
            self.enqueue_transfer(TransferOpKind::Trash, paths, None, false);
        }
    }

    fn confirm_and_delete_permanently(&self, paths: Vec<PathBuf>) {
        let in_trash = matches!(self.active_location(), VirtualLocation::Trash);
        let trash_entries = if in_trash {
            self.with_active_pane(|p| p.selected_entries())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let summary = format!("{} selected item(s)", paths.len());
        let w = self.downgrade();
        show_confirm_permanent_delete_dialog(&self.inner.window, &summary, move || {
            let Some(win) = Self::from_weak(&w) else {
                return;
            };
            if in_trash {
                for item in &trash_entries {
                    if let Some(tid) = &item.trash_id {
                        let _ = delete_trash_item_permanently(
                            &win.inner.core.paths.trash_dir,
                            tid,
                            true,
                        );
                    }
                }
                win.refresh_all();
            } else {
                win.enqueue_transfer(TransferOpKind::PermanentDelete, paths.clone(), None, true);
            }
        });
    }

    fn enqueue_transfer(
        &self,
        kind: TransferOpKind,
        sources: Vec<PathBuf>,
        destination_dir: Option<PathBuf>,
        confirmed_permanent: bool,
    ) {
        if sources.is_empty() {
            return;
        }
        self.inner.core.transfers.enqueue(TransferRequest {
            kind,
            sources,
            destination_dir,
            collision: CollisionPolicy::AutoRename,
            confirmed_permanent,
        });
        self.ensure_transfer_monitor_timer();
        self.update_status_and_disk_bar();
    }

    fn ensure_transfer_monitor_timer(&self) {
        if self.inner.transfer_timer_running.get() {
            return;
        }
        self.inner.transfer_timer_running.set(true);
        let w = self.downgrade();
        glib::timeout_add_local(Duration::from_millis(120), move || {
            let Some(win) = Self::from_weak(&w) else {
                return glib::ControlFlow::Break;
            };
            let active = win.inner.core.transfers.active_count();
            win.update_status_and_disk_bar();
            if active == 0 {
                win.inner.transfer_timer_running.set(false);
                win.refresh_all();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    fn toggle_sidebar(&self) {
        let mut cfg = self.inner.core.config();
        cfg.show_sidebar = !cfg.show_sidebar;
        let _ = self.inner.core.update_config(cfg.clone());
        self.inner.sidebar_scroll.set_visible(cfg.show_sidebar);
    }

    fn toggle_info_panel(&self) {
        let next = !self.inner.info_panel.root.is_visible();
        self.inner.info_panel.root.set_visible(next);
        if next {
            self.inner.btn_info.add_css_class("bx-primary-btn");
        } else {
            self.inner.btn_info.remove_css_class("bx-primary-btn");
        }
    }

    fn toggle_hidden_files(&self) {
        let mut cfg = self.inner.core.config();
        cfg.show_hidden_files = !cfg.show_hidden_files;
        let _ = self.inner.core.update_config(cfg);
        self.refresh_all();
    }

    fn toggle_search_bar(&self) {
        let next = !self.inner.search_bar.is_visible();
        self.inner.search_bar.set_visible(next);
        if next {
            self.inner.search_entry.grab_focus();
        } else {
            self.cancel_active_search();
            self.refresh_active_pane();
        }
    }

    fn adjust_icon_zoom(&self, delta: i32) {
        let cur = self.inner.core.config().icon_size_px as i32;
        self.set_icon_zoom((cur + delta).clamp(32, 128) as u32);
    }

    fn set_icon_zoom(&self, px: u32) {
        let mut cfg = self.inner.core.config();
        cfg.icon_size_px = px.clamp(32, 128);
        if let Ok(clean) = self.inner.core.update_config(cfg) {
            if let Some(p) = self.inner.primary_pane.borrow().as_ref() {
                p.apply_preferences(clean.click_activation, clean.icon_size_px);
            }
            if let Some(s) = self.inner.secondary_pane.borrow().as_ref() {
                s.apply_preferences(clean.click_activation, clean.icon_size_px);
            }
            self.refresh_all();
        }
    }

    fn apply_updated_config(&self) {
        let cfg = self.inner.core.config();
        apply_theme(cfg.theme);
        self.inner.sidebar_scroll.set_visible(cfg.show_sidebar);
        self.inner.toolbar_box.set_visible(cfg.show_toolbar);
        self.inner.info_panel.root.set_visible(cfg.show_info_panel);
        if cfg.show_info_panel {
            self.inner.btn_info.add_css_class("bx-primary-btn");
        } else {
            self.inner.btn_info.remove_css_class("bx-primary-btn");
        }
        self.inner.info_panel.invalidate_cache();
        self.inner
            .search_index_cb
            .set_active(cfg.enable_search_index);
        if let Some(p) = self.inner.primary_pane.borrow().as_ref() {
            p.apply_preferences(cfg.click_activation, cfg.icon_size_px);
        }
        if let Some(s) = self.inner.secondary_pane.borrow().as_ref() {
            s.apply_preferences(cfg.click_activation, cfg.icon_size_px);
        }
        self.refresh_all();
    }

    fn cancel_active_search(&self) {
        if let Some(handle) = self.inner.active_search.borrow_mut().take() {
            handle.cancel();
        }
    }

    fn start_async_search(&self) {
        self.cancel_active_search();
        let base_dir = self
            .active_location()
            .as_filesystem_path()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());

        let scope_sel = self.inner.search_scope_dd.selected();
        if scope_sel == 3 {
            let w = self.downgrade();
            show_text_prompt_dialog(
                &self.inner.window,
                "Search Custom Directory",
                "Enter directory path to search recursively:",
                &base_dir.display().to_string(),
                "Search",
                move |dir_str| {
                    let p = PathBuf::from(dir_str.trim());
                    if !p.is_dir() {
                        return Err("Path is not an accessible directory.".into());
                    }
                    if let Some(win) = Self::from_weak(&w) {
                        win.launch_search_with_scope(SearchScope::CustomLocation(p));
                    }
                    Ok(())
                },
            );
            return;
        }

        let scope = match scope_sel {
            1 => SearchScope::CurrentDirectory(base_dir),
            2 => SearchScope::Home(self.inner.core.paths.home_dir.clone()),
            _ => SearchScope::Recursive(base_dir),
        };
        self.launch_search_with_scope(scope);
    }

    fn launch_search_with_scope(&self, scope: SearchScope) {
        let cfg = self.inner.core.config();
        let ext_txt = self.inner.search_ext_entry.text().trim().to_string();
        let content_txt = self.inner.search_content_entry.text().trim().to_string();
        let tag_txt = self.inner.search_tag_entry.text().trim().to_string();

        let type_filter = match self.inner.search_type_dd.selected() {
            1 => SearchTypeFilter::Folders,
            2 => SearchTypeFilter::Files,
            3 => SearchTypeFilter::Images,
            4 => SearchTypeFilter::Documents,
            5 => SearchTypeFilter::Audio,
            6 => SearchTypeFilter::Video,
            7 => SearchTypeFilter::Archives,
            8 => SearchTypeFilter::Code,
            _ => SearchTypeFilter::Any,
        };
        let min_size_bytes = match self.inner.search_size_dd.selected() {
            1 => Some(100 * 1024),
            2 => Some(1024 * 1024),
            3 => Some(10 * 1024 * 1024),
            4 => Some(100 * 1024 * 1024),
            _ => None,
        };
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let modified_after_epoch = match self.inner.search_date_dd.selected() {
            1 => Some(now_secs - 86_400),
            2 => Some(now_secs - 7 * 86_400),
            3 => Some(now_secs - 30 * 86_400),
            _ => None,
        };

        let query = SearchQuery {
            scope,
            name_contains: self.inner.search_entry.text().to_string(),
            extension: (!ext_txt.is_empty()).then_some(ext_txt),
            content_contains: (!content_txt.is_empty()).then_some(content_txt),
            tag_filter: (!tag_txt.is_empty()).then_some(tag_txt),
            min_rating: None,
            type_filter,
            min_size_bytes,
            max_size_bytes: None,
            modified_after_epoch,
            include_hidden: cfg.show_hidden_files,
            max_results: cfg.search_max_results,
            sort_key: self.inner.sort_key.get(),
            sort_order: self.inner.sort_order.get(),
            use_index_backend: self.inner.search_index_cb.is_active(),
            db: Some(self.inner.core.db.clone()),
        };

        let handle = spawn_search(query);
        *self.inner.active_search.borrow_mut() = Some(handle.clone());

        let w = self.downgrade();
        glib::timeout_add_local(Duration::from_millis(75), move || {
            let Some(win) = Self::from_weak(&w) else {
                return glib::ControlFlow::Break;
            };
            if win.inner.active_search.borrow().is_none() {
                return glib::ControlFlow::Break;
            }

            let snap = handle.snapshot();
            let loc = win.active_location();
            let backend = if snap.backend_used.is_empty() {
                "Filesystem Walk"
            } else {
                &snap.backend_used
            };
            let status_txt = if snap.finished {
                if snap.cancelled {
                    format!(
                        "Search cancelled ({backend}): {} match(es)",
                        snap.results.len()
                    )
                } else {
                    format!(
                        "Search complete ({backend}): {} match(es)",
                        snap.results.len()
                    )
                }
            } else {
                format!("Searching ({backend})... {} match(es)", snap.results.len())
            };

            let notice = (!snap.errors.is_empty() && snap.results.is_empty())
                .then(|| snap.errors[0].as_str());
            win.with_active_pane(|pane| {
                pane.set_entries(&loc, &snap.results, notice, Some(&status_txt));
            });
            win.update_status_and_disk_bar();

            if snap.finished {
                *win.inner.active_search.borrow_mut() = None;
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

fn build_sidebar_row_button(icon_name: &str, label: &str) -> Button {
    let btn = Button::new();
    btn.add_css_class("bx-place-row");
    let row = GtkBox::new(Orientation::Horizontal, 6);
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    let lbl = Label::new(Some(label));
    lbl.set_xalign(0.0);
    lbl.set_width_chars(1);
    lbl.set_max_width_chars(14);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&icon);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}

fn build_popover_menu_button(icon_name: &str, label: &str) -> Button {
    let btn = Button::new();
    btn.add_css_class("bx-place-row");
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    let lbl = Label::new(Some(label));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    row.append(&icon);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}
