// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Real hardware & GTK4 release benchmark harness for BANYUX File Manager.
// Measures actual directory listing (1k & 10k files), virtualized GTK4 window load,
// /proc/self/smaps_rollup PSS & VmRSS, idle CPU ticks, thumbnail generation,
// recursive search, and streaming 64 MiB copy throughput.

use files_core::config::{AppPaths, SortKey, SortOrder};
use files_core::fs_listing::read_directory;
use files_core::navigation::VirtualLocation;
use files_core::ops::{copy_path_streaming, CollisionPolicy};
use files_core::search::{run_search_blocking, SearchQuery};
use files_core::FileManagerCore;
use files_ui::BanyuxFilesWindow;
use gtk4::gio::ApplicationFlags;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::Application;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

fn read_proc_kib(file: &str, prefix: &str) -> Option<u64> {
    let raw = fs::read_to_string(file).ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            let num_str = rest.split_whitespace().next()?;
            return num_str.parse::<u64>().ok();
        }
    }
    None
}

fn read_cpu_model() -> String {
    let Ok(raw) = fs::read_to_string("/proc/cpuinfo") else {
        return "Unknown Linux CPU".to_string();
    };
    for line in raw.lines() {
        if let Some((_, val)) = line.split_once(':') {
            if line.starts_with("model name") {
                return val.trim().to_string();
            }
        }
    }
    "Linux CPU".to_string()
}

fn read_proc_cpu_jiffies() -> u64 {
    let Ok(raw) = fs::read_to_string("/proc/self/stat") else {
        return 0;
    };
    let Some((_, after_comm)) = raw.rsplit_once(") ") else {
        return 0;
    };
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // After ') ', index 11 is utime (field 14) and index 12 is stime (field 15)
    let utime = fields
        .get(11)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let stime = fields
        .get(12)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    utime + stime
}

fn write_valid_png(path: &Path) {
    let pb = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 512, 512)
        .expect("create pixbuf");
    pb.fill(0x2563ebff);
    pb.savev(path, "png", &[]).expect("save png");
}

