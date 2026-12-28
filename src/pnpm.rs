//! Runs a project's scripts through the installed Node and pnpm. This is the only place where PoofPC
//! executes files from a session, and only after the user typed the command.

use crate::fsops::{self, FsError};
use crate::git::{for_each_line, hide_real_path, plain};
use crate::job::{self, Job};
use crate::vpath::{self, VPath};
use std::env;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf, absolute};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing, or a pnpm command that PoofPC does not offer.
    Command,
    MissingScript,
    Argument(String),
}

/// Turns what the user typed after `pnpm` into arguments for pnpm, or refuses it.
pub fn filter(args: &[String]) -> Result<Vec<String>, Refusal> {
    const INSTALL_FLAGS: &[&str] = &[
        "--dev",
        "--frozen-lockfile",
        "--ignore-scripts",
        "--no-frozen-lockfile",
        "--offline",
        "--prefer-offline",
        "--prod",
    ];
    let (command, mut args) = args.split_first().ok_or(Refusal::Command)?;
    let script = match command.as_str() {
        "install" => {
            if let Some(bad) = args.iter().find(|a| !INSTALL_FLAGS.contains(&a.as_str())) {
                return Err(Refusal::Argument(bad.clone()));
            }
            return Ok([std::slice::from_ref(command), args].concat());
        }
        "start" | "dev" | "build" | "test" => command,
        "run" => {
            let (script, rest) = args.split_first().ok_or(Refusal::MissingScript)?;
            args = rest;
            script
        }
        _ => return Err(Refusal::Command),
    };
    // pnpm runs scripts with a system shell, so nothing that a shell could interpret gets through.
    let safe = |a: &&String| {
        let allowed = |c: char| c.is_alphanumeric() || r"._-/\:=,@+~".contains(c);
        !a.is_empty() && a.chars().all(allowed)
    };
    if script.starts_with(['-', '/']) || !safe(&script) {
        return Err(Refusal::Argument(script.clone()));
    }
    if let Some(bad) = args.iter().find(|a| !safe(a)) {
        return Err(Refusal::Argument(bad.clone()));
    }
    // `run` keeps pnpm from treating the name as a program when the script is missing. Everything
    // after the name goes to the script, not to pnpm.
    let mut out = vec!["run".to_owned(), script.clone()];
    out.extend_from_slice(args);
    Ok(out)
}

/// How to start pnpm without its `.cmd` file, which would need a system shell.
#[derive(Debug, PartialEq, Eq)]
struct Pnpm {
    node: PathBuf,
    /// `pnpm.exe`, or the script that Node has to run.
    main: PathBuf,
    /// The folder with the `pnpm` command, for scripts that call pnpm themselves.
    folder: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Missing {
    Node,
    Pnpm,
}

/// PATH and the usual install locations, for programs installed while PoofPC was open.
fn program_folders() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let usual = [
        ("ProgramFiles", "nodejs"),
        ("APPDATA", "npm"),
        ("LOCALAPPDATA", r"pnpm\bin"),
        ("LOCALAPPDATA", "pnpm"),
    ];
    let usual = usual
        .into_iter()
        .filter_map(|(base, folder)| Some(PathBuf::from(env::var_os(base)?).join(folder)));
    env::split_paths(&path).chain(usual).collect()
}

/// Looks through absolute folders only, so never in the current one.
fn find(folders: &[PathBuf]) -> Result<Pnpm, Missing> {
    let folders = || folders.iter().filter(|f| f.is_absolute());
    let mut nodes = folders().map(|f| f.join("node.exe"));
    let node = nodes.find(|exe| exe.is_file()).ok_or(Missing::Node)?;
    let main = |folder: &PathBuf| {
        let exe = folder.join("pnpm.exe");
        if exe.is_file() {
            return Some(exe);
        }
        let shim = std::fs::read_to_string(folder.join("pnpm.cmd")).ok()?;
        shim_target(folder, &shim).filter(|main| main.is_file())
    };
    let (main, folder) = folders()
        .find_map(|folder| Some((main(folder)?, folder.clone())))
        .ok_or(Missing::Pnpm)?;
    Ok(Pnpm { node, main, folder })
}

