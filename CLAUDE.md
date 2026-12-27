# PoofPC: working rules

Native Windows 10/11 app in Rust (eframe/egui) that looks like a tiny disposable computer: desktop, terminal,
file explorer. Closing it deletes everything created inside.
Tagline: "A tiny disposable PC. Close it and poof, it's gone."

## Principles
- Simplest solution that meets the spec. One crate, small modules, few dependencies, no speculative abstractions.
- PoofPC is NOT a VM or a security sandbox. Never claim it is. Never execute files from a session.
- No admin rights, no telemetry. Check current crate docs before using an API.
- Stable Rust, std threads and channels, no async runtime. Git goes through the installed `git.exe`; everything
  else must work without it.

## Safety-critical: sessions and deletion (`src/session.rs`)
- Session = `%LOCALAPPDATA%\PoofPC\sessions\<uuid>\` with `files\` (shown as `C:\`), a marker, and a lock file held open.
- Close: hide window, stop jobs, kill children (Job Object), release lock, delete session, exit.
- Startup: delete unlocked leftovers in the background. Never touch a session in use by another instance.
- Before deleting, verify: direct child of the sessions folder, not a link, valid UUID name, contains the marker.
- Neither `PoofPC\` nor `sessions\` may be a link. The lock check is never skipped. Creation locks before it marks.
- Only `files\` is ever deleted recursively, with `std::fs::remove_dir_all`. Everything else is removed by exact name.
- Normal deletion, not forensic erasure.

## Paths and files
- Every user path goes through `vpath`: `VPath::join` checks the text, `vpath::resolve` checks the disk right before
  each use. They reject escaping `..`, UNC, other drives, device names, alternate data streams, symlinks and
  junctions. No second resolver.
- Never delete `files\` itself, only items inside it. Deleting a link removes the link, never its target.
  Re-check the path immediately before deleting.
- Terminal and explorer share one file-operations module.
- Terminal commands are implemented in Rust. Never call cmd.exe or PowerShell.
- `ipconfig` output is simulated and labelled so. Never touch real network settings.

## Git
- clone, status, log, diff, branch, checkout, pull, with an explicit flag allowlist. Public `https://` only.
- `GIT_ALLOW_PROTOCOL=https`, `GIT_TERMINAL_PROMPT=0`; no credential helpers, hooks, pager or symlinks.

## Performance
- No file I/O, Git work or deletion on the UI thread. Virtualise lists and terminal output; cap scrollback.
- Repaint only on input, new data or animation. Progress updates at most 30 per second.
- Report measured numbers only.

## Workflow
- Tests first for path resolution, deletion, crash recovery, command parsing and Git argument filtering.
  Tests only touch folders they created themselves.
- Before each milestone commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- UI text in English and Spanish. Original dark theme, no Windows branding.
- Screenshots come from the real app (`--screenshots <dir>`), with no usernames, real paths or personal data.
- Nothing is made public without the owner's explicit OK.
