// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use files_core::archive::{
    create_archive, extract_archive, preview_archive, validate_safe_archive_link_target,
    validate_safe_archive_relpath, ArchiveFormat,
};
use files_core::config::{AppConfig, AppPaths, ConfigStore, CustomActionSpec, SortKey, SortOrder};
use files_core::desktop::build_custom_action_argv;
use files_core::error::FilesError;
use files_core::fs_listing::{inspect_path, read_directory, EntryCategory};
use files_core::navigation::{
    build_breadcrumbs, parse_location_input, ActivePane, VirtualLocation, WorkspaceTabs,
};
use files_core::ops::{
    bulk_rename_items, copy_path_streaming, create_empty_file, create_folder, create_symbolic_link,
    delete_permanent_no_follow_symlinks, duplicate_item, move_path_safe, rename_item,
    BulkRenameMode, CollisionPolicy,
};
use files_core::preview::{generate_safe_preview, PreviewPayload};
use files_core::search::{
    run_search_blocking, spawn_search, SearchQuery, SearchScope, SearchTypeFilter,
};
use files_core::transfer::{TransferOpKind, TransferRequest, TransferStatus};
use files_core::trash::{empty_trash, list_trash_entries, move_to_trash, restore_from_trash};
use files_core::FileManagerCore;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

fn make_test_core() -> (tempfile::TempDir, FileManagerCore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).expect("mkdir home");
    let paths = AppPaths::from_roots(
        &home,
        &dir.path().join("cfg"),
        &dir.path().join("data"),
        &dir.path().join("cache"),
    );
    let core = FileManagerCore::initialize(paths).expect("init core");
    (dir, core)
}

#[test]
fn filesystem_listing_hidden_sorting_symlinks_and_permissions() {
    let (_tmp, core) = make_test_core();
    let work = core.paths.home_dir.join("work");
    fs::create_dir_all(&work).expect("mkdir work");

    fs::write(work.join("beta.txt"), b"12345").expect("write beta");
    fs::write(work.join("Alpha.rs"), b"fn main() {}\n").expect("write alpha");
    fs::write(work.join(".secret"), b"hidden").expect("write hidden");
    create_folder(&work, "ZetaFolder").expect("mkdir ZetaFolder");

    create_symbolic_link(&work.join("beta.txt"), &work.join("valid_link.txt")).expect("valid link");
    create_symbolic_link(&work.join("does_not_exist.txt"), &work.join("broken_link"))
        .expect("broken link");

    // Hidden omitted by default, folders first, case-insensitive ascending sort
    let snap = read_directory(&work, false, SortKey::Name, SortOrder::Ascending, true)
        .expect("read_directory");
    assert_eq!(snap.hidden_omitted, 1);
    assert_eq!(snap.entries[0].name, "ZetaFolder");
    assert!(snap.entries[0].is_dir);
    assert_eq!(snap.entries[1].name, "Alpha.rs");

    // Broken symlink detected accurately without failing directory scan
    let broken = snap
        .entries
        .iter()
        .find(|e| e.name == "broken_link")
        .expect("broken_link listed");
    assert!(broken.is_symlink);
    assert!(broken.is_broken_symlink);
    assert_eq!(broken.category, EntryCategory::BrokenSymlink);

    // Hidden visible when toggled + descending size sort
    let snap_hidden = read_directory(&work, true, SortKey::Size, SortOrder::Descending, false)
        .expect("read with hidden");
    assert_eq!(snap_hidden.hidden_omitted, 0);
    assert!(snap_hidden.entries.iter().any(|e| e.name == ".secret"));

    // Invalid / missing path returns NotFound
    let missing_err = read_directory(
        &work.join("missing_dir"),
        false,
        SortKey::Name,
        SortOrder::Ascending,
        true,
    )
    .expect_err("missing dir must error");
    assert!(matches!(missing_err, FilesError::NotFound(_)));

    // Unreadable directory returns PermissionDenied cleanly (when non-root)
    if unsafe { libc::geteuid() } != 0 {
        let locked = work.join("locked_dir");
        fs::create_dir(&locked).expect("mkdir locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod 000");
        let perm_err = read_directory(&locked, false, SortKey::Name, SortOrder::Ascending, true)
            .expect_err("chmod 000 dir must fail");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("restore chmod");
        assert!(matches!(perm_err, FilesError::PermissionDenied(_)));
    }
}