/// The program or script that a `pnpm.cmd` written by npm or pnpm starts. Corepack's is skipped,
/// because Corepack downloads pnpm by itself.
fn shim_target(folder: &Path, shim: &str) -> Option<PathBuf> {
    let paths = shim.split('"').filter_map(|quoted| {
        let path = quoted
            .strip_prefix("%~dp0")
            .or(quoted.strip_prefix("%dp0%"))?;
        Some(path.trim_start_matches('\\'))
    });
    let names = ["pnpm.exe", "pnpm.cjs", "pnpm.mjs"];
    let mut paths = paths.filter(|p| p.rsplit('\\').next().is_some_and(|n| names.contains(&n)));
    absolute(folder.join(paths.next()?)).ok()
}

/// The folder pnpm must treat as the top of the project. Without it, pnpm would keep looking above
/// the session, and could install into a folder of the user.
fn project_top(root: &Path, cwd: &VPath) -> Option<VPath> {
    let nearest = |file: &str| {
        let mut folder = Some(cwd.clone());
        while let Some(here) = folder {
            if here.child(file).is_ok_and(|f| fsops::is_file(root, &f)) {
                return Some(here);
            }
            folder = here.parent();
        }
        None
    };
    nearest("pnpm-workspace.yaml").or_else(|| nearest("package.json"))
}

/// Everything that pnpm and the scripts keep for themselves goes here, inside `files\`.
const HOME: &str = r".pnpm\home";
const TEMP: &str = r".pnpm\temp";
const FOLDERS: &[&str] = &[
    ".pnpm",
    HOME,
    TEMP,
    r".pnpm\home\AppData",
    r".pnpm\home\AppData\Local",
    r".pnpm\home\AppData\Local\pnpm",
    r".pnpm\home\AppData\Local\pnpm\config",
    r".pnpm\home\AppData\Roaming",
];

/// The settings file of pnpm 10 and older. They hide a variable with this setting from the scripts
/// they run, so a pnpm started by a script would download the version that the project asks for.
const OLD_SETTINGS: (&str, &str) = (
    r".pnpm\home\AppData\Local\pnpm\config\rc",
    "manage-package-manager-versions=false\n",
);

/// pnpm with an environment built from nothing, so it gets no tokens, settings or folders of the
/// user. pnpm itself never downloads another pnpm or Node.
fn command(pnpm: &Pnpm, git: Option<&Path>, root: &Path, top: &VPath) -> io::Result<Command> {
    let inside = |path: &str| PathBuf::from(plain(root)).join(path);
    let home = inside(HOME);
    let system = env::var_os("SystemRoot").map(PathBuf::from);
    let system = system.ok_or_else(|| io::Error::other("SystemRoot is not set"))?;
    let system32 = system.join("System32");
    let folders = [pnpm.node.parent(), Some(&pnpm.folder)]
        .into_iter()
        .chain([git.and_then(Path::parent), Some(&system32), Some(&system)])
        .flatten();
    let path = env::join_paths(folders).map_err(io::Error::other)?;

    let is_program = pnpm.main.extension().is_some_and(|e| e == "exe");
    let mut cmd = Command::new(if is_program { &pnpm.main } else { &pnpm.node });
    if !is_program {
        cmd.arg(&pnpm.main);
    }
    cmd.env_clear();
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"] {
        // A proxy address can carry a password.
        if let Some(value) = env::var_os(name)
            && !value.to_string_lossy().contains('@')
        {
            cmd.env(name, value);
        }
    }
    for name in [
        "SystemDrive",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Some(value) = env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("PATH", path)
        .env("PATHEXT", ".COM;.EXE;.BAT;.CMD")
        .env("SystemRoot", &system)
        .env("windir", &system)
        .env("ComSpec", system32.join("cmd.exe"))
        .env("OS", "Windows_NT")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("APPDATA", home.join(r"AppData\Roaming"))
        .env("LOCALAPPDATA", home.join(r"AppData\Local"))
        .env("TEMP", inside(TEMP))
        .env("TMP", inside(TEMP))
        .env("PNPM_HOME", &home)
        .env("NPM_CONFIG_WORKSPACE_DIR", inside(&top.parts().join("\\")))
        .env("pnpm_config_store_dir", inside(r".pnpm\store"))
        .env("pnpm_config_cache_dir", inside(r".pnpm\cache"))
        .env("pnpm_config_state_dir", inside(r".pnpm\state"))
        .env("pnpm_config_pm_on_fail", "ignore")
        .env("pnpm_config_runtime_on_fail", "ignore")
        .env("pnpm_config_update_notifier", "false")
        // Build scripts of dependencies stay blocked, but that does not make the install fail.
        .env("pnpm_config_strict_dep_builds", "false")
        // There is nobody to answer questions.
        .env("pnpm_config_confirm_modules_purge", "false")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        // Pages open in PoofPC, never in the user's own browser.
        .env("BROWSER", "none")
        .env("NO_COLOR", "1")
        // Some development servers stop when their input ends, so it stays open.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(cmd)
}

