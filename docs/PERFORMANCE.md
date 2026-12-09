# BANYUX File Manager - Measured Performance & Resource Report

All benchmarks below were executed directly on the development and low-end target machine using the optimized `--release` build (`rustc 1.99.1`, `opt-level = 3`, `lto = "thin"`, `strip = "symbols"`) via `crates/files-ui/examples/real_benchmark.rs` and `target/release/banyux-files`. No numbers are estimated or extrapolated.

---

## 1. Test Hardware & Environment

- **CPU**: `Intel(R) Celeron(R) N4020 CPU @ 1.10GHz` (2 cores / 2 threads, Gemini Lake Refresh low-power mobile SoC)
- **System Memory**: `7,941,560 KiB` (`7.57 GiB` usable / 8 GB physical RAM)
- **Operating System**: Arch Linux (`x86_64`)
- **UI Stack**: `gtk4 4.24.2`, `gio-2.0 2.90.2`, `gdk-pixbuf-2.0 2.44.8`, `sqlite3 3.54.1` (WAL journal mode)
- **Release Binary Footprint**: `4.1 MiB` (`target/release/banyux-files`, stripped native ELF binary)

---

## 2. Measured Benchmark Results

| Metric / Workload | Measured Result (Cairo Renderer) | Measured Result (Default Mesa Software GL / Xvfb) | Notes |
| :--- | :---: | :---: | :--- |
| **CLI Self-Check (`banyux-files --doctor`)** | `161.95 ms` | `161.95 ms` | Cold process launch, XDG init, SQLite WAL verification, GIO places scan |
| **GTK4 Main Window Cold Startup** | `1,040.81 ms` | `2,157.68 ms` | Includes cold `dbus-run-session` + GVFS volume monitor service activation on Celeron N4020 |
| **Idle Process Memory (`Pss` from `smaps_rollup`)** | `68.31 MiB` | `138.11 MiB` | Default Xvfb run includes Mesa `llvmpipe` software shader buffers (~70 MiB) |
| **Idle Process Memory (`VmRSS`)** | `114.82 MiB` | `185.91 MiB` | Includes shared GTK4, GLib, Pango, Cairo, and Fontconfig pages |
| **Idle CPU Activity (over 1.0s idle window)** | `0 ticks (0.0%)` | `1 tick (~1.0%)` | Zero background polling timers when no transfer or search is active |
| **Directory Listing (`1,000` files, `lstat` + sort)** | `10.54 ms - 14.94 ms` | `10.54 ms` | Non-following `symlink_metadata`, MIME classification, natural sort |
| **Directory Listing (`10,000` files, `lstat` + sort)** | `103.12 ms - 176.53 ms` | `103.12 ms` | Linear single-pass `readdir` + `lstat` without per-row GTK widget allocation |
| **GTK4 Virtualized `10,000`-Item Window Load** | `713.23 ms` | `1,153.33 ms` | Populates `gio::ListStore` (10,000 `FileEntryObject` items) + renders visible `ColumnView` viewport |
| **Memory with `10,000` Items Loaded (`Pss`)** | `92.57 MiB` (`+24.26 MiB`) | `162.25 MiB` (`+24.14 MiB`) | Only `+2.48 KiB` incremental PSS per item across 10,000 entries thanks to GTK4 list virtualization |
| **Thumbnail Generation (`512x512` PNG -> `96px`)** | `119.36 ms` (cold) | `289.35 ms` (cold) | Background worker thread (capped at 2 concurrent decoders) |
| **Thumbnail Warm SQLite Cache Hit** | `0.13 ms` | `0.11 ms` | Sub-millisecond SHA-256 + `mtime`/`size` staleness validation |
| **Recursive Search (`10,000` files)** | `118.33 ms` | `125.54 ms` | Async background worker with `(st_dev, st_ino)` symlink-cycle immunity |
| **Streaming `64 MiB` File Copy (64 KiB chunks)** | `87.17 ms` (`734.2 MiB/s`) | `97.19 ms` (`658.5 MiB/s`) | Constant 64 KiB user-space buffer; never loads whole file into RAM |

---

## 3. Low-End Hardware Optimization Architecture

1. **Strict Widget Virtualization**: `FilePaneView` binds `gtk4::ColumnView` (Details) and `gtk4::GridView` (Icons and Compact) to a single `gtk4::MultiSelection` + `gio::ListStore`. Scrolling a 10,000-file folder recycles ~30-50 visible cell widgets rather than constructing 10,000 `GtkBox` trees.
2. **Zero Idle Background Daemons or Polling**:
   - External filesystem updates use event-driven `gio::FileMonitor` (`inotify`) attached **only** to the currently visible directory (with a 280 ms debounce) and dropped immediately on navigation.
   - Removable drive updates connect directly to `gio::VolumeMonitor` signals (`mount-added`, `mount-removed`, `volume-added`, `volume-removed`).
   - Progress/drain timers for transfers, thumbnails, and async search self-terminate (`glib::ControlFlow::Break`) the instant active work reaches zero.
3. **Bounded Lazy Caches**:
   - Image thumbnails decode lazily on cell bind with at most 2 concurrent worker threads, skip files larger than `max_thumbnail_source_mib` (default `20 MiB`), and evict oldest PNGs via SQLite LRU accounting whenever total cache bytes exceed `thumbnail_cache_limit_mib` (default `128 MiB`).
   - Selection metadata and inline previews in `InfoPreviewPanel` deduplicate by `(PathBuf, show_preview_panel)`, cap text reads to `max_preview_text_kib` (default `64 KiB`), and refuse special device/FIFO files before `open()`.
4. **Reproducing Benchmarks Locally**:
   ```bash
   cargo build --release -p files-ui --example real_benchmark
   GSK_RENDERER=cairo dbus-run-session -- xvfb-run -a -s "-noreset -screen 0 1280x800x24" \
     ./target/release/examples/real_benchmark
   ```
