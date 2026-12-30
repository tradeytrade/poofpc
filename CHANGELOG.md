# Changelog

This project follows [Semantic Versioning](https://semver.org).

## [0.3.0] - Unreleased

### Added

- 35 new terminal commands, among them `grep`, `sort`, `more`, `zip`, `unzip`, `curl`, `ping`, `tasklist` and `hash`. The [README](README.md#commands) lists them all.
- Pipes between text commands, `&&`, `>` and `>>` for every text command, wildcards, and variables with `set`.
- `help` groups commands by category. `help <command>` and `<command> /?` show examples, and a typing mistake gets a suggestion.
- A start menu with app search, Settings, Restart and Shut down.
- Restart: erases the session and shows a clean desktop at once, without closing the app.
- Notepad, which edits text files and warns before unsaved text is lost.
- A task manager for what runs inside PoofPC, with CPU, memory and End task.
- Settings: user name, wallpaper, accent color and which apps are on the desktop, on the taskbar and open at startup. They are
  the only thing kept after closing, in `%LOCALAPPDATA%\PoofPC\settings.json`.
- Select all in the right-click menu of text fields.

### Changed

- Text files open in Notepad instead of a read-only viewer.
- The prompt of the terminal starts with the user name.
- The logo in the taskbar opens the start menu instead of About.

### Fixed

- A browser download could, rarely, show "Cancelled" and stop although nobody had cancelled it.

## [0.2.0] - 2026-12-28

### Added

- Web projects: `pnpm install`, `start`, `dev`, `build`, `test` and `run <script>`, with your installed Node and pnpm. Output
  is live, and Ctrl+C stops everything the command started. Project code runs on your real PC:
  [read this first](README.md#how-pnpm-runs).
- When a local server of the project is ready, its page opens once in the browser. The taskbar shows running servers with
  Open and Stop.
- A disposable browser, based on Microsoft Edge WebView2, with downloads to `C:\Downloads` and a button to clear its data.
  It is not anonymous.
- Closing PoofPC, or starting it after a crash, also deletes the browser data.

### Changed

- English is now the only language. Accents and every other letter still work in everything you type.
- Desktop icons use a second column when the window is low.

### Fixed

- Part of a session could stay on the disk forever if a program created a folder link that nobody may list, as Windows does
  with `Content.IE5`. If the normal deletion fails, PoofPC now removes the folder links inside the session, never their
  targets, and tries again. The same goes for a folder that you delete in the terminal or the explorer.

### Good to know

- Version 0.1.0 does not clean up sessions left behind by 0.2.0 after a crash. Start 0.2.0 or later to delete them.

## [0.1.0] - 2026-12-27

First release.

- Disposable sessions that are deleted on close, or on the next start after a crash.
- Desktop with movable windows, a taskbar and a clock.
- Terminal with file commands, history, Tab completion, cancellation and selectable output.
- File explorer with sorting, copy, cut, paste, rename, delete and a read-only text viewer.
- `git clone`, `status`, `log`, `diff`, `branch`, `checkout` and `pull` for public https repositories.
- English and Spanish.
- Copy and paste with other programs in every text field: Ctrl+C, Ctrl+X, Ctrl+V, Shift+Insert and a right-click menu,
  plus Ctrl+Shift+V in the terminal. Pasted text becomes a single line and never runs by itself.
- A new folder asks for its name right away.

### Fixed before release

- Pasting did nothing, and copied text never left the app, because the build was missing the Windows clipboard.
- After a click on its output, the terminal ignored typing and pasting until its input line was clicked.
- Enter in the address bar opened the selected folder instead of the typed one.
- Right-clicking the empty part of the terminal did nothing.
- Ctrl+C in the text viewer emptied the clipboard when nothing was selected.

[0.3.0]: https://github.com/tradeytrade/poofpc/releases/tag/v0.3.0
[0.2.0]: https://github.com/tradeytrade/poofpc/releases/tag/v0.2.0
[0.1.0]: https://github.com/tradeytrade/poofpc/releases/tag/v0.1.0