pub enum Output {
    Line(String),
    ErrorLine(String),
    /// A server of this project is ready at this address.
    Server(String),
}

pub enum RunError {
    Missing(Missing),
    /// There is no `package.json` here.
    NoProject,
    Fs(FsError),
    Io(io::Error),
    /// pnpm has already explained the problem.
    Failed,
    Cancelled,
}

impl From<io::Error> for RunError {
    fn from(e: io::Error) -> Self {
        RunError::Io(e)
    }
}

impl From<FsError> for RunError {
    fn from(e: FsError) -> Self {
        RunError::Fs(e)
    }
}

/// Runs pnpm in `cwd` with arguments from [`filter`], until it and everything it started has ended.
pub fn run(
    root: &Path,
    cwd: &VPath,
    args: &[String],
    git: Option<&Path>,
    job: &Job,
    emit: &mut dyn FnMut(Output),
) -> Result<(), RunError> {
    let pnpm = find(&program_folders()).map_err(RunError::Missing)?;
    let top = project_top(root, cwd).ok_or(RunError::NoProject)?;
    for folder in FOLDERS {
        let folder = VPath::default().join(folder).map_err(FsError::Path)?;
        if !fsops::is_folder(root, &folder) {
            fsops::create_folder(root, &folder)?;
        }
    }
    let (file, text) = OLD_SETTINGS;
    let file = VPath::default().join(file).map_err(FsError::Path)?;
    fsops::write(root, &file, text, false)?;
    let mut cmd = command(&pnpm, git, root, &top)?;
    let folder = vpath::resolve(root, cwd).map_err(FsError::Path)?;
    cmd.args(args).current_dir(plain(&folder));
    // Closing the app then waits for these processes before it deletes the session.
    job::found_family()?;
    execute(cmd, root, job, emit)
}

fn execute(
    mut cmd: Command,
    root: &Path,
    job: &Job,
    emit: &mut dyn FnMut(Output),
) -> Result<(), RunError> {
    const CHECK: Duration = Duration::from_millis(100);
    const MAX_SERVERS: usize = 20;
    let mut child = job.spawn(&mut cmd)?;
    let (send, receive) = mpsc::sync_channel(256);
    let send_errors = send.clone();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            whole_lines(stdout, |line| {
                let _ = send.send((false, line));
            });
        });
        scope.spawn(move || {
            whole_lines(stderr, |line| {
                let _ = send_errors.send((true, line));
            });
        });
        let mut announced: Vec<Server> = Vec::new();
        let mut waiting: Vec<Server> = Vec::new();
        let mut checked = Instant::now();
        loop {
            // Without a server to wait for, this sleeps until there is output.
            let patience = if waiting.is_empty() {
                Duration::MAX
            } else {
                CHECK
            };
            match receive.recv_timeout(patience) {
                Ok((is_error, line)) => {
                    let line = hide_real_path(&without_codes(&line), root);
                    if let Some(server) = local_server(&line)
                        && announced.iter().all(|s| s.port != server.port)
                        && announced.len() < MAX_SERVERS
                    {
                        announced.push(server.clone());
                        waiting.push(server);
                    }
                    emit(if is_error {
                        Output::ErrorLine(line)
                    } else {
                        Output::Line(line)
                    });
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !waiting.is_empty() && checked.elapsed() >= CHECK {
                checked = Instant::now();
                waiting.retain(|server| {
                    let ready = server.is_run_by(job);
                    if ready {
                        emit(Output::Server(server.address.clone()));
                    }
                    !ready
                });
            }
        }
    });
    let status = child.wait()?;
    if job.is_cancelled() {
        Err(RunError::Cancelled)
    } else if status.success() {
        Ok(())
    } else {
        Err(RunError::Failed)
    }
}

