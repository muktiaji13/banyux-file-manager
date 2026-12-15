// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Cross-application Drag-and-Drop and System Clipboard interoperability:
// - Exports genuine `GdkFileList` + `GFile` + RFC 2483 `text/uri-list` on drags
//   (no `text/plain` override, so browsers, chats, IDEs, and editors receive files)
// - Accepts `GdkFileList`, `GFile`, `text/uri-list`, `%`-decoded URIs, and paths
// - Publishes `GdkFileList` + `x-special/gnome-copied-files` + KDE cut flag + URIs
//   + plain paths on Ctrl+C / Ctrl+X and saves pasted screenshots as PNG files.

use files_core::ops::next_available_destination;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn build_uri_list(gio_files: &[gio::File]) -> String {
    let mut out = String::new();
    for f in gio_files {
        out.push_str(f.uri().as_str());
        out.push_str("\r\n");
    }
    out
}

const MAX_CLIPBOARD_IMAGE_BYTES: u64 = 24 * 1024 * 1024;

fn is_raster_image_extension(path: &std::path::Path) -> Option<String> {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "ico"))
}

fn encode_single_image_png_bytes(path: &std::path::Path) -> Option<glib::Bytes> {
    let ext = is_raster_image_extension(path)?;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return None;
    }
    if ext == "png" {
        if let Ok(raw) = std::fs::read(path) {
            if raw.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Some(glib::Bytes::from_owned(raw));
            }
        }
    }
    let texture = gdk::Texture::from_file(&gio::File::for_path(path)).ok()?;
    Some(texture.save_to_png_bytes())
}

/// Builds a drag `ContentProvider` advertising standard `text/uri-list` file
/// references without `GdkFileList`/`GFile` auto-serializers (`text/plain;charset=utf-8`
/// and portal filetransfer types), which cause Chromium/Electron targets to reject
/// drops or treat them as plain path text. GTK4 `DropTarget`s deserialize
/// `text/uri-list` into `GdkFileList` and `gio::File` natively.
pub fn build_drag_content_provider(paths: &[PathBuf]) -> Option<gdk::ContentProvider> {
    if paths.is_empty() {
        return None;
    }
    let gio_files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
    let uri_list = build_uri_list(&gio_files);
    Some(gdk::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from(uri_list.as_bytes()),
    ))
}

/// Builds a system clipboard `ContentProvider` compatible with GTK/Nautilus,
/// Dolphin/KDE, and `text/uri-list` receivers, plus native `image/png` payloads
/// when copying a single raster image so web browsers and Electron apps attach
/// the image instead of pasting file path strings.
pub fn build_clipboard_files_provider(
    paths: &[PathBuf],
    is_cut: bool,
) -> Option<gdk::ContentProvider> {
    if paths.is_empty() {
        return None;
    }
    let gio_files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
    let uri_list = build_uri_list(&gio_files);

    let mut gnome_payload = String::from(if is_cut { "cut" } else { "copy" });
    for f in &gio_files {
        gnome_payload.push('\n');
        gnome_payload.push_str(f.uri().as_str());
    }

    let kde_cut: &[u8] = if is_cut { b"1" } else { b"0" };

    let mut providers = Vec::with_capacity(4);
    if !is_cut && paths.len() == 1 {
        if let Some(png_bytes) = encode_single_image_png_bytes(&paths[0]) {
            providers.push(gdk::ContentProvider::for_bytes("image/png", &png_bytes));
        }
    }
    providers.push(gdk::ContentProvider::for_bytes(
        "x-special/gnome-copied-files",
        &glib::Bytes::from(gnome_payload.as_bytes()),
    ));
    providers.push(gdk::ContentProvider::for_bytes(
        "application/x-kde-cutselection",
        &glib::Bytes::from(kde_cut),
    ));
    providers.push(gdk::ContentProvider::for_bytes(
        "text/uri-list",
        &glib::Bytes::from(uri_list.as_bytes()),
    ));

    Some(gdk::ContentProvider::new_union(&providers))
}

pub fn supported_drop_types() -> [glib::Type; 3] {
    [
        gdk::FileList::static_type(),
        gio::File::static_type(),
        glib::Type::STRING,
    ]
}

