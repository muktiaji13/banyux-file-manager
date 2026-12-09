# BANYUX File Manager - Feature Reference

## 1. Browsing & Virtualized Views
- **Three Virtualized View Modes**:
  - **Details List (`Ctrl+3`)**: Resizable `gtk4::ColumnView` displaying Icon, Name (with symlink emblem and broken-link indicator), Size, Type, Modified timestamp, and Unix `rwx` Permissions.
  - **Icon Grid (`Ctrl+1`)**: Responsive `gtk4::GridView` with lazy background PNG thumbnails and adjustable icon zoom (`24 px` to `128 px`).
  - **Compact List (`Ctrl+2`)**: Multi-column horizontal `gtk4::GridView` optimized for dense directory scanning.
- **Sorting**: Sort by Name, Size, Type, or Modified Date in Ascending or Descending order, with optional Folders-First grouping.
- **Selection**: Single click or double click activation, multi-selection, Select All (`Ctrl+A`), and Invert Selection (`Ctrl+Shift+I`).

## 2. Navigation, Multi-Tab & Dolphin-Style Split View
- **Hybrid Location Capsule**: Clickable path breadcrumbs (`Home / Projects / ...`) that switch seamlessly to an editable path/URI entry via `Ctrl+L` or the edit button (`Escape` returns to breadcrumbs). Accepts absolute paths, `~/...`, relative paths, `file://`, `trash://`, and `recent://`.
- **Multi-Tab Workspace**: Open (`Ctrl+T`), close (`Ctrl+W`), duplicate, reorder, cycle (`Ctrl+Tab` / `Ctrl+Shift+Tab`), reopen recently closed tabs (`Ctrl+Shift+T`), and persist open tabs + split panes across restarts.
- **Dual-Pane Split View (`F3`)**: Two independent browsing panes within one window, each maintaining its own location, selection, and back/forward history. Switch pane focus with `Tab` or mouse click, drag-and-drop across panes, or transfer items directly with **Copy -> Split (`F5`)** and **Move -> Split (`F6`)**.

## 3. Safe File Operations & Transfer Queue
- **Complete File Operations**: Copy, Cut/Move, Paste, Rename (`F2`), Bulk Rename (`F2` with 2+ items: `#` counter pattern or Find & Replace with live preview), Duplicate, New Folder (`Ctrl+Shift+N`), New Empty File, Symbolic Link creation, Open With + default MIME association, Copy Path, Copy URI, and interactive Unix `rwx` Permissions editor (`Alt+Enter`).
- **Safe Deletion & Freedesktop Trash**: `Delete` moves items to XDG Trash with `.trashinfo` metadata so items can be restored to their original paths in one click. `Shift+Delete` requests explicit confirmation and performs recursive permanent deletion without following directory symlinks.
- **Background Transfer Queue**: Asynchronous streaming file copy/move/trash/delete jobs with live progress bars, item counters, honest throughput/ETA metrics, cancellation, retry for failed/cancelled jobs, and SQLite operation history.

## 4. Async Search, Preview, Archives & Desktop Integration
- **Asynchronous Search (`Ctrl+F`)**: Non-blocking search across Current Folder, Recursive Subfolders, Home, or a Custom Path, filterable by filename substring, file extension, item category, minimum size, modification age, and hidden-file visibility, with symlink-cycle protection and 1-click **Reveal in Parent Folder**.
- **Information & Preview Panel (`F11`)**: Displays metadata (MIME, exact byte size, timestamps, owner:group, octal + `rwx` permissions, symlink target, Trash origin) alongside bounded previews for images (with pixel dimensions), text/source code (up to configured KiB cap), archives (entry manifest), PDFs (header version + page estimate), and audio/video metadata.
- **Hardened Archive Support**: Create, inspect, and extract `.zip`, `.tar`, `.tar.gz`, and `.tar.xz` archives (plus `.7z` extraction/inspection when `7z` is installed), protected against Zip-Slip and symlink traversal attacks.
- **Places, Devices & Terminal**: XDG user folders, drag-and-drop user Bookmarks with rename/reorder, GIO removable/mounted drives with Mount/Unmount/Eject controls, and shell-free **Open in Terminal (`F4`)**.