/// Lines that end with `\n` or `\r\n`. Of text that is redrawn with `\r`, only the last version.
fn whole_lines(stream: Option<impl io::Read>, mut each: impl FnMut(String)) {
    let mut redrawn = None;
    for_each_line(stream, |line, unfinished| {
        if unfinished {
            redrawn = Some(line);
        } else if line.is_empty() {
            each(redrawn.take().unwrap_or_default());
        } else {
            redrawn = None;
            each(line);
        }
    });
    if let Some(line) = redrawn {
        each(line);
    }
}

/// A server announced by a script.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Server {
    /// The page to open.
    address: String,
    /// `None` for `localhost`, which can be either of the two addresses.
    host: Option<IpAddr>,
    port: u16,
}

impl Server {
    /// Whether every program that could answer at this address belongs to the job.
    fn is_run_by(&self, job: &Job) -> bool {
        const V4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
        const V6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let mut owners = listeners(self.port)
            .into_iter()
            .filter(|(at, _)| {
                at.is_unspecified() || self.host.map_or(*at == V4 || *at == V6, |h| *at == h)
            })
            .peekable();
        owners.peek().is_some() && owners.all(|(_, process)| job.contains(process))
    }
}

/// Finds the address of a server on this PC in a line of output.
fn local_server(line: &str) -> Option<Server> {
    let lower = line.to_ascii_lowercase();
    let mut starts = lower.match_indices("http");
    starts.find_map(|(start, _)| server_at(&lower[start..], &line[start..]))
}

