**Clone a web project, run it, see it in the built-in browser. Close it and poof, it's gone.**

**Download `PoofPC.exe` and run it.** There is nothing to install and no admin rights are needed.

New in 0.3.0:

- A terminal with over 50 commands, pipes, `&&`, wildcards and help with examples.
- A start menu, and **Restart** for a clean session without closing the app.
- Notepad and a task manager.
- Settings for your name, wallpaper, colors and apps.

Fixed: in 0.2.0, a browser download could, rarely, show "Cancelled" and stop although nobody had cancelled it.

**Good to know:**

- Settings are the only thing kept after closing. They are in `%LOCALAPPDATA%\PoofPC\settings.json`, which you can delete.
- Project code runs on your real PC with access to your files. PoofPC does not isolate it, so
  [only use projects you trust](https://github.com/tradeytrade/poofpc#how-pnpm-runs).
- The browser, `curl` and `ping` are not anonymous: the other side still sees your real IP address.

The file is not signed, so Windows SmartScreen may show a warning. You can compare its SHA-256 with `PoofPC.exe.sha256`:

```powershell
Get-FileHash PoofPC.exe -Algorithm SHA256
```

PoofPC is not a virtual machine or a security sandbox. See the [README](https://github.com/tradeytrade/poofpc#limitations) and the [changelog](https://github.com/tradeytrade/poofpc/blob/main/CHANGELOG.md).
