// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// BANYUX File Manager (`banyux-files` / `org.banyux.FileManager`)
// Native Linux Rust + GTK4 desktop file manager inspired by KDE Dolphin.

use files_core::config::{AppPaths, ViewMode};
use files_core::desktop::{discover_standard_places, resolve_terminal_executable};
use files_core::navigation::{parse_location_input, VirtualLocation};
use files_core::FileManagerCore;
use files_ui::BanyuxFilesWindow;
use gtk4::gio::ApplicationFlags;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::Application;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const APP_ID: &str = "org.banyux.FileManager";
const APP_NAME: &str = "BANYUX File Manager";
const BIN_NAME: &str = "banyux-files";

#[derive(Debug, Clone)]
struct CliOptions {
    show_help: bool,
    show_version: bool,
    run_doctor: bool,
    status_json: bool,
    demo_split: bool,
    demo_icons: bool,
    maximize: bool,
    quit_after_ms: Option<u64>,
    locations: Vec<String>,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            show_help: false,
            show_version: false,
            run_doctor: false,
            status_json: false,
            demo_split: false,
            demo_icons: false,
            maximize: true,
            quit_after_ms: None,
            locations: Vec::new(),
        }
    }
}

#[derive(Serialize)]
struct StatusReport {
    app_name: &'static str,
    app_id: &'static str,
    executable: &'static str,
    version: &'static str,
    non_root_uid: u32,
    config_file: String,
    database_file: String,
    thumbnails_dir: String,
    trash_dir: String,
    sqlite_journal_mode: String,
    theme: String,
    default_view_mode: String,
    standard_places_count: usize,
    storage_devices_count: usize,
    terminal_executable: Option<String>,
    archive_formats_supported: Vec<&'static str>,
    media_and_metadata_backends: Vec<&'static str>,
}

fn is_running_as_root() -> bool {
    // SAFETY: `geteuid` is a thread-safe POSIX syscall taking no arguments.
    unsafe { libc::geteuid() == 0 }
}

fn current_euid() -> u32 {
    // SAFETY: `geteuid` is a thread-safe POSIX syscall taking no arguments.
    unsafe { libc::geteuid() }
}

fn parse_cli_args() -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => opts.show_help = true,
            "-V" | "--version" => opts.show_version = true,
            "--doctor" => opts.run_doctor = true,
            "--status-json" => opts.status_json = true,
            "--demo-split" => opts.demo_split = true,
            "--demo-icons" => opts.demo_icons = true,
            "--maximize" => opts.maximize = true,
            "--no-maximize" => opts.maximize = false,
            "--quit-after-ms" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "Missing numeric value after --quit-after-ms".to_string())?;
                let ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid milliseconds value '{raw}'"))?;
                opts.quit_after_ms = Some(ms.clamp(100, 60_000));
            }
            other if other.starts_with('-') => {
                return Err(format!(
                    "Unknown option '{other}'. Run '{BIN_NAME} --help'."
                ));
            }
            location => opts.locations.push(location.to_string()),
        }
    }

    Ok(opts)
}

fn print_help() {
    println!(
        "{APP_NAME} ({BIN_NAME}) v{}
Application ID: {APP_ID}

USAGE:
    {BIN_NAME} [OPTIONS] [PATH | URI]...

ARGUMENTS:
    [PATH | URI]...        Open one or more folders or URIs (/, ~/Downloads, file://, trash://, recent://)

OPTIONS:
    -h, --help             Print this help information
    -V, --version          Print version information
        --doctor           Run environment, XDG storage, SQLite WAL, and backend health checks
        --status-json      Print structured JSON health and configuration summary
        --maximize         Start main application window maximized
        --demo-split       Open with dual-pane Split View enabled
        --demo-icons       Open with Icon Grid view selected
        --quit-after-ms N  Automatically close window after N milliseconds (headless QA/benchmarks)",
        env!("CARGO_PKG_VERSION")
    );
}

fn detect_archive_formats() -> Vec<&'static str> {
    let mut formats = vec!["zip (pure-rust)", "tar (pure-rust)", "tar.gz (pure-rust)"];
    if find_bin("bsdtar").is_some() || find_bin("tar").is_some() {
        formats.push("tar.xz (libarchive/tar)");
        formats.push("tar.zst (zstandard)");
    }
    if find_bin("7z").is_some() || find_bin("7zz").is_some() {
        formats.push("7z (7-zip create/extract)");
    }
    formats
}

