# BANYUX File Manager - Feature Reference

## 1. Ergonomic Workspace & Full-Color Virtualized Views
- **Three Virtualized View Modes** (1-click segmented switcher `[Icons | Compact | Details]`):
  - **Icon Grid (`Ctrl+1`, Default)**: Spacious `126 px` cards with full-color Freedesktop themed icons (`64 px` default, adjustable `32 px..128 px`), lazy PNG thumbnails for **Images**, **PDF Page 1 (`pdftoppm`)**, and **Video Frames (`ffmpeg`)**, plus Dolphin-style type and live folder item-count subtitles (`3 items` / `8.0 KiB`).
  - **Compact List (`Ctrl+2`)**: Multi-column horizontal `gtk4::GridView` optimized for dense directory scanning.
  - **Details List (`Ctrl+3`)**: Resizable `gtk4::ColumnView` displaying full-color Icon, Name (with symlink emblem and broken-link indicator), Size / Folder Item Count, Type, Modified timestamp, and Unix `rwx` Permissions.
- **Center-Docked Multi-Tab Workspace**: Tabs sit directly above the center file canvas so the Left Places Sidebar and Right Information Panel extend cleanly from top to bottom. Supports Open (`Ctrl+T`), Close (`Ctrl+W`), Duplicate, Cycle (`Ctrl+Tab`), Reopen Closed Tab (`Ctrl+Shift+T`), and WAL SQLite session restoration.
- **Dolphin-Inspired Dual-Pane Split View (`F3`)**: Independent paths, selections, and back/forward stacks per pane, `Tab` focus switching, cross-pane drag-and-drop, and 1-click **Copy -> Split (`F5`)** / **Move -> Split (`F6`)**.

## 2. Media, Document & `xattr` Metadata Backends
- **Information & Preview Panel (`F11`)**:
  - **Images**: Pixel dimensions (`width x height`) + cached PNG preview.
  - **PDF Documents**: PDF header version + page estimate + **rendered Page 1 visual preview** via `pdftoppm` (`poppler`).
  - **Video & Audio**: Stream codec, pixel resolution, and exact duration via `ffprobe` (with WAV PCM header fallback) + **extracted video frame preview** via `ffmpeg`.
  - **Text & Source Code**: Bounded UTF-8 monospace preview (`max_preview_text_kib`).
  - **Archives**: Member manifest preview without extracting to disk.
- **Freedesktop & Dolphin-Compatible `xattr` + SQLite Metadata**:
  - Interactive **5-Star Rating** (`user.baloo.rating`), **Tags** (`user.xdg.tags`), and **Comment** (`user.xdg.comment`) written to Linux extended attributes and mirrored to WAL SQLite so annotations also work on FAT32/tmpfs/GVFS mounts.

## 3. Multi-Backend Asynchronous Search (`Ctrl+F`)
- **Three Search Backends**:
  1. Symlink-loop-immune native **Filesystem Walk** (`(st_dev, st_ino)` tracking).
  2. On-demand **SQLite Search Index Cache** (`search_index` table, zero permanent background daemon).
  3. Optional external **`plocate` / `locate`** CLI index backend when installed.
- **Rich Filters**: Filename substring, **File Content Grep (`Contains text...`)**, **Tag filter**, file extension, category, byte size, modification age, and hidden-file visibility, plus 1-click **Reveal in Folder**.

## 4. Storage Partitions, GVFS Remote Network & Hardened Archives
- **Places, Remote, Recent & Devices Sidebar (`F9`)**:
  - Full-color XDG Places (`Home`, `Desktop`, `Documents`, `Downloads`, `Music`, `Pictures`, `Videos`, `Projects`, `Trash`).
  - **Remote Network (`network://`)**: Mounts and browses `sftp://`, `smb://`, `ftp://`, `ftps://`, `dav://`, and `davs://` shares via `gio mount` / GVFS.
  - **Recent Files (`recent-files://`) & Recent Locations (`recent://`)**: Parses system-wide Freedesktop `~/.local/share/recently-used.xbel` merged with app SQLite history.
  - **Devices with Disk Capacity Bars**: Enumerates `/proc/mounts` block partitions (`root`, `boot`, `efi`, external USB/NVMe) + GIO/UDisks2 removable drives (`udisksctl` + `gio mount`) with live Cobalt usage progress bars.
- **Hardened Multi-Format Archives**: Create, inspect, and extract `.zip`, `.tar`, `.tar.gz`, `.tar.zst` (Zstandard), `.tar.xz`, and `.7z` asynchronously via the background Transfer Queue with strict Zip-Slip/Tar-Slip traversal protection.
