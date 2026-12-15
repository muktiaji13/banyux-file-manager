// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Main-thread GTK4 UI integration tests for BANYUX File Manager (`harness = false`).
// Tests BOTH programmatic API hooks AND real GTK4 widget click/activate signal flows
// AFTER `connect_activate` returns and drops the local `BanyuxFilesWindow` handle
// (reproducing the exact `main.rs` application lifecycle).

use files_core::config::{AppPaths, ViewMode};
use files_core::navigation::VirtualLocation;
use files_core::FileManagerCore;
use files_ui::BanyuxFilesWindow;
use gtk4::gio::ApplicationFlags;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{Application, Button, Entry, GridView, Widget, Window};
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn pump_events_for(ms: u64) {
    let ctx = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if !ctx.iteration(false) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn collect_widgets(root: &Widget, out: &mut Vec<Widget>) {
    out.push(root.clone());
    if let Some(win) = root.downcast_ref::<Window>() {
        if let Some(tb) = win.titlebar() {
            collect_widgets(&tb, out);
        }
    }
    let mut child_opt = root.first_child();
    while let Some(child) = child_opt {
        collect_widgets(&child, out);
        child_opt = child.next_sibling();
    }
}

fn find_button_by_label(root: &Window, target_label: &str) -> Option<Button> {
    let mut all = Vec::new();
    collect_widgets(root.upcast_ref::<Widget>(), &mut all);
    for w in all {
        if let Ok(btn) = w.downcast::<Button>() {
            if btn.label().as_deref() == Some(target_label) {
                return Some(btn);
            }
            if let Some(child) = btn.child() {
                let mut inner = Vec::new();
                collect_widgets(&child, &mut inner);
                for iw in inner {
                    if let Ok(lbl) = iw.downcast::<gtk4::Label>() {
                        if lbl.text().as_str() == target_label {
                            return Some(btn);
                        }
                    }
                }
            }
        }
    }
    None
}

fn find_button_by_tooltip(root: &Window, needle: &str) -> Option<Button> {
    let mut all = Vec::new();
    collect_widgets(root.upcast_ref::<Widget>(), &mut all);
    for w in all {
        if let Ok(btn) = w.downcast::<Button>() {
            if btn
                .tooltip_text()
                .is_some_and(|t| t.as_str().contains(needle))
            {
                return Some(btn);
            }
        }
    }
    None
}

fn find_first_visible_gridview(root: &Window) -> Option<GridView> {
    let mut all = Vec::new();
    collect_widgets(root.upcast_ref::<Widget>(), &mut all);
    for w in all {
        if let Ok(gv) = w.downcast::<GridView>() {
            if gv.is_visible() {
                return Some(gv);
            }
        }
    }
    None
}

fn find_widget_with_css(root: &Window, css_class: &str) -> Option<Widget> {
    let mut all = Vec::new();
    collect_widgets(root.upcast_ref::<Widget>(), &mut all);
    all.into_iter().find(|w| w.has_css_class(css_class))
}

fn find_location_entry(root: &Window) -> Option<Entry> {
    let mut all = Vec::new();
    collect_widgets(root.upcast_ref::<Widget>(), &mut all);
    for w in all {
        if let Ok(ent) = w.downcast::<Entry>() {
            if ent
                .placeholder_text()
                .is_some_and(|p| p.contains("Enter path"))
            {
                return Some(ent);
            }
        }
    }
    None
}

fn run_programmatic_api_suite(core: &FileManagerCore, workspace: &Path, sub_docs: &Path) {
    let app = Application::builder()
        .application_id("org.banyux.FileManager.UiTestApi")
        .flags(ApplicationFlags::NON_UNIQUE)
        .build();

    let passed = Rc::new(Cell::new(false));
    let passed_clone = passed.clone();
    let core_c = core.clone();
    let workspace_clone = workspace.to_path_buf();
    let sub_docs_clone = sub_docs.to_path_buf();

    app.connect_activate(move |gtk_app| {
        let win = BanyuxFilesWindow::build(
            gtk_app,
            core_c.clone(),
            vec![VirtualLocation::Filesystem(workspace_clone.clone())],
        );
        win.present();
        pump_events_for(80);

        assert_eq!(
            win.active_entry_count(),
            4,
            "expected 4 visible entries in workspace"
        );
        assert_eq!(win.tab_count(), 1);
        assert!(!win.is_split_active());

        win.set_view_mode(ViewMode::Icons);
        pump_events_for(30);
        win.set_view_mode(ViewMode::Compact);
        pump_events_for(30);
        win.set_view_mode(ViewMode::Details);
        pump_events_for(30);

        win.select_first_item();
        pump_events_for(30);

        win.navigate_to(VirtualLocation::Filesystem(sub_docs_clone.clone()));
        pump_events_for(40);
        assert_eq!(win.active_entry_count(), 1, "expected 1 file in Documents");

        win.new_tab(Some(VirtualLocation::Filesystem(workspace_clone.clone())));
        pump_events_for(40);
        assert_eq!(win.tab_count(), 2);
        win.close_current_tab();
        pump_events_for(30);
        assert_eq!(win.tab_count(), 1);
        win.reopen_closed_tab();
        pump_events_for(40);
        assert_eq!(win.tab_count(), 2);

        win.toggle_split_view();
        pump_events_for(40);
        assert!(win.is_split_active(), "split view must be active");
        win.switch_split_focus();
        pump_events_for(20);
        win.toggle_split_view();
        pump_events_for(30);
        assert!(!win.is_split_active(), "split view must close cleanly");

        win.navigate_to(VirtualLocation::Filesystem(workspace_clone.clone()));
        pump_events_for(30);
        // Live Quick Filter must filter entries in-memory and restore on clear!
        win.set_quick_filter("alpha");
        pump_events_for(20);
        assert_eq!(
            win.active_entry_count(),
            1,
            "quick filter 'alpha' must narrow workspace to alpha.rs"
        );
        win.clear_quick_filter();
        pump_events_for(20);
        assert_eq!(
            win.active_entry_count(),
            4,
            "clearing quick filter must restore all 4 entries"
        );

        // Drag ContentProvider must export text/uri-list WITHOUT leaking text/plain or portal transfer MIME types.
        let read_provider_mime = |provider: &gtk4::gdk::ContentProvider, mime: &str| -> Vec<u8> {
            let mem = gtk4::gio::MemoryOutputStream::new_resizable();
            let ctx = glib::MainContext::default();
            ctx.block_on(provider.write_mime_type_future(
                mime,
                &mem,
                glib::Priority::DEFAULT,
            ))
            .expect("write_mime_type_future must succeed");
            mem.close(gtk4::gio::Cancellable::NONE).expect("close mem stream");
            mem.steal_as_bytes().to_vec()
        };

        let drag_provider = files_ui::dnd_clipboard::build_drag_content_provider(&[
            workspace_clone.join("notes.txt"),
            workspace_clone.join("alpha.rs"),
        ])
        .expect("drag ContentProvider");
        let formats = drag_provider.formats();
        let serialized_drag = formats.clone().union_serialize_mime_types();
        assert!(
            formats.contain_mime_type("text/uri-list"),
            "drag payload must advertise text/uri-list, got {:?}",
            formats.mime_types()
        );
        assert!(
            !serialized_drag.contain_mime_type("text/plain")
                && !serialized_drag.contain_mime_type("text/plain;charset=utf-8")
                && !serialized_drag.contain_mime_type("application/vnd.portal.filetransfer"),
            "drag payload must NOT serialize text/plain or portal transfer types, got {:?}",
            serialized_drag.mime_types()
        );
        let raw_uris = String::from_utf8(read_provider_mime(&drag_provider, "text/uri-list"))
            .expect("valid utf8 uri-list");
        let extracted = files_ui::dnd_clipboard::parse_uri_or_path_lines(&raw_uris);
        assert_eq!(extracted.len(), 2);

        // Clipboard ContentProvider: single image copy exports image/png + file formats and NEVER leaks text/plain.
        let clip_tmp = tempfile::TempDir::new().expect("clip temp dir");
        let png_path = clip_tmp.path().join("shot.png");
        let jpg_path = clip_tmp.path().join("photo.jpg");
        let px_bytes = glib::Bytes::from_owned(vec![0x20, 0x90, 0xff, 0xff].repeat(16));
        let mem_tex = gtk4::gdk::MemoryTexture::new(
            4,
            4,
            gtk4::gdk::MemoryFormat::R8g8b8a8,
            &px_bytes,
            16,
        );
        fs::write(&png_path, mem_tex.save_to_png_bytes().as_ref()).expect("write png");
        let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_bytes(
            &px_bytes,
            gtk4::gdk_pixbuf::Colorspace::Rgb,
            true,
            8,
            4,
            4,
            16,
        );
        let jpg_raw = pixbuf
            .save_to_bufferv("jpeg", &[])
            .expect("encode jpeg");
        fs::write(&jpg_path, &jpg_raw).expect("write jpg");

        for img_path in [&png_path, &jpg_path] {
            let clip_img = files_ui::dnd_clipboard::build_clipboard_files_provider(
                &[img_path.clone()],
                false,
            )
            .expect("image clipboard provider");
            let clip_fmts = clip_img.formats();
            let clip_ser = clip_fmts.union_serialize_mime_types();
            assert!(
                clip_ser.contain_mime_type("image/png"),
                "copied image {} must advertise image/png, got {:?}",
                img_path.display(),
                clip_ser.mime_types()
            );
            assert!(
                clip_ser.contain_mime_type("x-special/gnome-copied-files")
                    && clip_ser.contain_mime_type("text/uri-list"),
                "copied image {} must preserve file clipboard types",
                img_path.display()
            );
            assert!(
                !clip_ser.contain_mime_type("text/plain")
                    && !clip_ser.contain_mime_type("text/plain;charset=utf-8"),
                "copied image {} must NOT leak text/plain paths, got {:?}",
                img_path.display(),
                clip_ser.mime_types()
            );
            let out_png = read_provider_mime(&clip_img, "image/png");
            assert!(out_png.starts_with(b"\x89PNG\r\n\x1a\n"));
            gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_owned(out_png))
                .expect("clipboard image/png bytes must decode cleanly");
        }

        let clip_cut = files_ui::dnd_clipboard::build_clipboard_files_provider(
            &[png_path.clone()],
            true,
        )
        .expect("cut clipboard provider");
        assert!(
            !clip_cut.formats().contain_mime_type("image/png"),
            "cut operation must not export raw image/png payload"
        );
        let clip_txt = files_ui::dnd_clipboard::build_clipboard_files_provider(
            &[workspace_clone.join("notes.txt")],
            false,
        )
        .expect("txt clipboard provider");
        let txt_ser = clip_txt.formats().union_serialize_mime_types();
        assert!(
            !txt_ser.contain_mime_type("image/png")
                && !txt_ser.contain_mime_type("text/plain")
                && !txt_ser.contain_mime_type("text/plain;charset=utf-8"),
            "non-image copy must export file refs only without text/plain, got {:?}",
            txt_ser.mime_types()
        );

        // Verify live view items attach DragSource in Capture phase so GridView rubberband does not swallow drags.
        let mut all_widgets = Vec::new();
        collect_widgets(&win.gtk_window().clone().upcast(), &mut all_widgets);
        let mut found_capture_drag = false;
        for w in &all_widgets {
            let ctrls = w.observe_controllers();
            for i in 0..ctrls.n_items() {
                if let Some(ds) = ctrls
                    .item(i)
                    .and_then(|o| o.downcast::<gtk4::DragSource>().ok())
                {
                    assert_eq!(
                        ds.propagation_phase(),
                        gtk4::PropagationPhase::Capture,
                        "item DragSource must run in Capture phase above GridView/ColumnView rubberband"
                    );
                    found_capture_drag = true;
                }
            }
        }
        assert!(
            found_capture_drag,
            "active pane must bind at least one item DragSource controller"
        );

        win.open_search_with_query("quarterly_report");
        pump_events_for(260);
        assert_eq!(
            win.active_entry_count(),
            1,
            "async recursive search must find quarterly_report.md"
        );

        passed_clone.set(true);
        win.gtk_window().close();
    });

    let code = app.run_with_args(&["banyux-files-ui-api-test"]);
    assert_eq!(code.value(), 0);
    assert!(passed.get(), "API UI test assertions must have executed");
}