fn server_at(lower: &str, line: &str) -> Option<Server> {
    let (scheme, default_port) = if lower.starts_with("https") {
        ("https", 443)
    } else {
        ("http", 80)
    };
    let after = lower[scheme.len()..].strip_prefix("://")?;
    let hosts = [
        ("localhost", None),
        ("127.0.0.1", Some(IpAddr::V4(Ipv4Addr::LOCALHOST))),
        ("[::1]", Some(IpAddr::V6(Ipv6Addr::LOCALHOST))),
    ];
    let (name, host) = hosts
        .into_iter()
        .find(|(name, _)| after.starts_with(name))?;
    let mut rest = &line[line.len() - after.len() + name.len()..];
    let mut port = default_port;
    if let Some(digits) = rest.strip_prefix(':') {
        let end = digits.find(|c: char| !c.is_ascii_digit());
        let (number, after) = digits.split_at(end.unwrap_or(digits.len()));
        port = number.parse().ok().filter(|&p| p > 0)?;
        rest = after;
    }
    let path = if rest.starts_with(['/', '?', '#']) {
        let end = rest.find(|c: char| !c.is_ascii_graphic() || r#""'`<>()[]{}\^|"#.contains(c));
        rest[..end.unwrap_or(rest.len())].trim_end_matches(['.', ',', ';', ':', '!'])
    } else {
        // Anything but the end of a sentence would make it another host.
        let next = rest.trim_start_matches(['.', ',', ';', '!', ')', ']', '>', '"', '\'']);
        if !next.is_empty() && !next.starts_with(char::is_whitespace) {
            return None;
        }
        ""
    };
    let slash = if path.starts_with('/') { "" } else { "/" };
    Some(Server {
        address: format!("{scheme}://{name}:{port}{slash}{path}"),
        host,
        port,
    })
}

/// The addresses where programs of this PC listen on `port`, with their process ids.
fn listeners(port: u16) -> Vec<(IpAddr, u32)> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    let table = |family: u16| {
        let mut table = vec![0_u32; 4096];
        loop {
            let mut bytes = size_of_val(table.as_slice()) as u32;
            // SAFETY: the pointer and size describe `table`.
            let result = unsafe {
                GetExtendedTcpTable(
                    table.as_mut_ptr().cast(),
                    &mut bytes,
                    0,
                    family.into(),
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            match result {
                NO_ERROR => return table,
                // It can grow between two calls.
                ERROR_INSUFFICIENT_BUFFER => table.resize(bytes as usize / 4 + 1024, 0),
                _ => return Vec::new(),
            }
        }
    };
    // Both tables hold a count and then rows of 32-bit values, in network order: MIB_TCPROW_OWNER_PID
    // (state, address, port, remote address, remote port, process) and MIB_TCP6ROW_OWNER_PID
    // (address ×4, scope, port, remote address ×4, remote scope, remote port, state, process).
    fn rows<const N: usize>(table: &[u32]) -> impl Iterator<Item = &[u32; N]> {
        let (count, rows) = table.split_first().unwrap_or((&0, &[]));
        rows.as_chunks::<N>().0.iter().take(*count as usize)
    }
    let is_port = |value: u32| u16::from_be(value as u16) == port;
    let (v4, v6) = (table(AF_INET), table(AF_INET6));
    let v4 = rows::<6>(&v4).filter(|r| is_port(r[2])).map(|r| {
        let address = Ipv4Addr::from(r[1].to_ne_bytes());
        (address.into(), r[5])
    });
    let v6 = rows::<14>(&v6).filter(|r| is_port(r[5])).map(|r| {
        let mut address = [0; 16];
        for (bytes, value) in address.chunks_mut(4).zip(r) {
            bytes.copy_from_slice(&value.to_ne_bytes());
        }
        (Ipv6Addr::from(address).into(), r[13])
    });
    v4.chain(v6).collect()
}

/// Removes colours and other terminal codes.
fn without_codes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    chars.find(|c| matches!(c, '@'..='~'));
                }
                Some(']') => {
                    // Ends with BEL or with ESC \.
                    if chars.find(|c| matches!(c, '\u{7}' | '\u{1b}')) == Some('\u{1b}') {
                        chars.next();
                    }
                }
                _ => {}
            },
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(line: &str) -> Result<Vec<String>, Refusal> {
        let words = line.split(' ').filter(|w| !w.is_empty());
        filter(&words.map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn only_the_offered_commands_are_accepted() {
        assert_eq!(run("install").unwrap(), ["install"]);
        for name in ["start", "dev", "build", "test"] {
            // `run` keeps pnpm from treating the name as a program when the script is missing.
            assert_eq!(run(name).unwrap(), ["run", name]);
        }
        assert_eq!(run("run lint:fix").unwrap(), ["run", "lint:fix"]);
        for line in [
            "",
            "add x",
            "i",
            "exec calc",
            "dlx x",
            "create vite",
            "remove x",
            "config list",
            "publish",
            "approve-builds",
            "self-update",
            "env use 20",
            "store path",
            "lint",
            "-v",
            "--dir .. install",
            "-C .. run dev",
            "-r run dev",
            "INSTALL",
            "login",
        ] {
            assert_eq!(run(line), Err(Refusal::Command), "{line}");
        }
        assert_eq!(run("run"), Err(Refusal::MissingScript));
    }

    #[test]
    fn install_takes_a_few_harmless_flags_and_no_packages() {
        assert_eq!(
            run("install --frozen-lockfile --ignore-scripts").unwrap(),
            ["install", "--frozen-lockfile", "--ignore-scripts"]
        );
        for arg in [
            "react",
            "--dir=..",
            "-C",
            "--global",
            "-g",
            "--store-dir=x",
            "--config.store-dir=x",
            "--modules-dir=x",
            "--virtual-store-dir=x",
            "--lockfile-dir=..",
            "--script-shell=x",
            "--pm-on-fail=download",
            "--dangerously-allow-all-builds",
            "--",
            "..",
            "",
        ] {
            let got = filter(&["install".into(), arg.into()]);
            assert_eq!(got, Err(Refusal::Argument(arg.into())), "{arg}");
        }
    }

    #[test]
    fn script_names_cannot_be_options_or_patterns() {
        for name in [
            "-r",
            "--filter=x",
            "/^dev/",
            "a b",
            "a&b",
            "",
            "%x%",
            "a\"b",
        ] {
            let got = filter(&["run".into(), name.into()]);
            assert_eq!(got, Err(Refusal::Argument(name.into())), "{name}");
        }
    }

    #[test]
    fn script_arguments_reach_the_script_unless_a_shell_could_read_them() {
        assert_eq!(
            run("dev -- --port 3000 --host=127.0.0.1 src/año.js").unwrap(),
            [
                "run",
                "dev",
                "--",
                "--port",
                "3000",
                "--host=127.0.0.1",
                "src/año.js"
            ]
        );
        for arg in [
            "a&calc", "a|b", "a>b", "<b", "%PATH%", "^", "\"", "a b", "$(x)", "`x`", "a;b", "'",
            "!x!", "(", ")", "a\nb", "a\0b", "*", "?", "",
        ] {
            let got = filter(&["dev".into(), arg.into()]);
            assert_eq!(got, Err(Refusal::Argument(arg.into())), "{arg:?}");
        }
    }

    struct Pc {
        _dir: tempfile::TempDir,
        top: PathBuf,
    }

    impl Pc {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let top = dir.path().to_owned();
            Self { _dir: dir, top }
        }

        fn file(&self, path: &str, text: &str) -> PathBuf {
            let path = self.top.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn find(&self, folders: &[&str]) -> Result<Pnpm, Missing> {
            find(&folders.iter().map(|f| self.top.join(f)).collect::<Vec<_>>())
        }
    }

    /// The files that npm writes for pnpm 9 to 11, and for pnpm 12.
    const NPM_SCRIPT: &str = "@ECHO off\r\nSETLOCAL\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  \
        SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\
        endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \
        \"%dp0%\\node_modules\\pnpm\\bin\\pnpm.cjs\" %*\r\n";
    const NPM_PROGRAM: &str = "@ECHO off\nSETLOCAL\nCALL :find_dp0\n\
        \"%dp0%\\node_modules\\pnpm\\pnpm.exe\"   %*\n";
    /// The one that pnpm writes for itself.
    const PNPM_SCRIPT: &str = "@SETLOCAL\r\n@IF EXIST \"%~dp0\\node.exe\" (\r\n  \
        \"%~dp0\\node.exe\"  \"%~dp0\\global\\5\\pnpm\\bin\\pnpm.mjs\" %*\r\n) ELSE (\r\n  \
        node  \"%~dp0\\global\\5\\pnpm\\bin\\pnpm.mjs\" %*\r\n)\r\n";

    #[test]
    fn pnpm_is_found_behind_its_command_file() {
        for (shim, target) in [
            (NPM_SCRIPT, r"node_modules\pnpm\bin\pnpm.cjs"),
            (NPM_PROGRAM, r"node_modules\pnpm\pnpm.exe"),
            (PNPM_SCRIPT, r"global\5\pnpm\bin\pnpm.mjs"),
        ] {
            let pc = Pc::new();
            let node = pc.file(r"node\node.exe", "");
            pc.file(r"npm\pnpm.cmd", shim);
            assert_eq!(pc.find(&["node", "npm"]), Err(Missing::Pnpm), "no target");
            let main = pc.file(&format!(r"npm\{target}"), "");
            let folder = pc.top.join("npm");
            assert_eq!(pc.find(&["node", "npm"]), Ok(Pnpm { node, main, folder }));
        }
    }

    #[test]
    fn a_real_program_needs_no_command_file() {
        let pc = Pc::new();
        assert_eq!(pc.find(&["a"]), Err(Missing::Node));
        pc.file(r"node\node.exe", "");
        let main = pc.file(r"a\pnpm.exe", "");
        assert_eq!(pc.find(&["a", "node"]).unwrap().main, main);
        assert_eq!(
            find(&["a".into(), ".".into(), "".into()]),
            Err(Missing::Node)
        );
    }

    #[test]
    fn corepack_is_not_used_because_it_downloads_pnpm() {
        let pc = Pc::new();
        pc.file(r"node\node.exe", "");
        pc.file(r"node\node_modules\corepack\dist\pnpm.js", "");
        let shim = NPM_SCRIPT.replace(r"pnpm\bin\pnpm.cjs", r"corepack\dist\pnpm.js");
        pc.file(r"node\pnpm.cmd", &shim);
        assert_eq!(pc.find(&["node"]), Err(Missing::Pnpm));
    }

    #[test]
    fn the_project_is_never_looked_for_above_the_session() {
        let pc = Pc::new();
        pc.file("pnpm-workspace.yaml", "packages: ['**']");
        pc.file("package.json", "{}");
        pc.file(r"files\alone\package.json", "{}");
        pc.file(r"files\alone\src\x.js", "");
        pc.file(r"files\many\pnpm-workspace.yaml", "");
        pc.file(r"files\many\a\package.json", "{}");
        pc.file(r"files\empty\x.txt", "");
        let root = fs::canonicalize(pc.top.join("files")).unwrap();
        let top = |cwd: &str| {
            let cwd = VPath::default().join(cwd).unwrap();
            project_top(&root, &cwd).map(|p| p.to_string())
        };
        assert_eq!(top("alone").as_deref(), Some(r"C:\alone"));
        assert_eq!(top(r"alone\src").as_deref(), Some(r"C:\alone"));
        assert_eq!(top(r"many\a").as_deref(), Some(r"C:\many"));
        assert_eq!(top("empty"), None);
        assert_eq!(top(""), None);
    }

    fn address(line: &str) -> Option<String> {
        local_server(&without_codes(line)).map(|s| s.address)
    }

    #[test]
    fn local_addresses_are_found_in_the_output() {
        for (line, want) in [
            (
                "  ➜  Local:   http://localhost:5173/",
                "http://localhost:5173/",
            ),
            (
                "  \u{1b}[32m➜\u{1b}[39m  Local: \u{1b}[36mhttp://localhost:\u{1b}[1m5173\u{1b}[22m/app/\u{1b}[39m",
                "http://localhost:5173/app/",
            ),
            ("- Local: http://localhost:3000", "http://localhost:3000/"),
            (
                "Listening on http://127.0.0.1:8080.",
                "http://127.0.0.1:8080/",
            ),
            (
                "open \"http://[::1]:4000/x?y=1#z\"",
                "http://[::1]:4000/x?y=1#z",
            ),
            ("at HTTPS://LOCALHOST:8443/", "https://localhost:8443/"),
            (
                "http://192.168.1.4:80/ http://localhost:81/",
                "http://localhost:81/",
            ),
            ("on http://localhost now", "http://localhost:80/"),
        ] {
            assert_eq!(address(line).as_deref(), Some(want), "{line}");
        }
        assert_eq!(local_server("https://localhost/").unwrap().port, 443);
    }

    #[test]
    fn other_addresses_are_ignored() {
        for line in [
            "Network: http://192.168.1.4:5173/",
            "http://0.0.0.0:5173/",
            "http://localhost.evil.com:5173/",
            "http://localhost:5173@evil.com/",
            "http://user@localhost:5173/",
            "http://localhost:99999/",
            "http://localhost:0/",
            "http://localhost:/",
            "http://localhost:51x/",
            "http://127.0.0.1.evil.com/",
            "http://127.0.0.2:80/",
            "http://localhost\\@evil.com/",
            "ws://localhost:5173/",
            "file://localhost/C:/x",
            "localhost:5173",
            "",
        ] {
            assert_eq!(address(line), None, "{line}");
        }
    }

    #[test]
    fn terminal_codes_are_removed_and_text_is_kept() {
        for (raw, want) in [
            ("\u{1b}[1;31mñandú\u{1b}[0m ✓", "ñandú ✓"),
            ("\u{1b}]0;title\u{7}after", "after"),
            ("\u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{1b}\\", "link"),
            ("\u{1b}[2K\u{1b}[1Gx\u{8}\u{0}", "x"),
            ("a\tb", "a\tb"),
            ("cut \u{1b}[3", "cut "),
        ] {
            assert_eq!(without_codes(raw), want);
        }
    }
}

/// Tests with the real Node and pnpm, in a file of their own.
#[cfg(test)]
#[path = "pnpm_tests.rs"]
mod process_tests;