#[test]
fn file_operations_copy_move_rename_bulk_duplicate_trash_restore_and_safe_delete() {
    let (_tmp, core) = make_test_core();
    let src_dir = core.paths.home_dir.join("src");
    let dst_dir = core.paths.home_dir.join("dst");
    fs::create_dir_all(&src_dir).expect("mkdir src");
    fs::create_dir_all(&dst_dir).expect("mkdir dst");

    let empty = create_empty_file(&src_dir, "notes.txt").expect("touch notes.txt");
    fs::write(&empty, b"BANYUX File Manager Content").expect("write notes");
    let renamed = rename_item(&empty, "guide.txt").expect("rename");
    assert_eq!(renamed.file_name().unwrap(), "guide.txt");

    let dup = duplicate_item(&renamed).expect("duplicate");
    assert_eq!(dup.file_name().unwrap(), "guide (1).txt");

    // Collision handling: Fail, Skip, AutoRename, Replace
    let cancel = AtomicBool::new(false);
    let copied1 = copy_path_streaming(
        &renamed,
        &dst_dir.join("guide.txt"),
        CollisionPolicy::Fail,
        &cancel,
        &mut |_, _| {},
    )
    .expect("first copy")
    .expect("dest path");
    assert!(copied1.is_file());

    assert!(matches!(
        copy_path_streaming(
            &renamed,
            &dst_dir.join("guide.txt"),
            CollisionPolicy::Fail,
            &cancel,
            &mut |_, _| {},
        ),
        Err(FilesError::AlreadyExists(_))
    ));

    let skipped = copy_path_streaming(
        &renamed,
        &dst_dir.join("guide.txt"),
        CollisionPolicy::Skip,
        &cancel,
        &mut |_, _| {},
    )
    .expect("skip collision");
    assert!(skipped.is_none());

    let auto_renamed = copy_path_streaming(
        &renamed,
        &dst_dir.join("guide.txt"),
        CollisionPolicy::AutoRename,
        &cancel,
        &mut |_, _| {},
    )
    .expect("autorename collision")
    .expect("new path");
    assert_eq!(auto_renamed.file_name().unwrap(), "guide (1).txt");

    // Cancellation stops copy immediately and cleans up partial file
    let cancelled = AtomicBool::new(true);
    let cancel_res = copy_path_streaming(
        &renamed,
        &dst_dir.join("should_not_exist.txt"),
        CollisionPolicy::Fail,
        &cancelled,
        &mut |_, _| {},
    );
    assert_eq!(cancel_res, Err(FilesError::Cancelled));
    assert!(!dst_dir.join("should_not_exist.txt").exists());

    // Bulk rename with padded pattern counter
    let b1 = create_empty_file(&src_dir, "imgA.png").expect("b1");
    let b2 = create_empty_file(&src_dir, "imgB.png").expect("b2");
    let renamed_pairs = bulk_rename_items(
        &[b1, b2],
        &BulkRenameMode::PatternWithCounter {
            template: "shot_#".into(),
            start_index: 1,
            preserve_extension: true,
        },
    )
    .expect("bulk rename");
    assert_eq!(renamed_pairs[0].1.file_name().unwrap(), "shot_01.png");
    assert_eq!(renamed_pairs[1].1.file_name().unwrap(), "shot_02.png");

    // Move + Freedesktop Trash + 1-click Restore
    let moved = move_path_safe(
        &renamed_pairs[0].1,
        &dst_dir.join("shot_01.png"),
        CollisionPolicy::Replace,
        &cancel,
        &mut |_| {},
    )
    .expect("move");
    assert!(moved.is_file());

    let trash_id = move_to_trash(&core.paths.trash_dir, &moved).expect("move to trash");
    assert!(!moved.exists());
    let trashed_list = list_trash_entries(&core.paths.trash_dir).expect("list trash");
    assert_eq!(trashed_list.len(), 1);
    assert_eq!(trashed_list[0].trash_id.as_deref(), Some(trash_id.as_str()));

    let restored = restore_from_trash(
        &core.paths.trash_dir,
        &trash_id,
        CollisionPolicy::AutoRename,
    )
    .expect("restore from trash");
    assert_eq!(restored, moved);
    assert!(moved.is_file());

    let _ = move_to_trash(&core.paths.trash_dir, &dup).expect("trash dup");
    assert_eq!(empty_trash(&core.paths.trash_dir, true).expect("empty"), 1);

    // CRITICAL SECURITY CHECK: Recursive permanent delete MUST NEVER follow symlinked directories!
    let protected_outside = core.paths.home_dir.join("protected_outside");
    fs::create_dir_all(&protected_outside).expect("mkdir protected");
    let precious_file = protected_outside.join("keep_me_safe.txt");
    fs::write(&precious_file, b"DO NOT DELETE").expect("write precious");

    let doomed_dir = core.paths.home_dir.join("doomed");
    fs::create_dir_all(&doomed_dir).expect("mkdir doomed");
    symlink(&protected_outside, doomed_dir.join("link_to_protected")).expect("symlink dir");

    assert!(
        delete_permanent_no_follow_symlinks(&doomed_dir, false, &cancel).is_err(),
        "Permanent delete without confirmation must be rejected"
    );
    delete_permanent_no_follow_symlinks(&doomed_dir, true, &cancel)
        .expect("confirmed delete without following symlinks");
    assert!(!doomed_dir.exists());
    assert!(
        precious_file.is_file(),
        "Recursive delete followed a symlinked directory and destroyed external data!"
    );

    // Async TransferQueue integration
    let q_job = core.transfers.enqueue(TransferRequest {
        kind: TransferOpKind::Copy,
        sources: vec![renamed],
        destination_dir: Some(core.paths.home_dir.clone()),
        collision: CollisionPolicy::Replace,
        confirmed_permanent: false,
    });
    for _ in 0..80 {
        if let Some(s) = core.transfers.snapshot_of(q_job) {
            if s.status == TransferStatus::Completed {
                break;
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    let done_snap = core.transfers.snapshot_of(q_job).expect("job snap");
    assert_eq!(done_snap.status, TransferStatus::Completed);
    assert!(core.paths.home_dir.join("guide.txt").is_file());
}

#[test]
fn navigation_breadcrumbs_tabs_split_view_and_session_restore() {
    let (_tmp, core) = make_test_core();
    let home = &core.paths.home_dir;
    let docs = home.join("Documents/Projects");
    let pics = home.join("Pictures");
    fs::create_dir_all(&docs).expect("mkdir docs");
    fs::create_dir_all(&pics).expect("mkdir pics");

    assert_eq!(
        parse_location_input("~/Documents/Projects", home, None).expect("tilde"),
        VirtualLocation::Filesystem(docs.clone())
    );
    assert_eq!(
        parse_location_input("file:///tmp/my%20folder", home, None).expect("file uri"),
        VirtualLocation::Filesystem(PathBuf::from("/tmp/my folder"))
    );
    assert_eq!(
        parse_location_input("trash://", home, None).expect("trash uri"),
        VirtualLocation::Trash
    );

    let crumbs = build_breadcrumbs(&VirtualLocation::Filesystem(docs.clone()), home);
    assert_eq!(crumbs.len(), 3);
    assert_eq!(crumbs[0].label, "Home");
    assert_eq!(crumbs[1].label, "Documents");
    assert_eq!(crumbs[2].label, "Projects");

    let mut ws = WorkspaceTabs::new(VirtualLocation::Filesystem(home.clone()));
    ws.current_tab_mut()
        .active_pane_state_mut()
        .navigate_to(VirtualLocation::Filesystem(docs.clone()));
    ws.current_tab_mut().active_pane_state_mut().go_up();
    assert_eq!(
        ws.current_tab().active_pane_state().current(),
        &VirtualLocation::Filesystem(home.join("Documents"))
    );
    ws.current_tab_mut().active_pane_state_mut().go_back();
    assert_eq!(
        ws.current_tab().active_pane_state().current(),
        &VirtualLocation::Filesystem(docs.clone())
    );
    ws.current_tab_mut().active_pane_state_mut().go_forward();
    assert_eq!(
        ws.current_tab().active_pane_state().current(),
        &VirtualLocation::Filesystem(home.join("Documents"))
    );

    // F3 Split View + Tab pane focus switch
    assert!(ws.current_tab_mut().toggle_split());
    assert_eq!(ws.current_tab().active_pane, ActivePane::Secondary);
    ws.current_tab_mut()
        .active_pane_state_mut()
        .navigate_to(VirtualLocation::Filesystem(pics.clone()));
    assert_eq!(
        ws.current_tab_mut().switch_active_pane(),
        ActivePane::Primary
    );
    assert_eq!(
        ws.current_tab().inactive_pane_location(),
        Some(&VirtualLocation::Filesystem(pics.clone()))
    );

    // Multi-tab create, duplicate, reorder, close & reopen, SQLite session persistence
    ws.open_tab(VirtualLocation::Trash);
    ws.duplicate_current_tab();
    assert_eq!(ws.len(), 3);
    assert!(ws.reorder_tab(2, 0));

    let closed = ws.close_tab_at(0).expect("close tab 0");
    core.db
        .push_closed_tab(&closed.0, closed.1.as_deref(), closed.2)
        .expect("push closed");
    let popped = core.db.pop_closed_tab().expect("pop").expect("record");
    assert!(ws.restore_closed_record(&popped, home).is_some());

    let exported = ws.export_session();
    core.db.save_tab_session(&exported).expect("save session");
    let loaded = core.db.load_tab_session().expect("load session");
    let restored_ws = WorkspaceTabs::from_persisted_session(&loaded, home).expect("restore ws");
    assert!(restored_ws.tabs().iter().any(|t| t.split_enabled));
}

#[test]
fn search_filters_symlink_loop_immunity_and_cancellation() {
    let (_tmp, core) = make_test_core();
    let root = core.paths.home_dir.join("search_tree");
    let sub = root.join("nested");
    fs::create_dir_all(&sub).expect("mkdir sub");

    fs::write(root.join("report_2026.md"), vec![b'a'; 2048]).expect("write md");
    fs::write(sub.join("small.md"), b"tiny").expect("write small");
    fs::write(sub.join(".hidden_report.md"), vec![b'b'; 2048]).expect("write hidden");
    // Create symlink cycle pointing back to root!
    symlink(&root, sub.join("cycle_back")).expect("symlink cycle");

    let mut q = SearchQuery::simple_recursive(root.clone(), "report", false);
    q.extension = Some("md".into());
    q.type_filter = SearchTypeFilter::Code;
    q.min_size_bytes = Some(1024);

    let cancel = AtomicBool::new(false);
    let snap = run_search_blocking(&q, &cancel);
    assert!(snap.finished && !snap.cancelled);
    assert_eq!(snap.results.len(), 1);
    assert_eq!(snap.results[0].name, "report_2026.md");

    // Immediate cancellation
    let h = spawn_search(SearchQuery {
        scope: SearchScope::Recursive(root),
        ..q
    });
    h.cancel();
    for _ in 0..50 {
        if h.snapshot().finished {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(h.snapshot().finished);
}

#[test]
fn archive_roundtrip_zip_tar_gz_xz_and_path_traversal_defense() {
    assert!(validate_safe_archive_relpath("../etc/passwd").is_err());
    assert!(validate_safe_archive_relpath("a/../../escape").is_err());
    assert!(validate_safe_archive_relpath("/absolute/path").is_err());
    assert!(validate_safe_archive_relpath("safe/sub/file.txt").is_ok());

    assert!(
        validate_safe_archive_link_target(Path::new("sub/link"), Path::new("../../outside"))
            .is_err()
    );
    assert!(
        validate_safe_archive_link_target(Path::new("sub/link"), Path::new("../sibling.txt"))
            .is_ok()
    );

    let (_tmp, core) = make_test_core();
    let src_folder = core.paths.home_dir.join("bundle");
    fs::create_dir_all(&src_folder).expect("mkdir bundle");
    fs::write(src_folder.join("hello.txt"), b"Hello BANYUX Archive!").expect("write hello");

    for fmt in [
        ArchiveFormat::Zip,
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarXz,
    ] {
        let ar_path = core.paths.home_dir.join(format!("out.{}", fmt.extension()));
        create_archive(std::slice::from_ref(&src_folder), &ar_path, fmt).expect("create archive");
        let manifest = preview_archive(&ar_path).expect("preview archive");
        assert!(manifest.total_entries >= 1);

        let ext_dir = core
            .paths
            .home_dir
            .join(format!("ext_{}", fmt.extension().replace('.', "_")));
        extract_archive(&ar_path, &ext_dir).expect("extract archive");
        let extracted_txt = fs::read_to_string(ext_dir.join("bundle/hello.txt")).expect("read");
        assert_eq!(extracted_txt, "Hello BANYUX Archive!");
    }

    // Craft a malicious Zip-Slip archive containing `../../evil.txt` and ensure zero bytes escape!
    let evil_zip_path = core.paths.home_dir.join("evil.zip");
    {
        let f = File::create(&evil_zip_path).expect("create evil.zip");
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file(
            "../../evil_escape.txt",
            zip::write::SimpleFileOptions::default(),
        )
        .expect("start evil entry");
        zw.write_all(b"pwned").expect("write evil");
        zw.finish().expect("finish evil.zip");
    }
    let safe_out = core.paths.home_dir.join("sub/extract_here");
    fs::create_dir_all(&safe_out).expect("mkdir safe_out");
    let slip_res = extract_archive(&evil_zip_path, &safe_out);
    assert!(matches!(slip_res, Err(FilesError::UnsafePath(_))));
    assert!(!core.paths.home_dir.join("evil_escape.txt").exists());

    // Corrupt archive handled gracefully
    let corrupt_zip = core.paths.home_dir.join("corrupt.zip");
    fs::write(&corrupt_zip, b"NOT_A_VALID_ZIP_HEADER").expect("write corrupt");
    assert!(extract_archive(&corrupt_zip, &safe_out).is_err());
}

#[test]
fn thumbnails_fifo_preview_safety_config_recovery_and_custom_action_argv() {
    let (_tmp, core) = make_test_core();

    // Corrupt config.toml self-heals without crashing
    fs::write(&core.paths.config_file, b"{{{invalid_toml_syntax").expect("corrupt config");
    let store = ConfigStore::new(core.paths.config_file.clone());
    let healed = store.load_or_init().expect("self-heal config");
    assert_eq!(healed, AppConfig::default());
    assert!(core
        .paths
        .config_file
        .with_extension("toml.corrupt")
        .is_file());

    // FIFO special file MUST be blocked before open() so preview never hangs!
    let fifo_path = core.paths.home_dir.join("test_pipe.fifo");
    let c_fifo = CString::new(fifo_path.to_string_lossy().as_bytes()).expect("cstr");
    let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
    assert_eq!(rc, 0);
    let fifo_entry = inspect_path(&fifo_path, false).expect("inspect fifo");
    assert!(fifo_entry.is_special_file);
    let fifo_preview =
        generate_safe_preview(&fifo_entry, true, 64, 24, 128, Some(&core.thumbnails));
    assert!(matches!(
        fifo_preview,
        PreviewPayload::SpecialFileBlocked { .. }
    ));

    // Real PNG image thumbnail generation + bounded cache cleanup
    let pix = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 240, 180)
        .expect("new pixbuf");
    pix.fill(0x2563_EBFF);
    let img_path = core.paths.home_dir.join("sample.png");
    pix.savev(&img_path, "png", &[]).expect("save png");

    let thumb = core
        .thumbnails
        .get_or_generate(&img_path, 128, 24, 128)
        .expect("generate thumb");
    assert!(thumb.is_file());
    assert!(core.thumbnails.total_cached_bytes().expect("bytes") > 0);
    assert_eq!(core.thumbnails.clear_all().expect("clear"), 1);
    assert_eq!(core.thumbnails.total_cached_bytes().expect("bytes 0"), 0);

    // Custom action argv substitution never invokes a shell even with `; rm -rf /` in filename!
    let dangerous_file = core.paths.home_dir.join("semi; echo INJECTED.txt");
    let spec = CustomActionSpec {
        id: "echo-test".into(),
        label: "Echo Test".into(),
        program: "true".into(),
        args: vec!["--file".into(), "%f".into(), "--dir".into(), "%d".into()],
        for_directories: false,
        for_files: true,
    };
    let (_bin, argv) = build_custom_action_argv(
        &spec,
        std::slice::from_ref(&dangerous_file),
        &core.paths.home_dir,
    )
    .expect("build argv");
    assert_eq!(argv.len(), 4);
    assert_eq!(argv[1], dangerous_file.as_os_str());
}

#[test]
fn extended_backends_pdf_video_xattr_index_7z_zstd_and_xbel() {
    let (_tmp, core) = make_test_core();
    let ws = core.paths.home_dir.join("BackendLab");
    fs::create_dir_all(&ws).expect("create BackendLab");

    // 1. xattr + SQLite Metadata Backend (Tags, Star Rating, Comment)
    let annotated_doc = ws.join("design_spec.md");
    fs::write(&annotated_doc, "# Spec\nUniqueTokenAlpha99 inside body\n").expect("write spec");
    let ann = files_core::metadata::ItemAnnotation {
        tags: vec!["banyux".into(), "urgent".into()],
        rating: 5,
        comment: "Approved executive design".into(),
    };
    files_core::metadata::write_item_annotation(&core.db, &annotated_doc, &ann)
        .expect("write annotation");
    let loaded_ann = files_core::metadata::read_item_annotation(Some(&core.db), &annotated_doc);
    assert_eq!(loaded_ann.rating, 5);
    assert_eq!(loaded_ann.tags, vec!["banyux", "urgent"]);
    assert_eq!(loaded_ann.comment, "Approved executive design");

    // 2. SQLite Search Index Backend + Content Grep + Tag/Rating Search
    let cancel = AtomicBool::new(false);
    let indexed_cnt =
        files_core::search::rebuild_search_index_for_directory(&core.db, &ws, &cancel)
            .expect("build index");
    assert!(indexed_cnt >= 1);

    let mut q_idx = SearchQuery::simple_recursive(ws.clone(), "design_spec", false);
    q_idx.use_index_backend = true;
    q_idx.db = Some(core.db.clone());
    q_idx.content_contains = Some("UniqueTokenAlpha99".into());
    q_idx.tag_filter = Some("urgent".into());
    q_idx.min_rating = Some(4);
    let snap_idx = run_search_blocking(&q_idx, &cancel);
    assert_eq!(snap_idx.backend_used, "SQLite Search Index");
    assert_eq!(snap_idx.results.len(), 1);
    assert_eq!(snap_idx.results[0].name, "design_spec.md");

    // 3. .tar.zst (Zstandard) and .7z (7-Zip) full creation + preview + extraction roundtrip
    for fmt in [ArchiveFormat::TarZst, ArchiveFormat::SevenZip] {
        let ar_file = ws.join(format!("bundle.{}", fmt.extension()));
        let out_dir = ws.join(format!("ext_{}", fmt.extension().replace('.', "_")));
        create_archive(std::slice::from_ref(&annotated_doc), &ar_file, fmt)
            .expect("create zst/7z archive");
        let manifest = preview_archive(&ar_file).expect("preview zst/7z");
        assert!(manifest.total_entries >= 1);
        let extracted = extract_archive(&ar_file, &out_dir).expect("extract zst/7z");
        assert!(extracted >= 1);
        assert!(out_dir.join("design_spec.md").is_file());
    }

    // 4. PDF First-Page Visual Renderer Backend (`pdftoppm`)
    let pdf_path = ws.join("sample_one_page.pdf");
    let minimal_pdf = b"%PDF-1.4\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >> endobj\n\
4 0 obj << /Length 44 >> stream\n\
0.15 0.39 0.92 rg 20 20 160 160 re f\n\
endstream endobj\n\
xref\n\
0 5\n\
0000000000 65535 f \n\
0000000009 00000 n \n\
0000000058 00000 n \n\
0000000115 00000 n \n\
0000000202 00000 n \n\
trailer << /Size 5 /Root 1 0 R >>\n\
startxref\n\
296\n\
%%EOF\n";
    fs::write(&pdf_path, minimal_pdf).expect("write pdf");
    let pdf_thumb = core
        .thumbnails
        .get_or_generate_for_category(&pdf_path, EntryCategory::Pdf, 128, 32, 128)
        .expect("render PDF page 1 via pdftoppm");
    assert!(pdf_thumb.is_file());

    // 5. Video Frame Thumbnail (`ffmpeg`) + `ffprobe` Media Metadata Backend
    let vid_path = ws.join("clip_test.mp4");
    let ff_status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=160x120:d=1",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&vid_path)
        .status()
        .expect("spawn ffmpeg synthetic clip");
    assert!(ff_status.success());

    let vid_info = files_core::preview::build_selection_information(
        &vid_path,
        true,
        true,
        64,
        32,
        128,
        Some(&core.thumbnails),
    )
    .expect("build video preview");
    match vid_info.preview {
        Some(PreviewPayload::Media {
            resolution,
            thumbnail_path,
            ..
        }) => {
            assert_eq!(resolution, Some((160, 120)));
            assert!(thumbnail_path.is_some_and(|p| p.is_file()));
        }
        other => panic!("expected Media preview with ffprobe resolution & frame, got {other:?}"),
    }

    // 6. Freedesktop `recently-used.xbel` & `/proc/mounts` Partitions Backend
    let data_root = core.paths.data_dir.parent().expect("data_root");
    let xbel_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <xbel version=\"1.0\">\n\
           <bookmark href=\"file://{}\" added=\"2026-12-09T15:00:00Z\"/>\n\
         </xbel>\n",
        annotated_doc.display()
    );
    fs::write(data_root.join("recently-used.xbel"), xbel_xml).expect("write xbel");
    let recent_xbel = files_core::desktop::parse_freedesktop_recently_used_xbel(data_root, 10);
    assert_eq!(recent_xbel, vec![annotated_doc]);

    let devs = files_core::desktop::list_mounted_and_removable_devices();
    assert!(
        devs.iter().any(|d| d.total_bytes > 0 && d.is_mounted),
        "expected real mounted block partition with statvfs capacity"
    );
}

#[test]
fn security_and_regression_checks() {
    let (_tmp, core) = make_test_core();
    let work = core.paths.home_dir.join("security_work");
    fs::create_dir_all(&work).expect("mkdir security_work");

    // 1. Bulk rename rejects colliding destination names before touching disk
    let f1 = work.join("alpha_1.txt");
    let f2 = work.join("alpha_2.txt");
    fs::write(&f1, b"a").expect("write f1");
    fs::write(&f2, b"b").expect("write f2");
    let dup_res = files_core::ops::bulk_rename_items(
        &[f1.clone(), f2.clone()],
        &files_core::ops::BulkRenameMode::FindReplace {
            find: "alpha_1".into(),
            replace_with: "alpha_2".into(),
        },
    );
    assert!(
        dup_res.is_err(),
        "bulk_rename_items must reject colliding destination names"
    );
    assert!(f1.exists() && f2.exists());

    // 2. Trash rejects traversal/dot IDs and preserves .trashinfo on Skip collision
    assert!(files_core::trash::restore_from_trash(
        &core.paths.trash_dir,
        ".",
        files_core::ops::CollisionPolicy::Fail,
    )
    .is_err());
    assert!(files_core::trash::restore_from_trash(
        &core.paths.trash_dir,
        "../escape",
        files_core::ops::CollisionPolicy::Fail,
    )
    .is_err());

    let orig = work.join("note.txt");
    fs::write(&orig, b"trashed").expect("write orig");
    let trash_id = files_core::trash::move_to_trash(&core.paths.trash_dir, &orig).expect("trash");
    fs::write(&orig, b"blocker").expect("write blocker");

    let skipped_path = files_core::trash::restore_from_trash(
        &core.paths.trash_dir,
        &trash_id,
        files_core::ops::CollisionPolicy::Skip,
    )
    .expect("skip collision should not error");
    assert_eq!(
        skipped_path,
        core.paths.trash_dir.join("files").join(&trash_id)
    );
    assert!(
        core.paths
            .trash_dir
            .join("info")
            .join(format!("{trash_id}.trashinfo"))
            .exists(),
        ".trashinfo must be preserved when restore is skipped"
    );
    assert!(core.paths.trash_dir.join("files").join(&trash_id).exists());

    // 3. Archive traversal paths are rejected
    assert!(files_core::archive::validate_safe_archive_relpath("../evil").is_err());
    assert!(files_core::archive::validate_safe_archive_relpath("/etc/passwd").is_err());
    assert!(files_core::archive::validate_safe_archive_relpath("ok/../../bad").is_err());
}

#[test]
fn test_checksum_digests_sidecar_templates_and_executable_toggle() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicBool;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();

    // RFC 1321 MD5 + SHA-256 test vectors
    let mut empty_md5 = files_core::checksum::Md5Hasher::new();
    empty_md5.update(b"");
    assert_eq!(
        empty_md5.finalize_hex(),
        "d41d8cd98f00b204e9800998ecf8427e"
    );

    let fox_path = root.join("fox.txt");
    fs::write(&fox_path, b"The quick brown fox jumps over the lazy dog").expect("write fox");
    let cancel = AtomicBool::new(false);
    let digests = files_core::checksum::compute_file_digests(&fox_path, &cancel, |_, _| {})
        .expect("compute digests");
    assert_eq!(digests.md5, "9e107d9d372bb6826bd81d3542a419d6");
    assert_eq!(
        digests.sha256,
        "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
    );

    // Sidecar .sha256 detection
    fs::write(
        root.join("SHA256SUMS"),
        format!("{}  fox.txt\n", digests.sha256),
    )
    .expect("write SHA256SUMS");
    let detected =
        files_core::checksum::detect_expected_checksum_from_sidecar(&fox_path).expect("sidecar");
    assert_eq!(detected.0, "SHA-256");
    assert_eq!(detected.1, digests.sha256);

    // File template creation + executable toggle
    let sh_path = files_core::ops::create_file_from_template(
        root,
        "build_check",
        files_core::ops::FileTemplateKind::ShellScript,
    )
    .expect("create shell script template");
    assert_eq!(
        sh_path.file_name().and_then(|n| n.to_str()),
        Some("build_check.sh")
    );
    let sh_body = fs::read_to_string(&sh_path).expect("read script");
    assert!(sh_body.starts_with("#!/usr/bin/env bash"));
    assert_ne!(fs::metadata(&sh_path).unwrap().permissions().mode() & 0o111, 0);

    let cleared = files_core::ops::toggle_executable_bit(&sh_path, false).expect("-x");
    assert_eq!(cleared & 0o111, 0);
    let restored = files_core::ops::toggle_executable_bit(&sh_path, true).expect("+x");
    assert_ne!(restored & 0o100, 0);
}
