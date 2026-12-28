**Clone a web project, run it, see it in the built-in browser. Close it and poof, it's gone.**

**Download `PoofPC.exe` and run it.** There is nothing to install and no admin rights are needed.

New in 0.2.0:

- `pnpm install`, `start`, `dev`, `build`, `test` and `run <script>`, with your installed Node and pnpm. The page of a local
  server opens by itself, and the taskbar can open or stop it.
- A disposable browser. Its data is deleted with everything else.
- English is now the only language.

**Good to know:**

- Project code runs on your real PC with access to your files. PoofPC does not isolate it, so
  [only use projects you trust](https://github.com/tradeytrade/poofpc#how-pnpm-runs).
- The browser is not anonymous: websites still see your real IP address.
- Version 0.1.0 does not clean up sessions left behind by 0.2.0. If PoofPC 0.2.0 is killed, start 0.2.0 again to delete them.

The file is not signed, so Windows SmartScreen may show a warning. You can compare its SHA-256 with `PoofPC.exe.sha256`:

```powershell
Get-FileHash PoofPC.exe -Algorithm SHA256
```

PoofPC is not a virtual machine or a security sandbox. See the [README](https://github.com/tradeytrade/poofpc#limitations) and the [changelog](https://github.com/tradeytrade/poofpc/blob/main/CHANGELOG.md).
