# BANYUX File Manager - Initial Repository & Environment Audit

**Application Name:** BANYUX File Manager  
**Executable:** `banyux-files`  
**Application ID:** `org.banyux.FileManager`  
**Audit Date:** 2026-12-09  
**Repository Path:** `/home/mukti/Projects/SO/banyux-file-manager`

---

## 1. Repository & Ecosystem Findings

1. **Workspace Context:**
   - Companion BANYUX OS desktop applications reside under `/home/mukti/Projects/SO/` (`banyux-control-center`, `banyux-quick-action`, `banyux-desktop-remote`, `banyux-app-hub`, and `banyux-browser`), while `MukutistSh` resides under `/home/mukti/Projects/MukutistSh/`.
   - No prior `banyux-file-manager` or `banyux-files` repository existed on disk. A fresh, standalone Rust workspace has been initialized at `/home/mukti/Projects/SO/banyux-file-manager` so no existing project is disturbed.
2. **Ecosystem Conventions to Preserve:**
   - **License:** `GPL-3.0-or-later`.
   - **Visual Design Language:** Three-layer **BANYUX Executive Cobalt & Graphite Slate** token system (`#2563EB` / `#3B82F6` / `#60A5FA` accents on `#131720` / `#171C26` / `#1B212E` / `#202736` dark slate surfaces, with full light-theme support `#F8FAFC` / `#FFFFFF` / `#1D4ED8`).
   - **Desktop Health & Diagnostics CLI:** Standard `--version`, `--help`, `--doctor`, and `--status-json` flags for seamless integration with BANYUX Control Center and BANYUX App Hub.
   - **Typography & Punctuation Hygiene:** Zero em-dash characters anywhere in source code, UI strings, comments, or documentation.
3. **Reference Workflow Audit (`dolphin-master.zip`):**
   - Inspected KDE Dolphin's upstream module layout (`DolphinMainWindow`, `DolphinTabPage` hosting primary + optional secondary `DolphinViewContainer` for `F3` split view, `KFileItemModel` virtualized item views, `FilterBar` / `Search::Bar`, `PlacesPanel`, `InformationPanel`, and `DolphinStatusBar` with free-space gauge).
   - BANYUX File Manager adopts Dolphin's high-efficiency dual-pane, multi-tab, hybrid breadcrumb/path-entry, and panel-toggle workflow while implementing a 100% original Rust + GTK4 architecture and BANYUX Executive Blue visual identity.

---

## 2. Host Toolchain & Dependency Assessment

Verified directly on the Arch Linux development host:

| Component | Detected Version | Role in BANYUX File Manager |
|---|---|---|
| `rustc` / `cargo` | `1.99.1` (Edition 2021) | Primary language & workspace build system |
| `gtk4` | `4.24.2` (`gtk4` crate `0.9.7`) | Native Linux UI & virtualized `ColumnView` / `GridView` |
| `gio-2.0` / `glib-2.0` | `2.90.2` (`gio` / `glib` `0.20.12`) | `GFile`, MIME detection, `AppInfo`, `VolumeMonitor`, Trash |
| `gdk-pixbuf-2.0` | `2.44.8` (`gdk-pixbuf` `0.20.10`) | Bounded scaled image decoding for lazy thumbnails & previews |
| `sqlite3` | `3.54.1` (`rusqlite` `0.32.1`) | WAL-mode storage for bookmarks, tab sessions, transfer log, thumbnail LRU index |
| `zip` / `tar` / `flate2` | `2.6.1` / `0.4.46` / `1.1.11` | Pure-Rust ZIP, TAR, and TAR.GZ archive inspection, creation, and safe extraction |
| `bsdtar` (`libarchive`) | `3.8.11` (`/usr/bin/bsdtar`) | Validated TAR.XZ creation/extraction backend (with optional `/usr/bin/7z` for `.7z`) |
| `xvfb-run` / `import` | Installed | Headless GTK4 integration tests and live UI screenshot verification |

**Packaging Tool Note:** `makepkg` and `desktop-file-validate` are installed on the Arch Linux host; `dpkg-deb` is not installed on Arch, so Debian packaging will provide complete `DEBIAN/control` staging and build scripts (`scripts/build-deb.sh`) that validate layout and invoke `dpkg-deb` automatically on Ubuntu/Debian/BANYUX OS hosts.

---

## 3. Architecture Assessment

To keep compile times low, maintain strict separation between filesystem safety logic and GTK widgets, and enable fast deterministic unit/integration testing, the workspace is structured into three crates:

```text
banyux-file-manager/
├── Cargo.toml
├── docs/
│   ├── PROJECT_AUDIT.md
│   ├── ARCHITECTURE.md
│   ├── FEATURES.md
│   ├── SHORTCUTS.md
│   ├── SECURITY.md
│   ├── PERFORMANCE.md
│   └── PACKAGING.md
├── crates/
│   ├── files-core/      # Config, WAL SQLite, safe listing, nav/tabs/split model, async ops,
│   │                    # transfer queue, XDG Trash + restore, async search, safe archives,
│   │                    # bounded thumbnail LRU cache, safe previews, XDG/terminal/device helpers
│   └── files-ui/        # 3-layer BANYUX Executive Blue GTK4 CSS, virtualized GObject ListStore
│                        # views (Icons/Compact/Details), Places sidebar, F3 Split View, tabs,
│                        # search bar, preview/info panel, context menus, transfer drawer, settings
├── apps/
│   └── banyux-files/    # Non-root guard, fast CLI (--doctor, --status-json), GTK4 app launcher
├── resources/icons/     # Scalable SVG + 16x16..512x512 hicolor PNG icons
├── packaging/           # Freedesktop .desktop entry, Arch PKGBUILD, Debian package metadata
└── scripts/             # install.sh, uninstall.sh, build-deb.sh
```

---

## 4. Key Risks & Mitigations

1. **UI Freeze on Large Directories (10,000+ entries):**
   - *Mitigation:* Never instantiate one `gtk4::Box` per file via `FlowBox`/`ListBox` for directory contents. Use `gio::ListStore` with a lightweight `GObject` item model (`FileEntryObject`) bound to virtualized `gtk4::ColumnView` (Details) and `gtk4::GridView` (Icons & Compact) via `SignalListItemFactory`, combined with background directory enumeration.
2. **Symlink Traversal & Recursive Delete Data Loss:**
   - *Mitigation:* Default delete moves items to Freedesktop Trash with `.trashinfo` metadata supporting 1-click Restore. Permanent deletion requires explicit confirmation, inspects `fs::symlink_metadata` (`lstat`), unlinks symlinks directly, and never recurses into symlinked directories.
3. **Malicious Archive Path Traversal (Zip-Slip / Tar-Slip):**
   - *Mitigation:* Pre-validate every archive member path and link target in Rust before writing a single byte. Reject absolute paths, `..` components, NUL bytes, symlink/hardlink targets escaping the canonical destination directory, and symlinked intermediate extraction directories.
4. **Blocking Special Files (`FIFO`, `/dev/*`, sockets) During Preview/Search:**
   - *Mitigation:* Check `FileType` via `symlink_metadata` / `metadata` before opening any file for preview, thumbnailing, hashing, or copying. Only regular files (`is_file()`) within configured byte limits are opened for preview/thumbnailing.
5. **Shell Injection via Filenames in Terminal / Custom Actions:**
   - *Mitigation:* Never pass paths through `sh -c`. Spawn terminal emulators, archive helpers, and custom actions exclusively via `std::process::Command::new(program).args(...)` with validated working directories.

---

## 5. Staged Implementation Plan & Estimated Complexity

| Stage | Scope | Complexity | Verification |
|---|---|---|---|
| **Stage 0** | Audit, workspace layout, `PROJECT_AUDIT.md`, baseline dependencies | Low | Audit doc + workspace `cargo check` |
| **Stage 1** | Core config/SQLite/listing/navigation + GTK4 window, Places, virtualized views, breadcrumb/location bar | High | FS listing & nav unit tests + Xvfb window boot |
| **Stage 2** | Async file ops (copy/move/rename/bulk-rename/mkdir/touch/dup/symlink), XDG Trash + restore, transfer queue | High | Async ops, collision, cancellation & Trash tests |
| **Stage 3** | Multi-tab management (new/close/reorder/duplicate/reopen/session) + `F3` Dual-Pane Split View | Medium | Tab, split-pane & session persistence tests |
| **Stage 4** | Async cancellable search engine with filters, 3 view modes, multi-column sorting, Properties & Permissions dialog | Medium | Search filter, cycle-prevention & cancel tests |
| **Stage 5** | Bounded lazy thumbnail cache (`gdk-pixbuf` + SQLite LRU) + Preview & Information Panel (`F11`) | Medium | Thumbnail LRU eviction & special-file safety tests |
| **Stage 6** | Dynamic context menus, hardened ZIP/TAR/TAR.GZ/TAR.XZ archive create/preview/extract, Open With | High | Zip-Slip / Tar-Slip traversal & corrupt archive tests |
| **Stage 7** | Removable devices (`VolumeMonitor`), Open in Terminal, clipboard/DnD, 5-category Settings window | Medium | Settings corruption recovery & desktop action tests |
| **Stage 8** | Low-end hardware tuning, `/proc/self/smaps_rollup` PSS & 10k-file benchmarks, security regression suite | Medium | `PERFORMANCE.md` real measurements + full `cargo test` |
| **Stage 9** | Icons, `.desktop`, `install.sh`/`uninstall.sh`, Arch/Debian packaging, full docs, live Xvfb screenshots | Medium | Clean prefix install/uninstall test + Xvfb PNGs |
