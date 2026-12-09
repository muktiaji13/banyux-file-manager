# BANYUX File Manager - System Architecture

## 1. Architectural Overview

BANYUX File Manager (`banyux-files`, application ID `org.banyux.FileManager`) is a modular native Linux desktop file manager written in Rust (Edition 2021) using GTK4, GIO/GVFS, and WAL-mode SQLite.

The workspace separates filesystem/business logic from GTK4 widget presentation so that core operations remain deterministic, unit-testable without an X11/Wayland server, and non-blocking on low-end hardware.

```text
banyux-file-manager/
├── Cargo.toml
├── apps/
│   └── banyux-files/            # Binary entrypoint, non-root guard, CLI doctor/status-json, GApplication
├── crates/
│   ├── files-core/              # Headless engine: config, SQLite WAL, listing, ops, trash, transfer, search, archives, preview, desktop
│   └── files-ui/                # GTK4 presentation: 3-layer design tokens, virtualized panes, dialogs, split-pane main window
├── packaging/
│   ├── arch/PKGBUILD            # Arch Linux package recipe
│   ├── debian/control           # Debian / Ubuntu 24.04+ / BANYUX OS package control
│   └── desktop/                 # Freedesktop .desktop launcher (MimeType=inode/directory;)
├── resources/icons/hicolor/     # Scalable SVG + 16x16..512x512 PNG application icons
└── scripts/                     # install.sh, uninstall.sh, build-deb.sh
```

## 2. Core Crate (`crates/files-core`)

- `config.rs`: XDG Base Directory resolution (`~/.config/banyux-files/config.toml`, `~/.local/share/banyux-files/files.db`, `~/.cache/banyux-files/thumbnails`). Uses atomic write-temp-fsync-rename persistence with symlink refusal (`O_NOFOLLOW` check) and automatic `.toml.corrupt` self-healing recovery on malformed edits.
- `db.rs`: WAL-mode SQLite persistence with `schema_migrations` tracking for user bookmarks, tab/split session restoration, recently closed tabs (`Ctrl+Shift+T`), recent locations (`recent://`), transfer history, and bounded LRU thumbnail cache accounting.
- `fs_listing.rs`: Non-following `symlink_metadata` (`lstat`) inspection with broken symlink detection, special device/FIFO/socket classification, thread-safe POSIX `getpwuid_r`/`getgrgid_r` owner/group resolution, `statvfs` disk space reporting, and natural sorting.
- `navigation.rs`: `VirtualLocation` (`Filesystem`, `Trash`, `Recent`), URI/tilde/relative path parser, breadcrumb builder, independent `PaneNavState` back/forward stacks, `TabModel` dual-pane split state, and `WorkspaceTabs` session manager.
- `ops.rs`: Streaming 64 KiB chunked file copy (never buffering whole large files into RAM), cross-filesystem move (`rename` with `EXDEV` streaming copy+unlink fallback), collision policies (`Fail`, `Skip`, `Replace`, `AutoRename`), bulk rename (numbered `#` templates and find/replace), symlink creation, Unix permission updates, and `delete_permanent_no_follow_symlinks`.
- `trash.rs`: Freedesktop.org XDG Trash specification implementation (`files/` + RFC-3339 `.trashinfo` with percent-encoded `Path=`), 1-click restoration to original directories, single-item purge, and full Trash emptying.
- `transfer.rs`: Multi-operation background `TransferQueue` running worker threads decoupled from GTK4 rendering, exposing atomic byte/item progress, cancellation flags, retry support, and honest transfer speed/ETA (emitted only after `>= 500 ms` of real elapsed throughput).
- `search.rs`: Cancellable background search engine with scope selection (`CurrentDirectory`, `Recursive`, `Home`, `CustomLocation`), filename, extension, category, byte-size, and modification-date filters, protected against symlink directory loops via `(st_dev, st_ino)` tracking.
- `archive.rs`: Pure-Rust `zip`, `tar`, and `flate2` (`tar.gz`) compression/extraction plus `bsdtar` (`libarchive`) `.tar.xz` and optional `7z` integration. Enforces pre-extraction Zip-Slip and Tar-Slip traversal validation (`validate_safe_archive_relpath`, symlink escape blocking, and no-symlink parent chain verification).
- `thumbnails.rs` & `preview.rs`: Bounded lazy PNG thumbnail generator (`gdk-pixbuf`) with source-mtime/size staleness invalidation and SQLite byte-budget LRU eviction, paired with bounded file previews that refuse special device/FIFO nodes before `open()`.
- `desktop.rs`: XDG `user-dirs.dirs` discovery, `gio::VolumeMonitor` mounted/removable volume enumeration and mount/unmount/eject actions, `gio::AppInfo` MIME handler queries, and shell-free `execve` launching for terminals and user-defined Custom Actions.

## 3. GTK4 UI Crate (`crates/files-ui`)

- `theme.rs`: Three-layer **BANYUX Executive Cobalt & Graphite Slate** CSS token architecture (`Primitive -> Semantic -> Component`) supporting Executive Dark (`#12161F` / `#161B25` / `#2563EB`), Executive Light, and system theme tracking.
- `item_object.rs` & `pane_view.rs`: GObject wrapper (`FileEntryObject`) feeding a virtualized `gio::ListStore` + `gtk4::MultiSelection` shared across `gtk4::ColumnView` (Details), `gtk4::GridView` (Icons with 2-thread bounded async thumbnail decoding), and `gtk4::GridView` (Compact). Only visible rows/cells allocate GTK widgets, keeping 10,000-item directories smooth on low-end CPUs.
- `panels.rs` & `dialogs.rs`: Deduplicated `InfoPreviewPanel` (`F11`), live `TransferQueue` popover, modal Bulk Rename with live preview, Properties & interactive `rwx` Unix permission editor, Archive creation/extraction dialogs, Open With chooser, and 5-tab Settings window.
- `window.rs`: Dolphin-inspired main window orchestrating multi-tab workspace, `F3` dual-pane split view, hybrid breadcrumb/path bar (`Ctrl+L`), collapsible async search bar (`Ctrl+F`), event-driven `gio::FileMonitor` and `gio::VolumeMonitor` updates (zero idle polling), and full keyboard navigation.