pub fn parse_uri_or_path_lines(raw: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let body = raw.strip_prefix("banyux-paths:\n").unwrap_or(raw);
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let candidate = if trimmed.starts_with("file://") {
            gio::File::for_uri(trimmed).path()
        } else {
            let p = PathBuf::from(trimmed);
            p.is_absolute().then_some(p)
        };
        if let Some(p) = candidate {
            if seen.insert(p.clone()) {
                out.push(p);
            }
        }
    }
    out
}

pub fn extract_paths_from_drop_value(val: &glib::Value) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(file_list) = val.get::<gdk::FileList>() {
        for f in file_list.files() {
            if let Some(p) = f.path() {
                if seen.insert(p.clone()) {
                    out.push(p);
                }
            }
        }
        if !out.is_empty() {
            return out;
        }
    }

    if let Ok(gfile) = val.get::<gio::File>() {
        if let Some(p) = gfile.path() {
            out.push(p);
            return out;
        }
    }

    if let Ok(raw) = val.get::<String>() {
        return parse_uri_or_path_lines(&raw);
    }

    out
}

pub fn filter_valid_drop_sources(
    sources: Vec<PathBuf>,
    dest_dir: &Path,
    is_move: bool,
) -> Vec<PathBuf> {
    let canon_dest = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    sources
        .into_iter()
        .filter(|src| {
            let canon_src = fs::canonicalize(src).unwrap_or_else(|_| src.clone());
            if canon_src == canon_dest {
                return false;
            }
            if src.is_dir() && canon_dest.starts_with(&canon_src) {
                return false;
            }
            if is_move && src.parent().is_some_and(|p| p == dest_dir) {
                return false;
            }
            true
        })
        .collect()
}

pub fn parse_gnome_copied_files(bytes: &[u8]) -> Option<(bool, Vec<PathBuf>)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    let action = lines.next()?.trim();
    let is_cut = match action {
        "cut" => true,
        "copy" => false,
        _ => return None,
    };
    let rest = lines.collect::<Vec<_>>().join("\n");
    let paths = parse_uri_or_path_lines(&rest);
    (!paths.is_empty()).then_some((is_cut, paths))
}

pub fn clipboard_has_image() -> bool {
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let formats = display.clipboard().formats();
    formats.contains_type(gdk::Texture::static_type())
        || formats.contain_mime_type("image/png")
        || formats.contain_mime_type("image/jpeg")
}

pub fn clipboard_has_pasteable_content(has_internal: bool) -> bool {
    if has_internal {
        return true;
    }
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let formats = display.clipboard().formats();
    formats.contains_type(gdk::FileList::static_type())
        || formats.contain_mime_type("x-special/gnome-copied-files")
        || formats.contain_mime_type("text/uri-list")
        || formats.contains_type(gdk::Texture::static_type())
        || formats.contain_mime_type("image/png")
}

pub fn save_texture_to_png_file(texture: &gdk::Texture, dest_dir: &Path) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let candidate = dest_dir.join(format!("Clipboard_{ts}.png"));
    let target = next_available_destination(&candidate).map_err(|e| e.to_string())?;
    let bytes = texture.save_to_png_bytes();
    fs::write(&target, bytes.as_ref()).map_err(|e| e.to_string())?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gnome_copied_files_and_percent_encoded_uris() {
        let payload = b"cut\nfile:///tmp/My%20Doc%20%231.txt\nfile:///home/user/notes.md";
        let (is_cut, paths) = parse_gnome_copied_files(payload).expect("valid gnome payload");
        assert!(is_cut);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/tmp/My Doc #1.txt"),
                PathBuf::from("/home/user/notes.md"),
            ]
        );
    }

    #[test]
    fn filters_self_and_descendant_drops() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = tmp.path().join("folder");
        let child = parent.join("sub");
        let other = tmp.path().join("file.txt");
        fs::create_dir_all(&child).expect("mkdir");
        fs::write(&other, b"hi").expect("write");

        let filtered = filter_valid_drop_sources(
            vec![parent.clone(), other.clone()],
            &child,
            true,
        );
        assert_eq!(filtered, vec![other]);
    }
}