fn pump_events_for(ms: u64) {
    let ctx = glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if !ctx.iteration(false) {
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

fn main() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let dir_1k = home.join("bench_1k");
    let dir_10k = home.join("bench_10k");
    fs::create_dir_all(&dir_1k).expect("dir_1k");
    fs::create_dir_all(&dir_10k).expect("dir_10k");

    for i in 0..1_000 {
        fs::write(
            dir_1k.join(format!("item_{i:04}.txt")),
            "sample benchmark payload\n",
        )
        .expect("write 1k");
    }
    for i in 0..10_000 {
        let ext = if i % 5 == 0 { "rs" } else { "dat" };
        fs::write(
            dir_10k.join(format!("entry_{i:05}.{ext}")),
            "0123456789abcdef",
        )
        .expect("write 10k");
    }

    let paths = AppPaths::from_roots(
        &home,
        &tmp.path().join("cfg"),
        &tmp.path().join("data"),
        &tmp.path().join("cache"),
    );
    let core = FileManagerCore::initialize(paths).expect("init core");

    // 1. Directory listing 1,000 files
    let t0 = Instant::now();
    let snap_1k =
        read_directory(&dir_1k, false, SortKey::Name, SortOrder::Ascending, true).expect("read 1k");
    let list_1k_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(snap_1k.entries.len(), 1_000);

    // 2. Directory listing 10,000 files
    let t1 = Instant::now();
    let snap_10k = read_directory(&dir_10k, false, SortKey::Name, SortOrder::Ascending, true)
        .expect("read 10k");
    let list_10k_ms = t1.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(snap_10k.entries.len(), 10_000);

    // 3. Thumbnail generation cold vs warm cache
    let img_path = home.join("sample_512.png");
    write_valid_png(&img_path);
    let t_th_cold = Instant::now();
    let _ = core
        .thumbnails
        .get_or_generate(&img_path, 96, 20, 128)
        .expect("cold thumb");
    let thumb_cold_ms = t_th_cold.elapsed().as_secs_f64() * 1000.0;

    let t_th_warm = Instant::now();
    let _ = core
        .thumbnails
        .get_or_generate(&img_path, 96, 20, 128)
        .expect("warm thumb");
    let thumb_warm_ms = t_th_warm.elapsed().as_secs_f64() * 1000.0;

    // 4. Recursive search across 10,000 files
    let cancel = AtomicBool::new(false);
    let q = SearchQuery::simple_recursive(dir_10k.clone(), "entry_0999", false);
    let t_srch = Instant::now();
    let srch_snap = run_search_blocking(&q, &cancel);
    let search_10k_ms = t_srch.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(srch_snap.results.len(), 10);

    // 5. Streaming 64 MiB copy throughput
    let big_src = home.join("payload_64m.bin");
    let big_dst = home.join("payload_64m_copy.bin");
    let chunk_1m = vec![0x5Au8; 1024 * 1024];
    {
        use std::io::Write;
        let mut f = fs::File::create(&big_src).expect("create 64m");
        for _ in 0..64 {
            f.write_all(&chunk_1m).expect("write 1m");
        }
        f.sync_all().expect("sync 64m");
    }
    let mut copied_bytes = 0u64;
    let t_cp = Instant::now();
    copy_path_streaming(
        &big_src,
        &big_dst,
        CollisionPolicy::Replace,
        &cancel,
        &mut |delta, _path| {
            copied_bytes += delta;
        },
    )
    .expect("copy 64m");
    let copy_64m_ms = t_cp.elapsed().as_secs_f64() * 1000.0;
    let copy_mib_per_s = 64.0 / (copy_64m_ms / 1000.0);
    assert_eq!(copied_bytes, 64 * 1024 * 1024);

    // 6. GTK4 Window cold startup, 10,000-item virtualized load, PSS/VmRSS, and 1s idle CPU
    let app = Application::builder()
        .application_id("org.banyux.FileManager.PerfBench")
        .flags(ApplicationFlags::NON_UNIQUE)
        .build();

    let core_ui = core.clone();
    let home_ui = home.clone();
    let dir_10k_ui = dir_10k.clone();

    app.connect_activate(move |gtk_app| {
        let t_win = Instant::now();
        let win = BanyuxFilesWindow::build(
            gtk_app,
            core_ui.clone(),
            vec![VirtualLocation::Filesystem(home_ui.clone())],
        );
        win.present();
        pump_events_for(60);
        let window_startup_ms = t_win.elapsed().as_secs_f64() * 1000.0;

        let idle_pss_kib = read_proc_kib("/proc/self/smaps_rollup", "Pss:").unwrap_or(0);
        let idle_rss_kib = read_proc_kib("/proc/self/status", "VmRSS:").unwrap_or(0);

        // Measure 1.0 second of idle main-loop waiting
        let j0 = read_proc_cpu_jiffies();
        std::thread::sleep(Duration::from_millis(250));
        pump_events_for(750);
        let j1 = read_proc_cpu_jiffies();
        let idle_cpu_jiffies_1s = j1.saturating_sub(j0);

        // Navigate virtualized ColumnView to 10,000-item directory
        let t_v10k = Instant::now();
        win.navigate_to(VirtualLocation::Filesystem(dir_10k_ui.clone()));
        pump_events_for(60);
        let ui_10k_load_ms = t_v10k.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(win.active_entry_count(), 10_000);
        let loaded_10k_pss_kib = read_proc_kib("/proc/self/smaps_rollup", "Pss:").unwrap_or(0);

        let report = serde_json::json!({
            "cpu_model": read_cpu_model(),
            "total_ram_kib": read_proc_kib("/proc/meminfo", "MemTotal:").unwrap_or(0),
            "list_1000_files_ms": (list_1k_ms * 100.0).round() / 100.0,
            "list_10000_files_ms": (list_10k_ms * 100.0).round() / 100.0,
            "gtk4_window_startup_ms": (window_startup_ms * 100.0).round() / 100.0,
            "gtk4_10000_virtualized_load_ms": (ui_10k_load_ms * 100.0).round() / 100.0,
            "idle_pss_mib": ((idle_pss_kib as f64 / 1024.0) * 100.0).round() / 100.0,
            "idle_rss_mib": ((idle_rss_kib as f64 / 1024.0) * 100.0).round() / 100.0,
            "loaded_10k_pss_mib": ((loaded_10k_pss_kib as f64 / 1024.0) * 100.0).round() / 100.0,
            "idle_cpu_ticks_per_1s": idle_cpu_jiffies_1s,
            "thumbnail_cold_512px_ms": (thumb_cold_ms * 100.0).round() / 100.0,
            "thumbnail_warm_cache_ms": (thumb_warm_ms * 100.0).round() / 100.0,
            "search_10000_files_ms": (search_10k_ms * 100.0).round() / 100.0,
            "streaming_copy_64mib_ms": (copy_64m_ms * 100.0).round() / 100.0,
            "streaming_copy_mib_per_sec": (copy_mib_per_s * 10.0).round() / 10.0,
        });
        println!("BENCHMARK_JSON_START");
        println!("{}", serde_json::to_string_pretty(&report).expect("json"));
        println!("BENCHMARK_JSON_END");

        win.gtk_window().close();
    });

    app.run_with_args(&["real_benchmark"]);
}