/// Reproduces the exact `main.rs` production lifecycle: `BanyuxFilesWindow` is dropped
/// at the end of `connect_activate`, and real user clicks fire asynchronously afterwards.
fn run_real_widget_clicks_after_activate_drop(core: &FileManagerCore, workspace: &Path) {
    let app = Application::builder()
        .application_id("org.banyux.FileManager.UiTestRealClicks")
        .flags(ApplicationFlags::NON_UNIQUE)
        .build();

    let clicks_verified = Rc::new(Cell::new(false));
    let clicks_verified_c = clicks_verified.clone();
    let probe_holder: Rc<std::cell::RefCell<Option<std::rc::Weak<()>>>> =
        Rc::new(std::cell::RefCell::new(None));
    let probe_holder_c = probe_holder.clone();
    let core_c = core.clone();
    let ws = workspace.to_path_buf();

    app.connect_activate(move |gtk_app| {
        let probe = {
            let win = BanyuxFilesWindow::build(
                gtk_app,
                core_c.clone(),
                vec![VirtualLocation::Filesystem(ws.clone())],
            );
            let p = win.alive_probe();
            win.present();
            p
            // `win` drops right here at block end, identical to `main.rs`!
        };
        assert!(
            probe.upgrade().is_some(),
            "WindowState must remain alive while GTK ApplicationWindow is open"
        );
        *probe_holder_c.borrow_mut() = Some(probe);

        let app_ref = gtk_app.clone();
        let verified = clicks_verified_c.clone();
        let ws_path = ws.clone();
        let core_inner = core_c.clone();

        glib::timeout_add_local(Duration::from_millis(90), move || {
            let gtk_win = app_ref
                .active_window()
                .expect("active GTK window must still exist");

            // 1. Clicking segmented view switcher buttons ("Details", "Compact", "Icons") must work!
            let details_btn =
                find_button_by_label(&gtk_win, "Details").expect("find Details button");
            details_btn.emit_clicked();
            assert!(
                details_btn.has_css_class("active-seg"),
                "Clicking 'Details' button had no effect (dead signal handler after activate drop!)"
            );

            let compact_btn =
                find_button_by_label(&gtk_win, "Compact").expect("find Compact button");
            compact_btn.emit_clicked();
            assert!(
                compact_btn.has_css_class("active-seg"),
                "Clicking 'Compact' button must switch view to Compact"
            );

            let icons_btn = find_button_by_label(&gtk_win, "Icons").expect("find Icons button");
            icons_btn.emit_clicked();
            assert!(
                icons_btn.has_css_class("active-seg"),
                "Clicking 'Icons' button must switch view back to Icons"
            );

            // 2. Clicking "Split" button must toggle Dual-Pane Split View!
            let split_btn = find_button_by_label(&gtk_win, "Split").expect("find Split button");
            split_btn.emit_clicked();
            assert!(
                split_btn.has_css_class("bx-primary-btn"),
                "Clicking 'Split' button must activate dual-pane split view"
            );
            split_btn.emit_clicked();
            assert!(
                !split_btn.has_css_class("bx-primary-btn"),
                "Clicking 'Split' button again must close dual-pane split view"
            );

            // 3. Double-clicking / activating folder item 0 ("Documents") in GridView must navigate!
            let gv = find_first_visible_gridview(&gtk_win).expect("find visible Icons GridView");
            gv.emit_by_name::<()>("activate", &[&0u32]);
            assert_eq!(
                gtk_win.title().as_deref(),
                Some("Documents - BANYUX File Manager"),
                "Activating folder card in GridView must navigate into Documents"
            );

            // 4. Clicking "Parent Folder (Alt+Up)" and "Back (Alt+Left)" toolbar buttons must navigate!
            let up_btn = find_button_by_tooltip(&gtk_win, "Parent Folder").expect("find Up button");
            up_btn.emit_clicked();
            assert_eq!(
                gtk_win.title().as_deref(),
                Some("Workspace - BANYUX File Manager"),
                "Clicking Up button must navigate to parent Workspace"
            );

            let back_btn =
                find_button_by_tooltip(&gtk_win, "Back (Alt+Left)").expect("find Back button");
            back_btn.emit_clicked();
            assert_eq!(
                gtk_win.title().as_deref(),
                Some("Documents - BANYUX File Manager"),
                "Clicking Back button must return to Documents"
            );

            // 5. Clicking "Home" in the Places Sidebar must navigate to Home!
            let home_place_btn =
                find_button_by_label(&gtk_win, "Home").expect("find sidebar Home button");
            home_place_btn.emit_clicked();
            assert_eq!(
                gtk_win.title().as_deref(),
                Some("home - BANYUX File Manager"),
                "Clicking Home in sidebar must navigate to user home directory"
            );

            // 6. Clicking "Edit Location Path" and pressing Enter in Location Entry must navigate!
            let edit_path_btn = find_button_by_tooltip(&gtk_win, "Edit Location Path")
                .expect("find Edit Location Path button");
            edit_path_btn.emit_clicked();
            let loc_entry = find_location_entry(&gtk_win).expect("find location Entry");
            loc_entry.set_text(&ws_path.to_string_lossy());
            loc_entry.emit_activate();
            assert_eq!(
                gtk_win.title().as_deref(),
                Some("Workspace - BANYUX File Manager"),
                "Submitting path in Location Entry must navigate to Workspace"
            );

            // 7. Clicking Search toggle button must open the Search Bar!
            let search_toggle_btn = find_button_by_tooltip(&gtk_win, "Search Files")
                .expect("find Search toggle button");
            search_toggle_btn.emit_clicked();
            let search_bar =
                find_widget_with_css(&gtk_win, "bx-search-bar").expect("find bx-search-bar");
            assert!(
                search_bar.is_visible(),
                "Clicking Search button must reveal collapsible search bar"
            );
            // Close search bar again so normal folder listing is active
            search_toggle_btn.emit_clicked();
            assert!(!search_bar.is_visible());

            // 8. Clicking Hamburger Menu ("Menu, Sorting & Settings") and Transfers button must open popovers cleanly (even repeatedly)!
            let menu_btn = find_button_by_tooltip(&gtk_win, "Menu, Sorting & Settings")
                .expect("find Menu button");
            menu_btn.emit_clicked();
            menu_btn.emit_clicked();

            let transfers_btn =
                find_button_by_label(&gtk_win, "Transfers").expect("find Transfers button");
            transfers_btn.emit_clicked();
            transfers_btn.emit_clicked();

            let view_btn = find_button_by_tooltip(&gtk_win, "View Mode, Sort By & Hidden Files")
                .expect("find top-left View button");
            view_btn.emit_clicked();
            view_btn.emit_clicked();

            // 9. Clicking "+" Zoom In button in Status Bar must update icon_size_px in config!
            let before_px = core_inner.config().icon_size_px;
            let zoom_in_btn = find_button_by_tooltip(&gtk_win, "Increase Icon Size")
                .expect("find Increase Icon Size button");
            zoom_in_btn.emit_clicked();
            assert_eq!(
                core_inner.config().icon_size_px,
                (before_px + 8).min(128),
                "Clicking '+' Zoom In button must increase icon size"
            );

            // 10. Panel default visibility, Dolphin-slim widths, & Empty Folder (`Desktop`) stability!
            let sidebar_box =
                find_widget_with_css(&gtk_win, "bx-sidebar").expect("find bx-sidebar");
            let sidebar_scroll = sidebar_box.parent().expect("sidebar scroller");
            assert!(
                sidebar_scroll.is_visible(),
                "Left Places sidebar must auto-open on startup"
            );

            let info_panel_root =
                find_widget_with_css(&gtk_win, "bx-info-panel").expect("find bx-info-panel");
            assert!(
                !info_panel_root.is_visible(),
                "Right Information & Preview panel must NOT auto-open on startup (only open on demand)"
            );

            let sidebar_w_populated = sidebar_scroll.width();
            assert!(
                sidebar_w_populated > 120 && sidebar_w_populated <= 172,
                "Left sidebar is too wide ({sidebar_w_populated}px); must stay Dolphin-slim (<=172px)"
            );

            let pane_frame =
                find_widget_with_css(&gtk_win, "bx-pane-frame").expect("find bx-pane-frame");
            let center_w_no_info = pane_frame.width();
            assert!(
                center_w_no_info >= 1060,
                "Center file canvas must take full remaining width ({center_w_no_info}px < 1060px)"
            );

            // Toggle Right Info Panel OPEN via 'i' button ("Toggle Information & Preview Panel")
            let info_toggle_btn =
                find_button_by_tooltip(&gtk_win, "Toggle Information & Preview Panel")
                    .expect("find Info Panel toggle button");
            info_toggle_btn.emit_clicked();
            for _ in 0..25 {
                pump_events_for(20);
                if info_panel_root.width() > 0 {
                    break;
                }
            }
            assert!(
                info_panel_root.is_visible(),
                "Clicking 'i' button must open Right Information & Preview panel on demand"
            );
            let info_w_populated = info_panel_root.width();
            assert!(
                info_w_populated > 150 && info_w_populated <= 232,
                "Right Info Panel is too wide ({info_w_populated}px); must stay Dolphin-slim (<=232px)"
            );

            // Clicking a 5-Star Rating button in InfoPreviewPanel while open must persist metadata!
            let mut all_widgets = Vec::new();
            collect_widgets(gtk_win.upcast_ref::<Widget>(), &mut all_widgets);
            let star_btns: Vec<Button> = all_widgets
                .into_iter()
                .filter_map(|w| w.downcast::<Button>().ok())
                .filter(|b| b.has_css_class("bx-star-btn"))
                .collect();
            assert_eq!(
                star_btns.len(),
                5,
                "InfoPreviewPanel must render 5 interactive star rating buttons"
            );
            star_btns[3].emit_clicked(); // 4 stars on current folder (`ws_path`)
            assert!(
                star_btns[3].has_css_class("star-on"),
                "Clicking 4th star button must highlight stars 1..=4"
            );
            let saved_ann =
                files_core::metadata::read_item_annotation(Some(&core_inner.db), &ws_path);
            assert_eq!(
                saved_ann.rating, 4,
                "Clicking 4th star must persist rating=4 to xattr/SQLite"
            );

            // Navigate to completely EMPTY `Desktop` folder: left & right panels MUST NOT balloon
            // and center file canvas MUST NOT shrink!
            let desktop_place_btn =
                find_button_by_label(&gtk_win, "Desktop").expect("find sidebar Desktop button");
            desktop_place_btn.emit_clicked();
            pump_events_for(60);

            let sidebar_w_empty = sidebar_scroll.width();
            let info_w_empty = info_panel_root.width();
            let center_w_empty = pane_frame.width();
            assert!(
                (sidebar_w_empty - sidebar_w_populated).abs() <= 4 && sidebar_w_empty <= 172,
                "Left sidebar ballooned in empty Desktop folder ({sidebar_w_populated}px -> {sidebar_w_empty}px)"
            );
            assert!(
                (info_w_empty - info_w_populated).abs() <= 4 && info_w_empty <= 232,
                "Right info panel ballooned in empty Desktop folder ({info_w_populated}px -> {info_w_empty}px)"
            );
            assert!(
                center_w_empty >= 850,
                "Center file canvas shrank in empty Desktop folder ({center_w_empty}px < 850px)"
            );

            // Close Right Info Panel again via 'i' button
            info_toggle_btn.emit_clicked();
            pump_events_for(30);
            assert!(!info_panel_root.is_visible());

            // 11. Clicking "+" New Tab button and "Close Tab" button must manage tabs live!
            let new_tab_btn =
                find_button_by_tooltip(&gtk_win, "New Tab").expect("find New Tab button");
            new_tab_btn.emit_clicked();
            let close_tab_btn = find_button_by_tooltip(&gtk_win, "Close Tab")
                .expect("Clicking '+' New Tab button must open an additional closable tab");
            close_tab_btn.emit_clicked();
            assert!(
                find_button_by_tooltip(&gtk_win, "Close Tab").is_none(),
                "Clicking Close Tab button must return to single-tab state"
            );

            verified.set(true);
            gtk_win.close();
            glib::ControlFlow::Break
        });
    });

    let code = app.run_with_args(&["banyux-files-ui-clicks-test"]);
    pump_events_for(30);
    assert_eq!(code.value(), 0);
    assert!(
        clicks_verified.get(),
        "Real widget click assertions must have completed"
    );
    let weak_probe = probe_holder
        .borrow()
        .clone()
        .expect("alive_probe must be recorded");
    assert!(
        weak_probe.upgrade().is_none(),
        "WindowState must be completely dropped on window close (zero reference-cycle leak)"
    );
}

