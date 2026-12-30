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

![A web project running in PoofPC: the terminal shows the Vite server, and its page is open in the built-in browser](docs/web-project.png)

**Clone a web project, run it, see it in the built-in browser. Close the window and poof: the project, its
`node_modules` and the browser data are deleted.**

PoofPC is a small Windows app that looks like a computer of its own, with a desktop, a start menu, a terminal, a file
explorer, Notepad, a task manager and a browser. Use it to try a project without leaving gigabytes behind, look around a
repository or make a mess.

**[⬇ Download PoofPC.exe](https://github.com/tradeytrade/poofpc/releases/latest/download/PoofPC.exe)** · Windows 10
or 11, 64-bit · nothing to install · no admin rights · no telemetry

> The file is not signed, so Windows SmartScreen may show a warning. Choose **More info → Run anyway** if you trust it.
> You can check it against its [SHA-256](https://github.com/tradeytrade/poofpc/releases/latest/download/PoofPC.exe.sha256)
> or [build it yourself](#build-it-yourself).

## Features

- **Disposable by default.** Each window is a fresh `C:\` that disappears when you close it. **Restart** in the start menu
  gives you a clean one at once.
- **Runs web projects** with your installed Node and pnpm. When the local server is ready, its page opens by itself, and
  hot reload works. The taskbar shows running servers with **Open** and **Stop**. Read first
  [how pnpm runs](#how-pnpm-runs).
- **A disposable browser** with its own cookies and history. Downloads go to `C:\Downloads` inside the session.
- **A terminal** with [over 50 commands](#commands), pipes, `&&`, wildcards, history, Tab completion and Ctrl+C.
- **A file explorer** with sorting, copy, cut, paste, rename and delete. It stays in sync with the terminal.
- **Notepad** to write and edit text files, and a **task manager** that shows only what runs inside PoofPC.
- **Your own look.** Choose a name, a wallpaper, an accent color and your apps. These
  [settings](#what-is-kept) are the only thing PoofPC keeps.
- **Fast Git clones** of public repositories, with live progress and a Cancel button.
- **Light.** One small `.exe` that uses almost no CPU when idle. The browser only starts when you open it.

| Installing the project | Editing a file while the server runs |
|---|---|
| ![A terminal after cloning a project and running pnpm install](docs/install.png) | ![A second terminal changes a style, and the page in the browser changes color at once](docs/live-edit.png) |

| Terminal and files | Notepad and task manager |
|---|---|
| ![A terminal using pipes next to a file explorer showing the same files](docs/terminal-and-explorer.png) | ![Notepad with a plan, and the task manager listing the apps and a running command](docs/notepad-and-task-manager.png) |

| Start menu and settings | Empty desktop |
|---|---|
| ![The start menu with its search field, and the settings with wallpapers and colors](docs/start-menu-and-settings.png) | ![The PoofPC desktop with six icons and a taskbar](docs/desktop.png) |

## Quick start

1. Install [Git for Windows](https://git-scm.com), [Node.js](https://nodejs.org) and pnpm (`npm install --global pnpm`), if
   you do not have them. PoofPC never installs them for you.
2. Download and open `PoofPC.exe`, double-click **Terminal** and type:

   ```text
   git clone https://github.com/xyflow/vite-react-flow-template
   cd vite-react-flow-template
   pnpm install
   pnpm dev
   ```

   The page opens by itself in the PoofPC browser.
3. Open a second terminal and change something:

   ```text
   cd vite-react-flow-template
   echo body { --xy-background-color: teal } >> src/index.css
   ```

   Or edit it with `notepad src/index.css`.

   The page follows at once. While another window covers it, it shows a still picture: click the page to bring it back.
4. Press Ctrl+C in the first terminal to stop the server, or just close the window. Poof.

Only do this with projects you trust: see [how pnpm runs](#how-pnpm-runs). Files, folders and the browser work without
Git, Node or pnpm.

## Commands

`help` lists them all. `help <command>` or `<command> /?` explains one with examples. Names in brackets do the same.

| Files and folders | |
|---|---|
| `dir` (`ls`), `tree` | Lists a folder, or shows it as a tree |
| `cd` | Changes folder |
| `mkdir` (`md`), `rmdir` (`rd`) | Creates folders; deletes an empty one, or a full one with `/s` |
| `copy` (`cp`), `move` (`mv`), `ren` (`rename`), `del` (`erase`, `rm`) | Copies, moves, renames and deletes |
| `touch` | Creates an empty file, or updates its date |
| `where` | Finds files by name in this folder and below |
| `attrib` | Shows attributes, without changing them |
| `hash` | Shows the SHA-256 of files |
| `zip`, `unzip` | Packs files; unpacks into a new folder |

| Text | |
|---|---|
| `type` (`cat`), `more` | Shows text, whole or page by page |
| `echo` | Prints text |
| `head`, `tail` | Shows the first or last lines |
| `find` | Shows the lines with a text |
| `findstr` (`grep`) | Shows the lines that fit a regular expression; `-r` searches a whole folder |
| `sort`, `wc` | Sorts lines; counts lines, words and bytes |
| `fc` (`diff`) | Compares two files |

| System | |
|---|---|
| `help`, `cls` (`clear`), `exit` | Explains commands, clears the screen, closes the terminal |
| `ver`, `hostname`, `whoami`, `uptime` | Describes this pretend PC, never your real one |
| `systeminfo` | The same in detail. The hardware is made up and labelled as simulated |
| `date`, `time` | Shows them, without changing them |
| `set` | Variables of this terminal, used as `%NAME%` |
| `history`, `title`, `color` | What you typed, the window title and its colors |
| `tasklist`, `taskkill` | Shows or ends what runs inside PoofPC, and nothing else |
| `shutdown`, `restart` | Closes PoofPC, or starts over with a clean session |

| Network | |
|---|---|
| `curl` | Downloads a page or file with GET; `-o` saves it in the session, up to 200 MB |
| `ping`, `nslookup` | Only for public names and addresses |
| `netstat` | Shows the servers that run in PoofPC, and nothing else |
| `ipconfig` | Shows a made-up address, labelled as simulated |

| Apps and projects | |
|---|---|
| `notepad` | Writes or edits a text file |
| `start` | Opens a file in Notepad, a folder in Files or a web address in the PoofPC browser |
| `git` | `clone`, `status`, `log`, `diff`, `branch`, `checkout`, `pull` |
| `pnpm` | `install`, `start`, `dev`, `build`, `test`, `run <script>` |

- `a | b` hands the text of one command to the next, as in `dir | find "readme"`. `a && b` runs the second only if the first
  worked. `>` writes the text to a file and `>>` adds to it.
- `*` and `?` stand for any letters in the last part of a path, as in `copy *.md docs`. They never match links, and `del`
  with them never deletes folders.
- PoofPC runs these commands itself, without `cmd` or PowerShell. Only `git` and `pnpm` start programs of your PC, and they
  do not work in pipes.

`git clone` only downloads the latest version of the default branch, which is much faster. Add `--full-history` for
everything. Only public `https://` repositories work, and only a short list of options is accepted.

## How pnpm runs

**Project code runs on your real PC, with access to your files. PoofPC does not isolate it, and it may leave files outside
the session. Only use projects you trust.**

- It runs only when you type a `pnpm` command, never after a clone or from the browser.
- pnpm keeps its store, cache, state and temporary files in `C:\.pnpm`, inside the session. Scripts do not receive your
  environment variables, so they do not get tokens from there.
- Every process it starts ends when you press Ctrl+C, choose **Stop** or close PoofPC.
- pnpm 10 and newer block the install scripts of dependencies unless the project allows them. PoofPC keeps that setting.
- It was tested with pnpm 9, 10, 11 and 12.

The details are in [SECURITY.md](SECURITY.md#what-pnpm-can-do).

## The browser

It uses Microsoft Edge WebView2, which comes with Windows 11 and most Windows 10 PCs. It never uses your Edge profile.

- **It is not anonymous.** Websites still see your real IP address.
- Closing only the browser window keeps its data until you close PoofPC. **Clear browsing data** deletes it earlier.
- It does not save passwords or fill in forms, and it denies the camera, microphone, location and notifications.
- It opens only `http` and `https`, in a single view without tabs. Other text is searched with DuckDuckGo.
- Downloads are never opened or run.

## How deletion works

Your files live in `%LOCALAPPDATA%\PoofPC\sessions\<random id>\files`, which the app shows as `C:\`. The browser keeps its
data next to it, in `browser`.

- **When you close the window,** it disappears at once. PoofPC then ends the browser and every Git and pnpm
  process, and deletes the session.
- **If PoofPC crashes or is killed,** the next start deletes what was left behind. A session that is still open in
  another PoofPC window is never touched.
- **Before deleting,** PoofPC checks that the folder is directly inside its own `sessions` folder, is not a link, has a
  valid random name and carries PoofPC's marker file. Links inside a session, such as the many in `node_modules`, are
  removed without touching what they point to.
- **If something cannot be deleted,** PoofPC tries again for a few seconds and leaves the rest for its next start. It never
  changes permissions to force it.

This is normal deletion, **not secure erasure**. Recovery software may be able to bring files back.

**Restart** does the same without closing the app: after you confirm, it shows a clean desktop at once, and ends and deletes
the old session in the background.

## What is kept

**Your settings are the only thing PoofPC keeps after you close it:** the user name you chose for PoofPC, the wallpaper, the
accent color, and which apps are on the desktop, on the taskbar and open at startup. History, paths, addresses and files are
never among them, and PoofPC never reads your Windows user name.

They are in `%LOCALAPPDATA%\PoofPC\settings.json`. To go back to the defaults, choose **Reset settings** in Settings. To
delete them, close PoofPC and delete that file, for example by pasting `%LOCALAPPDATA%\PoofPC` in the address bar of
Windows Explorer. PoofPC works without it.

## Limitations

- **PoofPC is not a virtual machine or a security sandbox.** The only code it runs from a session is a project's, through
  [`pnpm`](#how-pnpm-runs), and it does not isolate it.
- **Large projects keep deleting for some seconds after you close the window.** A project with 38,829 files took 15
  seconds. If you turn off the PC meanwhile, the next start of PoofPC deletes the rest.
- **Display scaling was only simulated.** At 125% and 150%, the browser was tested by simulating the change on 100%
  screens. It has not been tried on a screen that really uses them, or moved between screens with different scaling.
- pnpm is the only package manager, with a few commands and options. Script arguments cannot contain spaces or symbols
  that a system shell could interpret.
- Some projects use `npx` in their install script, which can fail together with pnpm on Windows. The project often runs
  anyway.
- A page pauses while another PoofPC window or menu covers it.
- Notepad edits UTF-8 text files up to 512 KB. It shows other text files, up to their first 1 MB, without changing them.
- The terminal has its own commands. It is not `cmd` or PowerShell, and it cannot run batch files. Commands work with texts
  of up to 16 MB.
- `unzip` refuses archives with links, passwords, unsafe names, more than 50,000 files or more than 2 GB of content.
- `ping` only works with IPv4, and many networks and servers ignore it.
- You cannot drag files in from Windows, or out to it.
- Git cannot use private repositories, `push`, submodules or Git LFS.
- Symbolic links are never followed, and links inside repositories become plain text files.
- It needs a graphics driver with OpenGL 2.1 or newer, which some virtual machines and remote desktops lack.
- **It has only been tested on Windows 11.** Windows 10 should work, but nobody has tried it yet. Reports are welcome.
- If PoofPC is killed in the instant it creates a session, an almost empty folder can stay behind.

### PoofPC or Windows Sandbox?

They solve different problems. **To run code you do not trust, use Windows Sandbox, not PoofPC.**

| | PoofPC | Windows Sandbox |
|---|---|---|
| Isolates programs from your PC | **No** | Yes, with a virtual machine |
| Runs programs | Only web projects, through your Node and pnpm | Yes |
| Good for | Trying web projects you trust, browsing repositories, throwaway files | Testing unknown software |
| Windows edition | Any Windows 10 or 11, including Home | Pro, Enterprise or Education |
| Setup | None | Turn on a Windows feature; needs virtualization and admin rights |
| Contents after closing | Deleted | Deleted |

## Measured performance

Release build 0.3.0 on Windows 11 with an Intel Core i5-12400F, 16 GB of RAM and an NVIDIA RTX 3060. Your results
will differ. Frame rates were measured on a 165 Hz screen, so 165 fps is the most it could show.

| What | Result |
|---|---|
| Window visible after starting | 184–216 ms (391 ms the first time) |
| CPU when idle, browser closed or on its start page | below 0.1% of one core |
| Memory when idle, browser closed | 66–67 MB (58–60 MB private) |
| Memory with the browser open on its start page | 358–359 MB in 7 processes (200–201 MB private) |
| Listing and sorting 50,000 files | 0.07 s, in the background |
| Scrolling through 50,000 files | 165 fps; 99% of frames within 6.4 ms, worst 12.1 ms |
| Typing in a file of 500 KB in Notepad | 165 fps; 99% of frames within 7.0 ms, worst 8.1 ms |
| During the first 12 s of cloning `rust-lang/rust` | 165 fps; 99% of frames within 6.4 ms, worst 6.7 ms |
| Window gone after closing | 14–31 ms |
| Session deleted and app ended, empty session | 92–95 ms (0.38–0.40 s with the browser open) |
| Restart with the browser open | old session and its programs gone 0.35 s after the click |
| The project of the quick start: clone, install, server ready | 0.7 s, 3.7 s, 0.6 s |
| Closing with that project running, 6,011 files | window gone in 6 ms, all deleted in 1.3 s |
| Size of the `.exe` | 9.3 MB |

With version 0.1.0, a complete clone of `rust-lang/rust` took 26 to 32 seconds, and deleting it 16 to 20 seconds. After you
close a session that large, PoofPC keeps deleting in the background with no window until it is done.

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

- Saving a file from a session to your real PC, on request
- Search in the explorer
- A signed executable

Suggestions are welcome in the [issues](https://github.com/tradeytrade/poofpc/issues). See
[CONTRIBUTING.md](CONTRIBUTING.md) to help, and [SECURITY.md](SECURITY.md) to report a security problem.

## License

[MIT](LICENSE)
