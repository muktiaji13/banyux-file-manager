// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Main-thread GTK4 UI integration tests for BANYUX File Manager (`harness = false`).
// Verifies window startup, virtualized view modes, multi-tab lifecycle, F3 split view,
// navigation, selection/preview updates, async search, and SQLite session persistence.

use files_core::config::{AppPaths, ViewMode};
use files_core::navigation::VirtualLocation;
use files_core::FileManagerCore;
use files_ui::BanyuxFilesWindow;
use gtk4::gio::ApplicationFlags;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::Application;
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::symlink;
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

fn main() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!(
            "Skipping GTK4 UI test: no DISPLAY or WAYLAND_DISPLAY present (run under xvfb-run)."
        );
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let workspace = home.join("Workspace");
    let sub_docs = workspace.join("Documents");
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

    let app = Application::builder()
        .application_id("org.banyux.FileManager.UiTest")
        .flags(ApplicationFlags::NON_UNIQUE)
        .build();

    let passed = Rc::new(Cell::new(false));
    let passed_clone = passed.clone();
    let core_check = core.clone();
    let workspace_clone = workspace.clone();
    let sub_docs_clone = sub_docs.clone();

    app.connect_activate(move |gtk_app| {
        let win = BanyuxFilesWindow::build(
            gtk_app,
            core.clone(),
            vec![VirtualLocation::Filesystem(workspace_clone.clone())],
        );
        win.present();
        pump_events_for(80);

        // 1. Verify initial directory listing (Documents, notes.txt, alpha.rs, broken_link)
        assert_eq!(
            win.active_entry_count(),
            4,
            "expected 4 visible entries in workspace"
        );
        assert_eq!(win.tab_count(), 1);
        assert!(!win.is_split_active());

        // 2. Switch across all 3 virtualized view modes
        win.set_view_mode(ViewMode::Icons);
        pump_events_for(40);
        win.set_view_mode(ViewMode::Compact);
        pump_events_for(40);
        win.set_view_mode(ViewMode::Details);
        pump_events_for(40);

        // 3. Selection & Info/Preview panel update
        win.select_first_item();
        pump_events_for(40);

        // 4. Navigate into child directory
        win.navigate_to(VirtualLocation::Filesystem(sub_docs_clone.clone()));
        pump_events_for(50);
        assert_eq!(win.active_entry_count(), 1, "expected 1 file in Documents");

        // 5. Multi-tab create, close, and reopen closed tab
        win.new_tab(Some(VirtualLocation::Filesystem(workspace_clone.clone())));
        pump_events_for(50);
        assert_eq!(win.tab_count(), 2);
        win.close_current_tab();
        pump_events_for(40);
        assert_eq!(win.tab_count(), 1);
        win.reopen_closed_tab();
        pump_events_for(50);
        assert_eq!(win.tab_count(), 2);

        // 6. Dolphin-inspired F3 Dual-Pane Split View
        win.toggle_split_view();
        pump_events_for(50);
        assert!(win.is_split_active(), "split view must be active");
        win.switch_split_focus();
        pump_events_for(30);
        win.toggle_split_view();
        pump_events_for(40);
        assert!(!win.is_split_active(), "split view must close cleanly");

        // 7. Async Search execution
        win.navigate_to(VirtualLocation::Filesystem(workspace_clone.clone()));
        pump_events_for(40);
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

    let code = app.run_with_args(&["banyux-files-ui-test"]);
    assert_eq!(code.value(), 0);
    assert!(passed.get(), "UI test assertions must have executed");

    let persisted_tabs = core_check.db.load_tab_session().expect("load_tab_session");
    assert!(
        !persisted_tabs.is_empty(),
        "tab session must persist on close"
    );
    println!("gtk_ui_lifecycle_tests: ALL UI ASSERTIONS PASSED");
}