fn detect_media_and_metadata_backends() -> Vec<&'static str> {
    let mut list = vec![
        "gdk-pixbuf (raster/svg thumbnails)",
        "xattr + sqlite (tags/rating/comments)",
        "sqlite search index cache + content grep",
        "freedesktop recently-used.xbel",
        "proc-mounts + statvfs partitions",
    ];
    if find_bin("pdftoppm").is_some() {
        list.push("pdftoppm (PDF page-1 visual renderer)");
    }
    if find_bin("ffmpeg").is_some() {
        list.push("ffmpeg (video frame thumbnailer)");
    }
    if find_bin("ffprobe").is_some() {
        list.push("ffprobe (audio/video codec & duration)");
    }
    if find_bin("gio").is_some() {
        list.push("gio/gvfs (remote sftp/smb/ftp/davs)");
    }
    if find_bin("udisksctl").is_some() {
        list.push("udisksctl (removable drive mount)");
    }
    if find_bin("plocate").is_some() || find_bin("locate").is_some() {
        list.push("plocate/locate (external index)");
    }
    list
}

fn find_bin(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(name);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

fn build_status_report(core: &FileManagerCore) -> Result<StatusReport, String> {
    let cfg = core.config();
    let jmode = core.db.journal_mode().map_err(|e| e.to_string())?;
    let cfg_root = core.paths.config_dir.parent().unwrap_or(Path::new("/tmp"));
    let places = discover_standard_places(&core.paths.home_dir, cfg_root);
    let devices = files_core::desktop::list_mounted_and_removable_devices();
    let term = resolve_terminal_executable(cfg.terminal_executable.as_deref())
        .map(|p| p.display().to_string());

    Ok(StatusReport {
        app_name: APP_NAME,
        app_id: APP_ID,
        executable: BIN_NAME,
        version: env!("CARGO_PKG_VERSION"),
        non_root_uid: current_euid(),
        config_file: core.paths.config_file.display().to_string(),
        database_file: core.paths.database_file.display().to_string(),
        thumbnails_dir: core.paths.thumbnails_dir.display().to_string(),
        trash_dir: core.paths.trash_dir.display().to_string(),
        sqlite_journal_mode: jmode,
        theme: format!("{:?}", cfg.theme),
        default_view_mode: format!("{:?}", cfg.default_view_mode),
        standard_places_count: places.len(),
        storage_devices_count: devices.len(),
        terminal_executable: term,
        archive_formats_supported: detect_archive_formats(),
        media_and_metadata_backends: detect_media_and_metadata_backends(),
    })
}

fn run_doctor(core: &FileManagerCore) -> ExitCode {
    match build_status_report(core) {
        Ok(rep) => {
            println!("{APP_NAME} Doctor ({APP_ID})");
            println!("  Version           : {}", rep.version);
            println!(
                "  Effective UID     : {} (non-root verified)",
                rep.non_root_uid
            );
            println!("  Config File       : {}", rep.config_file);
            println!(
                "  SQLite Database   : {} (journal={})",
                rep.database_file, rep.sqlite_journal_mode
            );
            println!("  Thumbnail Cache   : {}", rep.thumbnails_dir);
            println!("  XDG Trash Root    : {}", rep.trash_dir);
            println!("  XDG Places Found  : {}", rep.standard_places_count);
            println!("  Storage Devices   : {}", rep.storage_devices_count);
            println!(
                "  Terminal Backend  : {}",
                rep.terminal_executable
                    .as_deref()
                    .unwrap_or("not found (optional)")
            );
            println!(
                "  Archive Backends  : {}",
                rep.archive_formats_supported.join(", ")
            );
            println!(
                "  Active Backends   : {}",
                rep.media_and_metadata_backends.join(", ")
            );
            if rep.sqlite_journal_mode.eq_ignore_ascii_case("wal") {
                println!("Result: PASS");
                ExitCode::SUCCESS
            } else {
                eprintln!("Result: FAIL (expected WAL SQLite journal mode)");
                ExitCode::from(2)
            }
        }
        Err(err) => {
            eprintln!("Doctor check failed: {err}");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    if is_running_as_root() {
        eprintln!(
            "Error: {APP_NAME} ({BIN_NAME}) refuses to run as root (UID 0). Run as a regular desktop user."
        );
        return ExitCode::from(1);
    }

    let opts = match parse_cli_args() {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("Error: {msg}");
            return ExitCode::from(2);
        }
    };

    if opts.show_help {
        print_help();
        return ExitCode::SUCCESS;
    }
    if opts.show_version {
        println!("{BIN_NAME} {} ({APP_ID})", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    let paths = match AppPaths::from_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to resolve XDG user directories: {e}");
            return ExitCode::from(1);
        }
    };
    let core = match FileManagerCore::initialize(paths) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to initialize {APP_NAME} core storage: {e}");
            return ExitCode::from(1);
        }
    };

    if opts.run_doctor {
        return run_doctor(&core);
    }
    if opts.status_json {
        return match build_status_report(&core)
            .and_then(|r| serde_json::to_string_pretty(&r).map_err(|e| e.to_string()))
        {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Failed to generate status JSON: {e}");
                ExitCode::from(2)
            }
        };
    }

    let cwd = std::env::current_dir().ok();
    let mut initial_locs: Vec<VirtualLocation> = Vec::new();
    for raw in &opts.locations {
        match parse_location_input(raw, &core.paths.home_dir, cwd.as_deref()) {
            Ok(loc) => initial_locs.push(loc),
            Err(err) => {
                eprintln!("Warning: ignoring invalid startup location '{raw}': {err}");
            }
        }
    }

    let non_unique = std::env::var("BANYUX_FILES_NON_UNIQUE").ok().as_deref() == Some("1")
        || opts.quit_after_ms.is_some();
    let flags = if non_unique {
        ApplicationFlags::NON_UNIQUE
    } else {
        ApplicationFlags::empty()
    };

    // Prefer the fast Cairo GSK renderer when unset so low-end Intel GPUs avoid Vulkan/NGL probe overhead
    if std::env::var_os("GSK_RENDERER").is_none() {
        std::env::set_var("GSK_RENDERER", "cairo");
    }

    let app = Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();

    let opts_activate = opts.clone();
    app.connect_activate(move |gtk_app| {
        let win = BanyuxFilesWindow::build(gtk_app, core.clone(), initial_locs.clone());
        if opts_activate.maximize {
            win.gtk_window().maximize();
        }
        if opts_activate.demo_icons {
            win.set_view_mode(ViewMode::Icons);
        }
        if opts_activate.demo_split {
            win.toggle_split_view();
        }
        if opts_activate.demo_split || opts_activate.demo_icons {
            win.select_first_item();
        }
        win.present();

        if let Some(ms) = opts_activate.quit_after_ms {
            let gtk_win = win.gtk_window().clone();
            glib::timeout_add_local(Duration::from_millis(ms), move || {
                gtk_win.close();
                glib::ControlFlow::Break
            });
        }
    });

    // Pass only program name to GTK so our custom CLI arguments do not confuse GApplication
    let prog = std::env::args()
        .next()
        .unwrap_or_else(|| BIN_NAME.to_string());
    let code = app.run_with_args(&[prog]);
    ExitCode::from(code.value() as u8)
}
