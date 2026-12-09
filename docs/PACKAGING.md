# BANYUX File Manager - Packaging, Installation & Uninstallation Guide

## 1. Runtime & Build Dependencies

### Runtime Dependencies
- **Ubuntu 24.04+ / BANYUX OS (Debian-based)**:
  - `libgtk-4-1` (`>= 4.12`)
  - `libglib2.0-0t64` (or `libglib2.0-0 >= 2.76`)
  - `libgdk-pixbuf-2.0-0`
  - `libsqlite3-0`
  - Recommended: `libarchive-tools` (`bsdtar` for `.tar.xz`), `xdg-utils`, `7zip` / `p7zip-full` (optional `.7z`)
- **Arch Linux**:
  - `gtk4`, `glib2`, `gdk-pixbuf2`, `sqlite`, `hicolor-icon-theme`
  - Optional: `libarchive` (`bsdtar`), `7zip`, `xdg-utils`

### Build Dependencies
- Rust toolchain (`rustc >= 1.78`, `cargo`)
- `pkg-config`, GTK4 & SQLite development headers (`libgtk-4-dev`, `libsqlite3-dev` on Ubuntu/Debian; included in `gtk4` and `sqlite` on Arch Linux)
- `librsvg` (`rsvg-convert`, optional if regenerating PNG icon sizes from SVG)

---

## 2. Building from Source

```bash
cd banyux-file-manager
cargo build --release -p banyux-files
./target/release/banyux-files --doctor
```

---

## 3. Direct User Installation (`~/.local`, No Root Required)

```bash
./scripts/install.sh
```

This installs:
- Executable: `~/.local/bin/banyux-files`
- Desktop Launcher: `~/.local/share/applications/org.banyux.FileManager.desktop`
- Icons: `~/.local/share/icons/hicolor/{scalable,16x16..512x512}/apps/org.banyux.FileManager.{svg,png}`

For a system-wide prefix (e.g. `/usr` or `/usr/local` during distro packaging):

```bash
./scripts/install.sh --prefix /usr/local
```

---

## 4. Clean Uninstallation

Remove the binary, desktop entry, and icons from `~/.local`:

```bash
./scripts/uninstall.sh
```

To also remove user configuration (`~/.config/banyux-files`), SQLite session/bookmark database (`~/.local/share/banyux-files`), and cached thumbnails (`~/.cache/banyux-files`):

```bash
./scripts/uninstall.sh --purge-user-data
```

---

## 5. Distribution Packages

### Debian / Ubuntu 24.04+ / BANYUX OS (`.deb`)
Run:

```bash
./scripts/build-deb.sh
```

On hosts with `dpkg-deb` installed, this produces `target/banyux-files_0.1.0_amd64.deb`, installable via:

```bash
sudo apt install ./target/banyux-files_0.1.0_amd64.deb
```

### Arch Linux (`PKGBUILD`)
From `packaging/arch/`:

```bash
cd packaging/arch
makepkg -si
```

### Why AppImage Is Omitted by Default
Bundling GTK4, GLib/GIO, GDK-Pixbuf loaders, and Mesa/Wayland bridges inside a standalone AppImage inflates a ~3-4 MiB native Rust binary to 60+ MiB and frequently breaks GVFS volume monitoring and system icon/theme integration across glibc versions. Native `.deb`, `PKGBUILD`, and XDG `~/.local` prefix installation preserve full GIO/GVFS desktop integration with minimal disk and RAM overhead.
