A tiny disposable PC. Close it and poof, it's gone.

**Download `PoofPC.exe` and run it.** There is nothing to install and no admin rights are needed.

The file is not signed, so Windows SmartScreen may show a warning. You can compare its SHA-256 with `PoofPC.exe.sha256`:

```powershell
Get-FileHash PoofPC.exe -Algorithm SHA256
```

PoofPC is not a virtual machine or a security sandbox. See the [README](https://github.com/tradeytrade/poofpc#limitations) and the [changelog](https://github.com/tradeytrade/poofpc/blob/main/CHANGELOG.md).
