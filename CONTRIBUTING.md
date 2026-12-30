# Contributing

Thanks for your interest! Small, focused pull requests are the easiest to review.

## Setup

You need Windows 10 or 11 with WebView2, stable Rust with the MSVC toolchain, [Git for Windows](https://git-scm.com),
[Node.js](https://nodejs.org) and pnpm (`npm install --global pnpm`).

```powershell
cargo run
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests that create symbolic links skip themselves if your account may not create them. Turn on Windows Developer
Mode to run them. They always run in CI. A few tests need the network and only run on request:

```powershell
cargo test network -- --ignored
```

## Ground rules

- Prefer the simplest solution, with few dependencies. No admin rights and no telemetry.
- Changes to deletion, path checks, unpacking, settings or the Git and pnpm allowlists need tests that fail without the change. Tests only touch
  folders they created themselves.
- Every path a user can influence goes through `src/vpath.rs`, right before it is used. There is no second resolver.
- Sessions are only deleted by `src/session.rs`, after all its checks. Its lock check is never skipped.
- Commands are written in Rust. Never call `cmd.exe` or PowerShell. Git only runs through `src/git.rs`, and Node and
  pnpm through `src/pnpm.rs`.
- No command may show data of the real PC. Made-up values are labelled as simulated.
- Settings are the only thing kept after closing, and they never contain anything from a session.
- Never claim or imply that PoofPC is a sandbox. Only a `pnpm` command typed by the user may run files from a session.
- Every process belongs to a Job Object, so that nothing outlives the app.
- Keep file, Git and deletion work off the UI thread.
- Everything is in English: visible text, code, comments, documentation, commits and release notes. Text that people
  type, file names, paths and the clipboard keep full support for accents and every other letter.

## Developer tools

These are compiled only with the `dev` feature and are not part of a release:

```powershell
cargo run --release --features dev -- --screenshots shots
cargo run --release --features dev -- --measure report.txt
```
