# BANYUX File Manager (`banyux-files`)

**BANYUX File Manager** (`org.banyux.FileManager`) is a native Linux desktop file manager written in **Rust** and **GTK4**, inspired by the workflow productivity of KDE Dolphin with an original **BANYUX Executive Cobalt & Graphite Slate** visual identity.

Designed for **BANYUX OS**, **Ubuntu 24.04+**, **Arch Linux**, and compatible Linux distributions, it delivers responsive dual-pane file management, virtualized directory views, safe background transfers, Freedesktop Trash integration, asynchronous search, and hardened archive operations while staying lightweight on low-end hardware (including Intel Celeron N4020 / 8 GB RAM laptops).

---

## Key Capabilities

- **Virtualized Views (`Icons`, `Compact`, `Details`)**: Defaults to a spacious full-color **Icon Grid** (`64 px` icons/thumbnails + file type + live folder item counts `3 items` / byte sizes) with a 1-click segmented `[Icons | Compact | Details]` switcher and center-docked tabs directly above the file canvas.
- **Dolphin-Inspired Dual-Pane Split View (`F3`)**: Independent paths, selections, and back/forward stacks per pane, `Tab` focus switching, cross-pane drag-and-drop, and 1-key **Copy -> Split (`F5`)** / **Move -> Split (`F6`)**.
- **Complete Media, Document & Metadata Backends**:
  - **PDF First-Page Visual Renderer (`pdftoppm`)** and **Video Frame Extractor (`ffmpeg`)** cached in the bounded SQLite LRU thumbnail store.
  - **Audio/Video Stream Probe (`ffprobe`)** reporting real codecs, pixel resolution, and duration.
  - **Linux Extended Attributes (`xattr`) + WAL SQLite Metadata**: Interactive **5-Star Rating** (`user.baloo.rating`), **Tags** (`user.xdg.tags`), and **Comment** (`user.xdg.comment`) compatible with KDE Dolphin and Freedesktop desktops.
- **Multi-Backend Asynchronous Search (`Ctrl+F`)**: Supports live filesystem walk, on-demand **SQLite Search Index cache** (zero background daemon), optional external **`plocate`/`locate`**, **File Content Grep (`Contains text...`)**, and **Tag / Star Rating** filters.
- **Hardened Multi-Format Archives**: Create, preview, and extract `.zip`, `.tar`, `.tar.gz`, `.tar.zst` (Zstandard), `.tar.xz`, and `.7z` asynchronously via the background Transfer Queue, protected against Zip-Slip and symlink traversal.
- **Storage Partitions, GVFS Remote Network & Freedesktop Recent Files**: Displays system/removable partitions (`root`, `boot`, `efi`, USB/NVMe) with live Cobalt disk capacity meters, mounts `sftp://` / `smb://` / `ftp://` / `davs://` shares via GVFS, parses `~/.local/share/recently-used.xbel`, and launches **Open in Terminal (`F4`)** directly via `execve`.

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
