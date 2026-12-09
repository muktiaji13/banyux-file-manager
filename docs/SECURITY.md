# BANYUX File Manager - Security Architecture & Filesystem Safety

BANYUX File Manager handles untrusted filenames, symbolic links, removable media, and externally downloaded archives. Every operation in `files-core` and `files-ui` enforces defense-in-depth filesystem safety.

## 1. Non-Root Execution Policy
- `apps/banyux-files/src/main.rs` checks `geteuid() == 0` before initializing GTK4 or touching user directories and immediately exits with code `1` if invoked as `root`.

## 2. Zero Shell Command String Assembly
- Neither **Open in Terminal** nor user-defined **Custom Actions** ever invoke `/bin/sh -c` or interpolate filenames into shell strings.
- `open_directory_in_terminal` spawns the resolved terminal binary directly via `execve` (`std::process::Command::new(&term_bin).current_dir(directory)`).
- `build_custom_action_argv` substitutes `%f`, `%F`, `%d`, and `%n` directly into discrete `OsString` argv slots passed to `execve`, neutralizing filenames containing `$()`, backticks, quotes, spaces, or semicolons.

## 3. Archive Traversal Prevention (Zip-Slip & Tar-Slip)
- Every archive entry path is validated by `validate_safe_archive_relpath` before extraction:
  - Rejects empty paths, NUL bytes, leading `/`, Windows drive prefixes, and any `..` (`Component::ParentDir`) traversal segments.
- Symbolic link entries inside TAR/ZIP archives are validated by `validate_safe_archive_link_target` so relative link targets cannot escape above the extraction root, and absolute symlink targets are rejected.
- `ensure_extraction_dir_chain_no_symlink` inspects every directory segment from the extraction root down to each output file using `symlink_metadata` (`lstat`) and refuses to write through pre-planted or archive-created directory symlinks.

## 4. Safe Deletion & Symlink Handling
- Default deletion (`Delete` key) moves items to the user's XDG Trash (`~/.local/share/Trash`) with atomic `.trashinfo` metadata so accidental deletions remain recoverable.
- Permanent deletion (`Shift+Delete` or Trash purge) requires an explicit `confirmed = true` confirmation gate in both UI and `files-core`.
- `delete_permanent_no_follow_symlinks` always inspects targets via `fs::symlink_metadata`: symbolic links pointing to directories are unlinked with `fs::remove_file` and **never** traversed recursively.

## 5. Special Device, FIFO & Socket Isolation
- `inspect_path` uses `lstat` (`fs::symlink_metadata`) and flags character devices, block devices, named pipes (`FIFO`), and Unix domain sockets (`is_special_file = true`).
- `PreviewPayload` and `ThumbnailCache` check `lstat` before calling `open()` and refuse to read special files (preventing indefinite hangs on named pipes or unintended reads from `/dev/*` nodes), while also passing `O_NOFOLLOW` on regular file reads.
- Config persistence (`ConfigStore::save`) refuses symlinked config targets and writes atomically (`0600` temporary file + `fsync` + `rename`).
