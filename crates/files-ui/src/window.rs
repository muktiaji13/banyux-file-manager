// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Main BANYUX File Manager Window: Dolphin-inspired dual-pane split view,
// multi-tab workspace, hybrid breadcrumb/path bar, configurable Places & Devices
// sidebar, async filtered search, transfer queue monitor, and keyboard workflow.

use crate::dialogs::{
    show_bulk_rename_dialog, show_confirm_permanent_delete_dialog, show_create_archive_dialog,
    show_extract_to_dialog, show_message_dialog, show_open_with_dialog, show_properties_dialog,
    show_settings_window, show_text_prompt_dialog,
};
use crate::pane_view::{FilePaneView, PaneCallbacks, PaneContextAction};
use crate::panels::{build_transfer_queue_popover, clear_box, InfoPreviewPanel};
use crate::theme::apply_theme;
use files_core::archive::extract_archive;
use files_core::config::{FolderOpenBehavior, SortKey, SortOrder, ViewMode};
use files_core::desktop::{
    discover_standard_places, eject_device_by_name_or_uuid, execute_custom_action,
    list_mounted_and_removable_devices, mount_unmounted_volume, open_directory_in_terminal,
    open_path_with_default_app, unmount_device_by_path,
};
use files_core::fs_listing::{
    format_bytes, inspect_path, query_disk_space, read_directory, sort_entries, FileEntry,
};
use files_core::navigation::{
    build_breadcrumbs, parse_location_input, ActivePane, VirtualLocation, WorkspaceTabs,
};
use files_core::ops::{
    create_empty_file, create_folder, create_symbolic_link, duplicate_item, rename_item,
    CollisionPolicy,
};
use files_core::search::{
    reveal_parent_directory, spawn_search, SearchHandle, SearchQuery, SearchScope, SearchTypeFilter,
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
    Application, ApplicationWindow, Box as GtkBox, Button, DropDown, DropTarget, Entry,
    EventControllerKey, GestureClick, HeaderBar, Image, Label, Orientation, Paned, PolicyType,
    Popover, ProgressBar, ScrolledWindow, Separator, Stack,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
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

    // Top chrome & bars
    tab_list_box: GtkBox,
    toolbar_box: GtkBox,
    btn_back: Button,
    btn_forward: Button,
    btn_up: Button,
    btn_split: Button,
    btn_hidden: Button,
    btn_info: Button,
    btn_transfers: Button,
    split_ops_box: GtkBox,
    location_stack: Stack,
    crumbs_box: GtkBox,
    location_entry: Entry,
    view_mode_dd: DropDown,
    sort_key_dd: DropDown,
    sort_order_btn: Button,
    syncing_controls: Cell<bool>,

    // Search bar
    search_bar: GtkBox,
    search_entry: Entry,
    search_ext_entry: Entry,
    search_scope_dd: DropDown,
    search_type_dd: DropDown,
    search_size_dd: DropDown,
    search_date_dd: DropDown,
    active_search: RefCell<Option<SearchHandle>>,

    // Main workspace
    sidebar_scroll: ScrolledWindow,
    places_box: GtkBox,
    bookmarks_box: GtkBox,
    devices_box: GtkBox,
    sidebar_context_pop: RefCell<Option<Popover>>,
    split_paned: Paned,
    primary_pane: RefCell<Option<FilePaneView>>,
    secondary_pane: RefCell<Option<FilePaneView>>,
    info_panel: InfoPreviewPanel,

    // Live directory monitors (cancelled cleanly on navigation)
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

        let window = ApplicationWindow::builder()
            .application(app)
            .title("BANYUX File Manager")
            .default_width(1280)
            .default_height(740)
            .build();
        window.set_size_request(920, 560);
        window.add_css_class("bx-files-window");

        // HeaderBar
        let header = HeaderBar::new();
        header.add_css_class("bx-headerbar");
        header.set_show_title_buttons(true);

        let brand_lbl = Label::new(Some("BANYUX FILES"));
        brand_lbl.add_css_class("bx-brand-badge");
        header.pack_start(&brand_lbl);

        let btn_sidebar_toggle = Button::from_icon_name("sidebar-show-symbolic");
        btn_sidebar_toggle.set_tooltip_text(Some("Toggle Places Sidebar (F9)"));
        header.pack_start(&btn_sidebar_toggle);

        let btn_new_folder = Button::from_icon_name("folder-new-symbolic");
        btn_new_folder.set_tooltip_text(Some("Create New Folder (Ctrl+Shift+N)"));
        header.pack_start(&btn_new_folder);

        let btn_settings = Button::from_icon_name("emblem-system-symbolic");
        btn_settings.set_tooltip_text(Some("Settings"));
        header.pack_end(&btn_settings);

        let btn_info = Button::from_icon_name("dialog-information-symbolic");
        btn_info.set_tooltip_text(Some("Toggle Information & Preview Panel (F11)"));
        header.pack_end(&btn_info);

        let btn_hidden = Button::from_icon_name("view-reveal-symbolic");
        btn_hidden.set_tooltip_text(Some("Toggle Hidden Dotfiles (Ctrl+H)"));
        header.pack_end(&btn_hidden);

        let btn_transfers = Button::with_label("Transfers");
        btn_transfers.set_tooltip_text(Some("Transfer Queue & Operation History"));
        header.pack_end(&btn_transfers);

        let btn_search_toggle = Button::from_icon_name("system-search-symbolic");
        btn_search_toggle.set_tooltip_text(Some("Search Files (Ctrl+F)"));
        header.pack_end(&btn_search_toggle);

        let btn_split = Button::with_label("Split (F3)");
        btn_split.set_tooltip_text(Some("Toggle Dual-Pane Split View (F3)"));
        header.pack_end(&btn_split);

        window.set_titlebar(Some(&header));

        let root_vbox = GtkBox::new(Orientation::Vertical, 0);

        // Tab Strip
        let tab_strip = GtkBox::new(Orientation::Horizontal, 6);
        tab_strip.add_css_class("bx-tab-strip");

        let tab_scroller = ScrolledWindow::new();
        tab_scroller.set_hexpand(true);
        tab_scroller.set_policy(PolicyType::Automatic, PolicyType::Never);
        let tab_list_box = GtkBox::new(Orientation::Horizontal, 4);
        tab_scroller.set_child(Some(&tab_list_box));
        tab_strip.append(&tab_scroller);

        let btn_new_tab = Button::from_icon_name("list-add-symbolic");
        btn_new_tab.set_tooltip_text(Some("New Tab (Ctrl+T)"));
        let btn_dup_tab = Button::from_icon_name("tab-new-symbolic");
        btn_dup_tab.set_tooltip_text(Some("Duplicate Current Tab"));
        let btn_reopen_tab = Button::from_icon_name("edit-undo-symbolic");
        btn_reopen_tab.set_tooltip_text(Some("Reopen Closed Tab (Ctrl+Shift+T)"));
        tab_strip.append(&btn_new_tab);
        tab_strip.append(&btn_dup_tab);
        tab_strip.append(&btn_reopen_tab);
        root_vbox.append(&tab_strip);

        // Navigation & Location Toolbar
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
        let btn_home = Button::from_icon_name("user-home-symbolic");
        btn_home.set_tooltip_text(Some("Home Folder (Alt+Home)"));

        toolbar_box.append(&btn_back);
        toolbar_box.append(&btn_forward);
        toolbar_box.append(&btn_up);
        toolbar_box.append(&btn_reload);
        toolbar_box.append(&btn_home);

        // Hybrid Breadcrumb + Editable Location Bar
        let loc_capsule = GtkBox::new(Orientation::Horizontal, 4);
        loc_capsule.add_css_class("bx-location-capsule");
        loc_capsule.set_hexpand(true);

        let location_stack = Stack::new();
        location_stack.set_hexpand(true);

        let crumbs_scroll = ScrolledWindow::new();
        crumbs_scroll.set_hexpand(true);
        crumbs_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
        let crumbs_box = GtkBox::new(Orientation::Horizontal, 2);
        crumbs_scroll.set_child(Some(&crumbs_box));

        let location_entry = Entry::new();
        location_entry.set_hexpand(true);
        location_entry.set_placeholder_text(Some(
            "Enter path, ~/folder, file://, trash://, or recent://",
        ));

        location_stack.add_named(&crumbs_scroll, Some("crumbs"));
        location_stack.add_named(&location_entry, Some("entry"));
        location_stack.set_visible_child_name("crumbs");
        loc_capsule.append(&location_stack);

        let btn_edit_path = Button::from_icon_name("document-edit-symbolic");
        btn_edit_path.set_tooltip_text(Some("Edit Location Path (Ctrl+L)"));
        loc_capsule.append(&btn_edit_path);
        toolbar_box.append(&loc_capsule);

        // Split-Pane Quick Transfer Controls
        let split_ops_box = GtkBox::new(Orientation::Horizontal, 4);
        split_ops_box.set_visible(false);
        let btn_copy_split = Button::with_label("Copy -> Split");
        btn_copy_split.set_tooltip_text(Some("Copy selected items to opposite split pane (F5)"));
        let btn_move_split = Button::with_label("Move -> Split");
        btn_move_split.set_tooltip_text(Some("Move selected items to opposite split pane (F6)"));
        split_ops_box.append(&btn_copy_split);
        split_ops_box.append(&btn_move_split);
        toolbar_box.append(&split_ops_box);

        // View Mode & Sort Controls
        let view_mode_dd = DropDown::from_strings(&["Details", "Icons", "Compact"]);
        view_mode_dd.set_tooltip_text(Some(
            "View Mode (Ctrl+1 Icons, Ctrl+2 Compact, Ctrl+3 Details)",
        ));
        view_mode_dd.set_selected(match cfg.default_view_mode {
            ViewMode::Details => 0,
            ViewMode::Icons => 1,
            ViewMode::Compact => 2,
        });

        let sort_key_dd =
            DropDown::from_strings(&["Sort: Name", "Sort: Size", "Sort: Type", "Sort: Modified"]);
        sort_key_dd.set_selected(match cfg.default_sort_key {
            SortKey::Name => 0,
            SortKey::Size => 1,
            SortKey::Type => 2,
            SortKey::Modified => 3,
        });

        let sort_order_btn = Button::with_label(match cfg.default_sort_order {
            SortOrder::Ascending => "Asc",
            SortOrder::Descending => "Desc",
        });
        sort_order_btn.set_tooltip_text(Some("Toggle Ascending / Descending Sort Order"));

        let btn_terminal = Button::from_icon_name("utilities-terminal-symbolic");
        btn_terminal.set_tooltip_text(Some("Open Current Folder in Terminal (F4)"));

        toolbar_box.append(&view_mode_dd);
        toolbar_box.append(&sort_key_dd);
        toolbar_box.append(&sort_order_btn);
        toolbar_box.append(&btn_terminal);
        root_vbox.append(&toolbar_box);

        // Collapsible Async Search Bar
        let search_bar = GtkBox::new(Orientation::Horizontal, 6);
        search_bar.add_css_class("bx-search-bar");
        search_bar.set_visible(false);

        let search_entry = Entry::new();
        search_entry.set_hexpand(true);
        search_entry.set_placeholder_text(Some("Search filename..."));

        let search_ext_entry = Entry::new();
        search_ext_entry.set_width_chars(7);
        search_ext_entry.set_placeholder_text(Some("ext"));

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

        let btn_run_search = Button::with_label("Search");
        btn_run_search.add_css_class("bx-primary-btn");
        let btn_stop_search = Button::with_label("Stop");
        btn_stop_search.add_css_class("bx-danger-btn");
        let btn_close_search = Button::from_icon_name("window-close-symbolic");

        search_bar.append(&search_entry);
        search_bar.append(&search_ext_entry);
        search_bar.append(&search_scope_dd);
        search_bar.append(&search_type_dd);
        search_bar.append(&search_size_dd);
        search_bar.append(&search_date_dd);
        search_bar.append(&btn_run_search);
        search_bar.append(&btn_stop_search);
        search_bar.append(&btn_close_search);
        root_vbox.append(&search_bar);

        // Main Workspace Row: [Sidebar] | [Dual-Pane Split Paned] | [Info & Preview Panel]
        let workspace_row = GtkBox::new(Orientation::Horizontal, 0);
        workspace_row.set_hexpand(true);
        workspace_row.set_vexpand(true);

        // Sidebar
        let sidebar_scroll = ScrolledWindow::new();
        sidebar_scroll.set_width_request(205);
        sidebar_scroll.set_vexpand(true);
        sidebar_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        sidebar_scroll.set_visible(cfg.show_sidebar);

        let sidebar_vbox = GtkBox::new(Orientation::Vertical, 4);
        sidebar_vbox.add_css_class("bx-sidebar");

        let places_title = Label::new(Some("PLACES"));
        places_title.add_css_class("bx-section-title");
        places_title.set_xalign(0.0);
        let places_box = GtkBox::new(Orientation::Vertical, 2);

        let bm_hdr = GtkBox::new(Orientation::Horizontal, 4);
        let bm_title = Label::new(Some("BOOKMARKS"));
        bm_title.add_css_class("bx-section-title");
        bm_title.set_xalign(0.0);
        bm_title.set_hexpand(true);
        let btn_add_bookmark = Button::from_icon_name("list-add-symbolic");
        btn_add_bookmark.set_tooltip_text(Some("Bookmark Current Folder (or drag a folder here)"));
        bm_hdr.append(&bm_title);
        bm_hdr.append(&btn_add_bookmark);
        let bookmarks_box = GtkBox::new(Orientation::Vertical, 2);

        let dev_title = Label::new(Some("DEVICES"));
        dev_title.add_css_class("bx-section-title");
        dev_title.set_xalign(0.0);
        let devices_box = GtkBox::new(Orientation::Vertical, 2);

        sidebar_vbox.append(&places_title);
        sidebar_vbox.append(&places_box);
        sidebar_vbox.append(&Separator::new(Orientation::Horizontal));
        sidebar_vbox.append(&bm_hdr);
        sidebar_vbox.append(&bookmarks_box);
        sidebar_vbox.append(&Separator::new(Orientation::Horizontal));
        sidebar_vbox.append(&dev_title);
        sidebar_vbox.append(&devices_box);
        sidebar_scroll.set_child(Some(&sidebar_vbox));
        workspace_row.append(&sidebar_scroll);

        // Center Dual-Pane Split Workspace
        let split_paned = Paned::new(Orientation::Horizontal);
        split_paned.set_hexpand(true);
        split_paned.set_vexpand(true);
        split_paned.set_wide_handle(true);
        workspace_row.append(&split_paned);

        // Right Information & Preview Panel
        let info_panel = InfoPreviewPanel::new();
        info_panel.root.set_visible(cfg.show_info_panel);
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
        zoom_out_btn.set_tooltip_text(Some("Decrease Grid Icon Size"));
        let zoom_in_btn = Button::with_label("+");
        zoom_in_btn.set_tooltip_text(Some("Increase Grid Icon Size"));
        status_bar.append(&zoom_out_btn);
        status_bar.append(&zoom_in_btn);

        let disk_bar = ProgressBar::new();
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
            tab_list_box,
            toolbar_box,
            btn_back,
            btn_forward,
            btn_up,
            btn_split,
            btn_hidden,
            btn_info,
            btn_transfers,
            split_ops_box,
            location_stack,
            crumbs_box,
            location_entry,
            view_mode_dd,
            sort_key_dd,
            sort_order_btn,
            syncing_controls: Cell::new(false),
            search_bar,
            search_entry,
            search_ext_entry,
            search_scope_dd,
            search_type_dd,
            search_size_dd,
            search_date_dd,
            active_search: RefCell::new(None),
            sidebar_scroll,
            places_box,
            bookmarks_box,
            devices_box,
            sidebar_context_pop: RefCell::new(None),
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
        });

        let handle = Self { inner: state };
        handle.init_panes();
        handle.wire_chrome_controls(
            &btn_sidebar_toggle,
            &btn_new_folder,
            &btn_settings,
            &btn_search_toggle,
            &btn_new_tab,
            &btn_dup_tab,
            &btn_reopen_tab,
            &btn_reload,
            &btn_home,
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
        handle.refresh_sidebar();
        handle.refresh_all();
        handle
    }

    pub fn gtk_window(&self) -> &ApplicationWindow {
        &self.inner.window
    }

    pub fn present(&self) {
        self.inner.window.present();
    }

    pub fn navigate_to(&self, loc: VirtualLocation) {
        self.cancel_active_search();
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
        self.refresh_all();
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
        self.refresh_all();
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
                self.refresh_all();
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
        self.inner.syncing_controls.set(true);
        self.inner.view_mode_dd.set_selected(match mode {
            ViewMode::Details => 0,
            ViewMode::Icons => 1,
            ViewMode::Compact => 2,
        });
        self.inner.syncing_controls.set(false);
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
            // Prefer selecting the first regular file if present so inline file preview shines,
            // falling back to index 0.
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
        self.inner.split_paned.set_position(402);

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
        let w_drop = self.downgrade();
        let w_clip = self.downgrade();

        Rc::new(PaneCallbacks {
            on_focus: Rc::new(move || {
                if let Some(win) = Self::from_weak(&w_focus) {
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
            has_clipboard_items: Rc::new(move || {
                Self::from_weak(&w_clip)
                    .map(|win| !win.inner.clipboard.borrow().paths.is_empty())
                    .unwrap_or(false)
            }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn wire_chrome_controls(
        &self,
        btn_sidebar_toggle: &Button,
        btn_new_folder: &Button,
        btn_settings: &Button,
        btn_search_toggle: &Button,
        btn_new_tab: &Button,
        btn_dup_tab: &Button,
        btn_reopen_tab: &Button,
        btn_reload: &Button,
        btn_home: &Button,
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
        // Sidebar toggle
        {
            let w = self.downgrade();
            btn_sidebar_toggle.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_sidebar();
                }
            });
        }
        // New folder
        {
            let w = self.downgrade();
            btn_new_folder.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.prompt_new_folder();
                }
            });
        }
        // Settings
        {
            let w = self.downgrade();
            btn_settings.connect_clicked(move |_| {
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
            });
        }
        // Info panel toggle
        {
            let w = self.downgrade();
            self.inner.btn_info.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_info_panel();
                }
            });
        }
        // Hidden files toggle
        {
            let w = self.downgrade();
            self.inner.btn_hidden.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_hidden_files();
                }
            });
        }
        // Transfer Queue Popover
        {
            let w = self.downgrade();
            self.inner.btn_transfers.connect_clicked(move |btn| {
                if let Some(win) = Self::from_weak(&w) {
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
                    pop.popup();
                }
            });
        }
        // Search bar toggle
        {
            let w = self.downgrade();
            btn_search_toggle.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_search_bar();
                }
            });
        }
        // Split View toggle
        {
            let w = self.downgrade();
            self.inner.btn_split.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.toggle_split_view();
                }
            });
        }
        // Tabs
        {
            let w = self.downgrade();
            btn_new_tab.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.new_tab(None);
                }
            });
        }
        {
            let w = self.downgrade();
            btn_dup_tab.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.inner.tabs.borrow_mut().duplicate_current_tab();
                    win.persist_session();
                    win.refresh_all();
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
        // Navigation buttons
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
        {
            let w = self.downgrade();
            btn_home.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    let home = win.inner.core.paths.home_dir.clone();
                    win.navigate_to(VirtualLocation::Filesystem(home));
                }
            });
        }
        // Editable Location Bar
        {
            let w = self.downgrade();
            btn_edit_path.connect_clicked(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.focus_location_entry();
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.location_entry.connect_activate(move |entry| {
                if let Some(win) = Self::from_weak(&w) {
                    let raw = entry.text().to_string();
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
        // View mode & sort dropdowns
        {
            let w = self.downgrade();
            self.inner.view_mode_dd.connect_selected_notify(move |dd| {
                if let Some(win) = Self::from_weak(&w) {
                    if win.inner.syncing_controls.get() {
                        return;
                    }
                    let mode = match dd.selected() {
                        1 => ViewMode::Icons,
                        2 => ViewMode::Compact,
                        _ => ViewMode::Details,
                    };
                    win.set_view_mode(mode);
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.sort_key_dd.connect_selected_notify(move |dd| {
                if let Some(win) = Self::from_weak(&w) {
                    if win.inner.syncing_controls.get() {
                        return;
                    }
                    let key = match dd.selected() {
                        1 => SortKey::Size,
                        2 => SortKey::Type,
                        3 => SortKey::Modified,
                        _ => SortKey::Name,
                    };
                    win.inner.sort_key.set(key);
                    win.refresh_all();
                }
            });
        }
        {
            let w = self.downgrade();
            self.inner.sort_order_btn.connect_clicked(move |btn| {
                if let Some(win) = Self::from_weak(&w) {
                    let next = match win.inner.sort_order.get() {
                        SortOrder::Ascending => SortOrder::Descending,
                        SortOrder::Descending => SortOrder::Ascending,
                    };
                    win.inner.sort_order.set(next);
                    btn.set_label(match next {
                        SortOrder::Ascending => "Asc",
                        SortOrder::Descending => "Desc",
                    });
                    win.refresh_all();
                }
            });
        }
        // Open in Terminal button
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
        {
            let w = self.downgrade();
            self.inner.search_entry.connect_activate(move |_| {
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
        // Add bookmark button & drag-folder-into-bookmarks DropTarget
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
            let drop_bm = DropTarget::new(glib::Type::STRING, gdk::DragAction::COPY);
            let w = self.downgrade();
            drop_bm.connect_drop(move |_, val, _, _| {
                let Ok(raw) = val.get::<String>() else {
                    return false;
                };
                let Some(win) = Self::from_weak(&w) else {
                    return false;
                };
                let mut added = false;
                for line in raw.strip_prefix("banyux-paths:\n").unwrap_or(&raw).lines() {
                    let p = PathBuf::from(line.trim().trim_start_matches("file://"));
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
        // Save session on window close
        {
            let w = self.downgrade();
            self.inner.window.connect_close_request(move |_| {
                if let Some(win) = Self::from_weak(&w) {
                    win.cancel_active_search();
                    win.persist_session();
                }
                glib::Propagation::Proceed
            });
        }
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

            // Global shortcuts valid even when an Entry has focus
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
                        win.refresh_all();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Page_Up => {
                        win.inner.tabs.borrow_mut().cycle(-1);
                        win.persist_session();
                        win.refresh_all();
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
                        win.refresh_all();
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

            // Function keys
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

            // Pane-focused shortcuts when not editing a text field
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
            self.refresh_all();
        }
    }

    fn go_forward(&self) {
        self.cancel_active_search();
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
            self.refresh_all();
        }
    }

    fn go_up(&self) {
        self.cancel_active_search();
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
            self.refresh_all();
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
            self.refresh_all();
        }
    }

    fn persist_session(&self) {
        if self.inner.core.config().restore_session_tabs {
            let exported = self.inner.tabs.borrow().export_session();
            let _ = self.inner.core.db.save_tab_session(&exported);
        }
    }

    pub fn refresh_sidebar(&self) {
        clear_box(&self.inner.places_box);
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

        // 1. Standard XDG Places
        for place in discover_standard_places(&self.inner.core.paths.home_dir, &cfg_root) {
            let row_btn = build_sidebar_row_button(&place.icon_name, &place.label);
            if place.location == active_loc {
                row_btn.add_css_class("active-place");
            }
            let loc_click = place.location.clone();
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
            let loc_rc = place.location.clone();
            let w_rc = self.downgrade();
            let btn_anchor = row_btn.clone();
            rc.connect_pressed(move |g, _, _, _| {
                g.set_state(gtk4::EventSequenceState::Claimed);
                if let Some(win) = Self::from_weak(&w_rc) {
                    win.open_place_context_popover(&btn_anchor, loc_rc.clone(), None);
                }
            });
            row_btn.add_controller(rc);
            self.inner.places_box.append(&row_btn);
        }

        // 2. User Bookmarks
        let bookmarks = self.inner.core.db.list_bookmarks().unwrap_or_default();
        if bookmarks.is_empty() {
            let hint = Label::new(Some("No bookmarks yet"));
            hint.add_css_class("bx-muted");
            hint.set_xalign(0.0);
            hint.set_margin_start(8);
            self.inner.bookmarks_box.append(&hint);
        } else {
            let all_ids: Vec<i64> = bookmarks.iter().map(|b| b.id).collect();
            for (idx, bm) in bookmarks.into_iter().enumerate() {
                let bm_loc = VirtualLocation::Filesystem(PathBuf::from(&bm.path));
                let row_btn = build_sidebar_row_button(&bm.icon_name, &bm.label);
                if bm_loc == active_loc {
                    row_btn.add_css_class("active-place");
                }
                let loc_click = bm_loc.clone();
                let w_click = self.downgrade();
                row_btn.connect_clicked(move |_| {
                    if let Some(win) = Self::from_weak(&w_click) {
                        win.navigate_to(loc_click.clone());
                    }
                });

                let rc = GestureClick::builder().button(3).build();
                let w_rc = self.downgrade();
                let btn_anchor = row_btn.clone();
                let ids_clone = all_ids.clone();
                let label_clone = bm.label.clone();
                let bm_id = bm.id;
                rc.connect_pressed(move |g, _, _, _| {
                    g.set_state(gtk4::EventSequenceState::Claimed);
                    if let Some(win) = Self::from_weak(&w_rc) {
                        win.open_place_context_popover(
                            &btn_anchor,
                            bm_loc.clone(),
                            Some((bm_id, label_clone.clone(), idx, ids_clone.clone())),
                        );
                    }
                });
                row_btn.add_controller(rc);
                self.inner.bookmarks_box.append(&row_btn);
            }
        }

        // 3. Mounted & Removable Devices
        let devices = list_mounted_and_removable_devices();
        if devices.is_empty() {
            let none = Label::new(Some("No removable volumes"));
            none.add_css_class("bx-muted");
            none.set_xalign(0.0);
            none.set_margin_start(8);
            self.inner.devices_box.append(&none);
        } else {
            for dev in devices {
                let row = GtkBox::new(Orientation::Horizontal, 4);
                let main_btn = build_sidebar_row_button("drive-harddisk-symbolic", &dev.name);
                main_btn.set_hexpand(true);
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
                row.append(&main_btn);

                if dev.can_eject {
                    let ej_btn = Button::from_icon_name("media-eject-symbolic");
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
                    row.append(&ej_btn);
                } else if dev.can_unmount {
                    if let Some(mp) = dev.mount_path.clone() {
                        let um_btn = Button::from_icon_name("media-eject-symbolic");
                        um_btn.set_tooltip_text(Some("Unmount Volume"));
                        let w_um = self.downgrade();
                        um_btn.connect_clicked(move |_| {
                            if let Some(win) = Self::from_weak(&w_um) {
                                if let Err(e) = unmount_device_by_path(&mp) {
                                    show_message_dialog(
                                        &win.inner.window,
                                        "Unmount",
                                        &e.to_string(),
                                    );
                                }
                                win.refresh_sidebar();
                            }
                        });
                        row.append(&um_btn);
                    }
                }
                self.inner.devices_box.append(&row);
            }
        }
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
        self.rebuild_tab_strip();
        self.load_panes_from_current_tab();
        self.sync_split_visuals_and_chrome();
        self.refresh_sidebar();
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
                            win.refresh_all();
                        }
                    }
                });
            }
            pill.append(&sel_btn);

            if total > 1 {
                if idx > 0 {
                    let left_btn = Button::from_icon_name("pan-start-symbolic");
                    left_btn.add_css_class("bx-tab-btn");
                    left_btn.set_tooltip_text(Some("Move Tab Left"));
                    let w_l = self.downgrade();
                    left_btn.connect_clicked(move |_| {
                        if let Some(win) = Self::from_weak(&w_l) {
                            if win.inner.tabs.borrow_mut().reorder_tab(idx, idx - 1) {
                                win.persist_session();
                                win.rebuild_tab_strip();
                            }
                        }
                    });
                    pill.append(&left_btn);
                }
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
            }
            self.inner.tab_list_box.append(&pill);
        }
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
                match read_directory(dir_path, cfg.show_hidden_files, sk, so, cfg.folders_first) {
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
                if is_primary {
                    *self.inner.primary_monitor.borrow_mut() = None;
                } else {
                    *self.inner.secondary_monitor.borrow_mut() = None;
                }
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
                if is_primary {
                    *self.inner.primary_monitor.borrow_mut() = None;
                } else {
                    *self.inner.secondary_monitor.borrow_mut() = None;
                }
                let recs = self
                    .inner
                    .core
                    .db
                    .list_recent_locations(60)
                    .unwrap_or_default();
                let mut entries = Vec::new();
                for rec in recs {
                    let p = PathBuf::from(&rec.path);
                    if let Ok(e) = inspect_path(&p, false) {
                        if !e.is_hidden || cfg.show_hidden_files {
                            entries.push(e);
                        }
                    }
                }
                pane.set_entries(loc, &entries, None, None);
                0
            }
        }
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
                        if win2.inner.active_search.borrow().is_none() {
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

        // Update Info/Preview panel for current selection or current folder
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
                .show_empty_state(active_loc.as_filesystem_path());
        }
    }

    fn rebuild_breadcrumbs(&self, loc: &VirtualLocation) {
        clear_box(&self.inner.crumbs_box);
        let segs = build_breadcrumbs(loc, &self.inner.core.paths.home_dir);
        let last_idx = segs.len().saturating_sub(1);

        for (idx, seg) in segs.into_iter().enumerate() {
            if idx > 0 {
                let sep = Label::new(Some("/"));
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
                .show_empty_state(loc.as_filesystem_path());
        }
        self.update_status_and_disk_bar();
    }

    fn update_status_and_disk_bar(&self) {
        let total_shown = self.active_entry_count();
        let hidden = self.inner.last_hidden_count.get();
        let selected = self
            .with_active_pane(|p| p.selected_entries())
            .unwrap_or_default();

        let mut summary = if hidden > 0 {
            format!("{total_shown} items ({hidden} hidden)")
        } else {
            format!("{total_shown} items")
        };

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
            summary.push_str(&format!("  |  {active_transfers} active transfer(s)"));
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
            PaneContextAction::Cut(paths) => self.set_clipboard(paths, ClipboardMode::Cut),
            PaneContextAction::Copy(paths) => self.set_clipboard(paths, ClipboardMode::Copy),
            PaneContextAction::PasteInto(dest) => self.paste_clipboard_into(dest),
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
                    paths,
                    dest,
                    Rc::new(move || {
                        if let Some(win) = Self::from_weak(&w_done) {
                            win.refresh_all();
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
                if let Err(e) = extract_archive(&archive_path, &out_dir) {
                    show_message_dialog(&self.inner.window, "Extract Archive", &e.to_string());
                } else {
                    self.refresh_all();
                }
            }
            PaneContextAction::ExtractTo(archive_path) => {
                let parent = archive_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.inner.core.paths.home_dir.clone());
                let w_done = self.downgrade();
                show_extract_to_dialog(
                    &self.inner.window,
                    archive_path,
                    parent,
                    Rc::new(move || {
                        if let Some(win) = Self::from_weak(&w_done) {
                            win.refresh_all();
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
        if let Err(e) = self
            .inner
            .core
            .db
            .add_bookmark(&label, dir, "folder-symbolic")
        {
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
            "Create Empty File",
            "File Name:",
            "untitled.txt",
            "Create",
            move |name| {
                create_empty_file(&cur_dir, &name)
                    .map(|_| {
                        if let Some(win) = Self::from_weak(&w) {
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
                "Virtual locations (Trash / Recent) cannot be opened in a shell terminal.",
            );
            return;
        };
        let term_cfg = self.inner.core.config().terminal_executable;
        if let Err(e) = open_directory_in_terminal(&dir, term_cfg.as_deref()) {
            show_message_dialog(&self.inner.window, "Open in Terminal", &e.to_string());
        }
    }

    fn set_clipboard(&self, paths: Vec<PathBuf>, mode: ClipboardMode) {
        let text = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        self.copy_text_to_system_clipboard(&text);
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
        let (paths, mode) = {
            let mut clip = self.inner.clipboard.borrow_mut();
            let Some(m) = clip.mode.clone() else {
                return;
            };
            if clip.paths.is_empty() {
                return;
            }
            let p = clip.paths.clone();
            if m == ClipboardMode::Cut {
                clip.paths.clear();
                clip.mode = None;
            }
            (p, m)
        };
        let kind = match mode {
            ClipboardMode::Copy => TransferOpKind::Copy,
            ClipboardMode::Cut => TransferOpKind::Move,
        };
        self.enqueue_transfer(kind, paths, Some(dest_dir), false);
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
            let summary = format!("move {} item(s) to Trash", paths.len());
            let w = self.downgrade();
            show_confirm_permanent_delete_dialog(&self.inner.window, &summary, move || {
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
        let mut cfg = self.inner.core.config();
        cfg.show_info_panel = !cfg.show_info_panel;
        let _ = self.inner.core.update_config(cfg.clone());
        self.inner.info_panel.root.set_visible(cfg.show_info_panel);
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
        let mut cfg = self.inner.core.config();
        cfg.icon_size_px = (cfg.icon_size_px as i32 + delta).clamp(24, 128) as u32;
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
        self.inner.info_panel.invalidate_cache();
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
            type_filter,
            min_size_bytes,
            max_size_bytes: None,
            modified_after_epoch,
            include_hidden: cfg.show_hidden_files,
            max_results: cfg.search_max_results,
            sort_key: self.inner.sort_key.get(),
            sort_order: self.inner.sort_order.get(),
        };

        let handle = spawn_search(query);
        *self.inner.active_search.borrow_mut() = Some(handle.clone());

        let w = self.downgrade();
        glib::timeout_add_local(Duration::from_millis(75), move || {
            let Some(win) = Self::from_weak(&w) else {
                return glib::ControlFlow::Break;
            };
            let is_current = win.inner.active_search.borrow().as_ref().is_some();
            if !is_current {
                return glib::ControlFlow::Break;
            }

            let snap = handle.snapshot();
            let loc = win.active_location();
            let status_txt = if snap.finished {
                if snap.cancelled {
                    format!(
                        "Search cancelled: {} match(es) across {} scanned folder(s)",
                        snap.results.len(),
                        snap.scanned_dirs
                    )
                } else if snap.errors.is_empty() {
                    format!(
                        "Search finished: {} match(es) across {} scanned folder(s)",
                        snap.results.len(),
                        snap.scanned_dirs
                    )
                } else {
                    format!(
                        "Search finished: {} match(es) ({} inaccessible folder(s) skipped)",
                        snap.results.len(),
                        snap.errors.len()
                    )
                }
            } else {
                format!(
                    "Searching... {} match(es) in {} folder(s)",
                    snap.results.len(),
                    snap.scanned_dirs
                )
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
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let icon = Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    let lbl = Label::new(Some(label));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&icon);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}