fn main() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!(
            "Skipping GTK4 UI test: no DISPLAY or WAYLAND_DISPLAY present (run under xvfb-run)."
        );
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let empty_desktop = home.join("Desktop");
    let workspace = home.join("Workspace");
    let sub_docs = workspace.join("Documents");
    fs::create_dir_all(&empty_desktop).expect("create empty Desktop");
    fs::create_dir_all(&sub_docs).expect("create_dir_all");
    fs::write(
        workspace.join("notes.txt"),
        "BANYUX File Manager UI test notes\n",
    )
    .expect("write");
    fs::write(workspace.join("alpha.rs"), "fn main() {}\n").expect("write");
    fs::write(
        sub_docs.join("quarterly_report.md"),
        "# Report\nAll metrics verified.\n",
    )
    .expect("write");
    symlink(
        workspace.join("missing_target.dat"),
        workspace.join("broken_link"),
    )
    .expect("symlink");

    let paths = AppPaths::from_roots(
        &home,
        &tmp.path().join("cfg"),
        &tmp.path().join("data"),
        &tmp.path().join("cache"),
    );
    let core = FileManagerCore::initialize(paths).expect("init core");

    run_programmatic_api_suite(&core, &workspace, &sub_docs);

    let dark_css = files_ui::theme::build_stylesheet(files_core::config::ThemePreference::Dark);
    assert!(
        dark_css.contains("scrollbar") && dark_css.contains("slider"),
        "Theme stylesheet must include blue scrollbar slider styling"
    );

    run_real_widget_clicks_after_activate_drop(&core, &workspace);

    let persisted_tabs = core.db.load_tab_session().expect("load_tab_session");
    assert!(
        !persisted_tabs.is_empty(),
        "tab session must persist on close"
    );
    println!("gtk_ui_lifecycle_tests: ALL API AND REAL WIDGET CLICK ASSERTIONS PASSED");
}
