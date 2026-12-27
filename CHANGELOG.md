# Changelog

This project follows [Semantic Versioning](https://semver.org).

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

[0.1.0]: https://github.com/tradeytrade/poofpc/releases/tag/v0.1.0
