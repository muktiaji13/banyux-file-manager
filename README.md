# BANYUX File Manager (`banyux-files`)

**BANYUX File Manager** (`org.banyux.FileManager`) is a native Linux desktop file manager written in **Rust** and **GTK4**, inspired by the workflow productivity of KDE Dolphin with an original **BANYUX Executive Cobalt & Graphite Slate** visual identity.

Designed for **BANYUX OS**, **Ubuntu 24.04+**, **Arch Linux**, and compatible Linux distributions, it delivers responsive dual-pane file management, virtualized directory views, safe background transfers, Freedesktop Trash integration, asynchronous search, and hardened archive operations while staying lightweight on low-end hardware (including Intel Celeron N4020 / 8 GB RAM laptops).

---

## Key Capabilities

- **Virtualized Views (`Details`, `Icons`, `Compact`)**: Uses `gio::ListStore` with `gtk4::ColumnView` and `gtk4::GridView` so 10,000-file directories allocate widgets only for visible viewport rows.
- **Dolphin-Inspired Dual-Pane Split View (`F3`)**: Independent paths, selections, and back/forward stacks per pane, `Tab` focus switching, cross-pane drag-and-drop, and 1-key **Copy -> Split (`F5`)** / **Move -> Split (`F6`)**.
- **Multi-Tab Workspace**: Create (`Ctrl+T`), close (`Ctrl+W`), duplicate, reorder, cycle (`Ctrl+Tab`), reopen recently closed tabs (`Ctrl+Shift+T`), and restore sessions across restarts via WAL SQLite.
- **Hybrid Breadcrumb & Editable Location Capsule**: Interactive path breadcrumbs that toggle into a full path/URI field (`Ctrl+L`) supporting `/`, `~/...`, `file://`, `trash://`, and `recent://`.
- **Safe File Operations & Transfer Queue**: Background streaming 64 KiB chunked Copy/Move, Bulk Rename (`#` counter pattern & Find/Replace with live preview), Duplicate, Symlinks, interactive Unix `rwx` Permissions editor, Freedesktop Trash with 1-click restoration, and no-follow-symlink permanent delete.
- **Asynchronous Search (`Ctrl+F`)**: Cancellable search across Current Folder, Recursive Subfolders, Home, or Custom Path with filename, extension, category, byte-size, and modification-age filters plus **Reveal in Parent Folder**.
- **Information & Preview Panel (`F11`)**: Bounded previews for images (with lazy LRU-cached PNG thumbnails and dimensions), text/code, archive manifests, PDF headers, and media metadata, refusing special `/dev`/FIFO nodes before `open()`.
- **Hardened Archive Integration**: Create, preview, and extract `.zip`, `.tar`, `.tar.gz`, and `.tar.xz` (plus optional `.7z` extraction), protected against Zip-Slip and symlink directory traversal.
- **Places, Devices & Terminal**: XDG standard folders, drag-and-drop user Bookmarks, GIO/GVFS mounted and removable drives (Mount/Unmount/Eject), and shell-free **Open in Terminal (`F4`)**.

---

## Screenshots

| Main Dual-Pane Split Workspace | Icon Grid & Preview Panel |
| :---: | :---: |
| ![Split Workspace](docs/screenshots/banyux-files-split-details.png) | ![Icons & Preview](docs/screenshots/banyux-files-icons-preview.png) |

---

## Requirements

### Runtime Requirements
- Linux desktop session (Wayland or X11) running as a regular non-root user
- **GTK4** (`>= 4.12`), **GLib/GIO** (`>= 2.76`), **GDK-Pixbuf** (`>= 2.42`), **SQLite3** (`>= 3.40`)
- Optional backends: `bsdtar` (`libarchive` for `.tar.xz`), `7z` (`.7z` extraction), `xdg-open`

**Ubuntu 24.04+ / BANYUX OS:**
```bash
sudo apt install libgtk-4-1 libglib2.0-0t64 libgdk-pixbuf-2.0-0 libsqlite3-0 libarchive-tools xdg-utils
```

**Arch Linux:**
```bash
sudo pacman -S gtk4 glib2 gdk-pixbuf2 sqlite libarchive xdg-utils hicolor-icon-theme
```

---

## Build, Install & Uninstall

### 1. Build Release Binary
```bash
cargo build --release -p banyux-files
./target/release/banyux-files --doctor
```

### 2. Install for Current User (`~/.local`)
```bash
./scripts/install.sh
```
Launch from your desktop application launcher (**BANYUX File Manager**) or run:
```bash
~/.local/bin/banyux-files
```

### 3. Uninstall
```bash
./scripts/uninstall.sh
# Optional: also delete ~/.config/banyux-files, ~/.local/share/banyux-files, and ~/.cache/banyux-files
./scripts/uninstall.sh --purge-user-data
```

---

## Documentation Index

- [Project Audit & Milestone Plan](docs/PROJECT_AUDIT.md)
- [System Architecture](docs/ARCHITECTURE.md)
- [Feature Reference](docs/FEATURES.md)
- [Keyboard Shortcuts](docs/SHORTCUTS.md)
- [Security & Filesystem Hardening](docs/SECURITY.md)
- [Measured Performance Benchmarks](docs/PERFORMANCE.md)
- [Packaging Guide (`.deb`, `PKGBUILD`, XDG)](docs/PACKAGING.md)
- [Release Checklist](docs/RELEASE_CHECKLIST.md)

---

## License

Original source code is licensed under **GPL-3.0-or-later** (`LICENSE`).
