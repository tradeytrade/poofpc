# Security

## What to expect

PoofPC is **not** a sandbox, and it does not isolate programs. Closing it is normal deletion, not secure erasure.

### What pnpm can do

`pnpm install`, `start`, `dev`, `build`, `test` and `run <script>` run the code of the project and of its dependencies on
your real PC, as you. That code can read, change and send any file you can, use the network and leave files or programs
outside the session. Only use projects you trust.

PoofPC limits accidents, not malicious code:

- pnpm runs only when you type a command. A clone, a page or a download never starts it.
- It uses your installed Node and pnpm, and never installs them. pnpm is told not to download other versions of itself or
  of Node.
- pnpm is started directly, not through `pnpm.cmd`, and arguments with symbols that a shell could interpret are refused.
  pnpm itself runs the scripts of a project with `cmd.exe`.
- The environment is built from nothing. It has no tokens or settings of yours, and a proxy address is left out if it
  contains a password. The home folder, the temporary folder and pnpm's store, cache and state point into the session.
  Your `.npmrc` is not read.
- pnpm looks for a workspace in the folders above a project. PoofPC sets the top folder, so that it never finds one outside
  the session.
- pnpm 10 and newer block the install scripts of dependencies unless the project allows them. pnpm 9 runs them.
- All processes belong to a Windows Job Object, so they end with the command and with PoofPC, even if it crashes. A
  malicious program could still ask another part of Windows to start something for it.
- A page opens by itself only if its address is `localhost`, `127.0.0.1` or `[::1]` and only processes of that command
  listen on its port. While a server runs, other programs on your PC can reach it, and other devices too if the project
  listens on the network.

### What the browser does

- Its data lives inside the session and is deleted with it. It never uses your Edge profile.
- It is not anonymous. Websites see your real IP address.
- It uses Microsoft Edge WebView2, which Microsoft updates. Settings that an administrator applies to Edge or WebView2 on
  the PC can also apply here and change how it behaves.
- It opens only `http` and `https`. It denies permissions, and never opens or runs a download.

### What the terminal does

- Every command except `git` and `pnpm` is part of PoofPC. It never starts `cmd.exe`, PowerShell or a Windows tool, and
  `start` opens files only in Notepad, whatever they are.
- `systeminfo`, `whoami`, `hostname`, `set`, `tasklist`, `netstat` and `ipconfig` do not show anything of your real PC.
  Made-up values are labelled as simulated.
- `ping`, `nslookup` and `curl` do use your real network, so the other side sees your real IP address. `ping` and
  `nslookup` refuse private addresses and local names. `curl` only sends GET requests to `http` and `https` addresses,
  without cookies or Windows credentials. It can reach servers on your PC and your local network, like the browser.
- `unzip` checks the whole archive before it writes anything. It refuses links, names that would leave the folder, and zip
  bombs, and it only unpacks into a new folder.
- `taskkill` and the task manager only know what PoofPC started. They cannot list or end anything else.

### What stays on your PC

Only `%LOCALAPPDATA%\PoofPC\settings.json`: your user name for PoofPC, wallpaper, accent color and app lists. It never
contains history, paths, addresses or files. A damaged file, or a link in its place, is ignored. Delete the file to
remove it.

## What to report

These would be security problems, and reports are welcome:

- PoofPC itself deletes, changes or reads something outside its own session.
- PoofPC deletes a session that another running copy is using.
- Anything makes PoofPC or Git run a program without a `pnpm` command that you typed.
- The allowlists for Git or pnpm can be bypassed, or a script receives one of your environment variables.
- A process started by PoofPC keeps running after it ends, without trying to escape on purpose.
- A command shows data of your real PC, such as its name, its user, its addresses, its environment variables or its
  programs.
- An archive or a download writes outside the session, or anything from a session ends up in `settings.json`.
- Restart, `taskkill` or the task manager ends something that PoofPC did not start.
- A page can read files, or make the browser open something other than `http` and `https`.

## Reporting

Please [report it privately](https://github.com/tradeytrade/poofpc/security/advisories/new) instead of opening a
public issue. Only the latest release is supported.
