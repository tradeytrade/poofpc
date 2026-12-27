<p align="center">
  <img src="assets/logo-256.png" width="128" alt="PoofPC logo: a small monitor dissolving into a puff">
</p>

<h1 align="center">PoofPC</h1>

<p align="center"><b>A tiny disposable PC. Close it and poof, it's gone.</b></p>

<p align="center">
  <a href="https://github.com/tradeytrade/poofpc/actions/workflows/ci.yml"><img src="https://github.com/tradeytrade/poofpc/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <a href="https://github.com/tradeytrade/poofpc/releases/latest"><img src="https://img.shields.io/github/v/release/tradeytrade/poofpc" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/tradeytrade/poofpc" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-3fc1a5" alt="Windows 10 and 11">
</p>

<p align="center">English · <a href="README.es.md">Español</a></p>

![A terminal and a file explorer open on the PoofPC desktop, showing the same files](docs/terminal-and-explorer.png)

PoofPC is a small Windows app that looks like a computer of its own, with a desktop, a terminal and a file explorer.
Use it to look around a repository, try some commands or make a mess. When you close it, everything you created
inside is deleted.

**[⬇ Download PoofPC.exe](https://github.com/tradeytrade/poofpc/releases/latest/download/PoofPC.exe)** · Windows 10
or 11, 64-bit · nothing to install · no admin rights · no telemetry

> The file is not signed, so Windows SmartScreen may show a warning. Choose **More info → Run anyway** if you trust it.
> You can check it against its [SHA-256](https://github.com/tradeytrade/poofpc/releases/latest/download/PoofPC.exe.sha256)
> or [build it yourself](#build-it-yourself).

## Features

- **Disposable by default.** Each window is a fresh `C:\` that disappears when you close it.
- **A terminal** with history, Tab completion, copy and paste, and Ctrl+C to cancel.
- **A file explorer** with sorting, copy, cut, paste, rename, delete and a text viewer. It stays in sync with the terminal.
- **Fast Git clones** of public repositories, with live progress and a Cancel button.
- **Light.** One small `.exe` that uses almost no CPU when idle.
- **English and Spanish**, chosen from your system and switchable at any time.

| Empty desktop | Cloning a repository |
|---|---|
| ![The PoofPC desktop with four icons and a taskbar](docs/desktop.png) | ![A clone of rust-lang/rust in progress with a progress bar and a Cancel button](docs/clone.png) |

## Quick start

1. Download and open `PoofPC.exe`.
2. Double-click **Terminal** and type:

   ```text
   mkdir demo
   cd demo
   echo Hello > hello.txt
   git clone https://github.com/octocat/Hello-World
   dir
   ```

3. Double-click **Files** to see the same folders.
4. Close the window. Poof.

Git commands need [Git for Windows](https://git-scm.com). Everything else works without it.

## Commands

| Command | What it does |
|---|---|
| `help` | Shows the list of commands |
| `dir`, `ls` | Lists a folder |
| `cd` | Changes folder |
| `mkdir` | Creates folders |
| `rmdir` | Deletes an empty folder; `rmdir /s` includes its contents |
| `type`, `cat` | Shows a text file, up to 1 MB |
| `echo` | Prints text; `>` writes it to a file and `>>` appends it |
| `copy`, `move`, `ren`, `del` | Copies, moves, renames and deletes |
| `tree` | Shows folders as a tree |
| `cls` | Clears the screen |
| `ipconfig` | Shows a made-up private address, labelled as simulated |
| `git` | `clone`, `status`, `log`, `diff`, `branch`, `checkout`, `pull` |
| `exit` | Closes the terminal |

`git clone` only downloads the latest version of the default branch, which is much faster. Add `--full-history` for
everything. Only public `https://` repositories work, and only a short list of options is accepted.

## How deletion works

Your files live in `%LOCALAPPDATA%\PoofPC\sessions\<random id>\files`, which the app shows as `C:\`.

- **When you close the window,** it disappears at once. PoofPC then stops running work, ends any Git process and deletes
  the session.
- **If PoofPC crashes or is killed,** the next start deletes what was left behind. A session that is still open in
  another PoofPC window is never touched.
- **Before deleting,** PoofPC checks that the folder is directly inside its own `sessions` folder, is not a link, has a
  valid random name and carries PoofPC's marker file. Links inside a session are removed without touching what they
  point to.

This is normal deletion, **not secure erasure**. Recovery software may be able to bring files back.

## Limitations

- **PoofPC is not a virtual machine or a security sandbox.** It does not isolate programs. It never runs files from a
  session, so you cannot install or start programs in it.
- The terminal has its own small set of commands. It is not `cmd` or PowerShell: there are no pipes, wildcards or scripts.
- You cannot drag files in from Windows, or out to it.
- Git cannot use private repositories, `push`, submodules or Git LFS.
- Symbolic links are never followed, and links inside repositories become plain text files.
- It needs a graphics driver with OpenGL 2.1 or newer, which some virtual machines and remote desktops lack.
- **It has only been tested on Windows 11.** Windows 10 should work, but nobody has tried it yet. Reports are welcome.
- If PoofPC is killed in the instant it creates a session, an almost empty folder can stay behind.

### PoofPC or Windows Sandbox?

They solve different problems. **To run a program you do not trust, use Windows Sandbox, not PoofPC.**

| | PoofPC | Windows Sandbox |
|---|---|---|
| Isolates programs from your PC | **No** | Yes, with a virtual machine |
| Runs programs | No | Yes |
| Good for | Browsing repositories, trying commands, throwaway files | Testing unknown software |
| Windows edition | Any Windows 10 or 11, including Home | Pro, Enterprise or Education |
| Setup | None | Turn on a Windows feature; needs virtualization and admin rights |
| Contents after closing | Deleted | Deleted |

## Measured performance

Release build 0.1.0 on Windows 11 with an Intel Core i5-12400F, 16 GB of RAM and an NVIDIA RTX 3060. Your results
will differ. Frame rates were measured on a 60 Hz screen, so 60 fps is the most it could show.

| What | Result |
|---|---|
| Window visible after starting | 170–191 ms (233 ms the first time) |
| CPU when idle, over 20 seconds | below 0.1% of one core |
| Memory when idle | 67 MB (58 MB private) |
| Listing and sorting 50,000 files | 0.1–0.3 s, in the background |
| Scrolling through 50,000 files | 60 fps; 99% of frames within 17.0 ms, worst 18.0 ms |
| During the first 12 s of cloning `rust-lang/rust` | 60 fps; 99% of frames within 17.0 ms, worst 18.2 ms |
| Window gone after closing | 15–16 ms |
| Session deleted and app ended, empty session | 91–93 ms |
| Closing during a clone, with 50,000 files in the session | window gone in 52 ms, Git stopped in 61 ms, all deleted in 5.4 s |
| Size of the `.exe` | 7.7 MB |

A complete clone of `rust-lang/rust` took 26 to 32 seconds, and deleting it 16 to 20 seconds. After you close a session that
large, PoofPC keeps deleting in the background with no window until it is done.

## Build it yourself

You need stable [Rust](https://rustup.rs) with the MSVC toolchain.

```powershell
git clone https://github.com/tradeytrade/poofpc
cd poofpc
cargo build --release
.\target\release\poofpc.exe
```

## Roadmap

Ideas, not promises:

- Wildcards such as `*.txt` in `dir`, `copy` and `del`
- Saving a file from a session to your real PC, on request
- Search in the explorer
- A signed executable

Suggestions are welcome in the [issues](https://github.com/tradeytrade/poofpc/issues). See
[CONTRIBUTING.md](CONTRIBUTING.md) to help, and [SECURITY.md](SECURITY.md) to report a security problem.

## License

[MIT](LICENSE)
