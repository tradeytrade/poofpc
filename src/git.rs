//! A deliberately small Git: an allowlist of subcommands and flags in front of the installed git.exe.

use crate::fsops::{self, Delete, FsError};
use crate::job::Job;
use crate::vpath::{self, VPath};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    NoSubcommand,
    Subcommand(String),
    Flag(String),
    MissingValue(String),
    Url,
    Argument(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Clone(CloneRequest),
    /// Arguments ready for git.exe, starting with the subcommand.
    Other(Vec<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct CloneRequest {
    pub url: String,
    pub folder: String,
    pub branch: Option<String>,
    /// `None` clones the full history of every branch.
    pub depth: Option<u32>,
}

/// Turns what the user typed after `git` into a request, or refuses it.
pub fn filter(args: &[String]) -> Result<Request, Refusal> {
    let (sub, args) = args.split_first().ok_or(Refusal::NoSubcommand)?;
    let (flags, forced): (&[&str], &[&str]) = match sub.as_str() {
        "clone" => return filter_clone(args).map(Request::Clone),
        "status" => (&["-s", "--short", "-b", "--branch"], &[]),
        "log" => (
            &["--oneline", "--graph", "--stat", "--all", "--decorate"],
            &["--no-ext-diff", "--no-textconv"],
        ),
        "diff" => (
            &[
                "--stat",
                "--cached",
                "--staged",
                "--name-only",
                "--name-status",
            ],
            &["--no-ext-diff", "--no-textconv"],
        ),
        "branch" => (
            &[
                "-a",
                "--all",
                "-r",
                "--remotes",
                "-v",
                "--show-current",
                "--list",
                "-d",
            ],
            &[],
        ),
        "checkout" => (&["-b"], &[]),
        "pull" => (&["--ff-only"], &["--progress"]),
        _ => return Err(Refusal::Subcommand(sub.clone())),
    };
    let mut out = vec![sub.clone()];
    out.extend(forced.iter().map(|f| f.to_string()));

    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" && sub != "pull" {
            out.push(arg.clone());
            for path in args.by_ref() {
                check_argument(path)?;
                out.push(path.clone());
            }
        } else if flags.contains(&arg.as_str()) {
            out.push(arg.clone());
        } else if sub == "log" && arg == "-n" {
            let count = args.next().filter(|n| is_number(n));
            let count = count.ok_or_else(|| Refusal::MissingValue(arg.clone()))?;
            out.push(format!("-{count}"));
        } else if sub == "log"
            && let Some(count) = arg.strip_prefix("--max-count=").or(arg.strip_prefix('-'))
            && is_number(count)
        {
            out.push(format!("-{count}"));
        } else if arg.starts_with('-') {
            return Err(Refusal::Flag(arg.clone()));
        } else if sub == "pull" {
            // A pull always uses the address the repository was cloned from.
            return Err(Refusal::Argument(arg.clone()));
        } else {
            check_argument(arg)?;
            out.push(arg.clone());
        }
    }
    Ok(Request::Other(out))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.len() < 10 && text.bytes().all(|b| b.is_ascii_digit())
}

/// Branches, revisions and paths below the current folder. Nothing that could name a place outside.
fn check_argument(arg: &str) -> Result<(), Refusal> {
    let allowed = |c: char| c.is_alphanumeric() || r"._-/\~^@{} +#=,".contains(c);
    if arg.is_empty()
        || arg.starts_with(['-', '/', '\\'])
        || !arg.chars().all(allowed)
        || arg.split(['/', '\\']).any(|part| part == "..")
    {
        return Err(Refusal::Argument(arg.to_owned()));
    }
    Ok(())
}

fn filter_clone(args: &[String]) -> Result<CloneRequest, Refusal> {
    let mut depth = Some(1);
    let mut branch = None;
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if arg.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let mut value = || {
            let value = inline.clone().or_else(|| args.next().cloned());
            value.ok_or_else(|| Refusal::MissingValue(flag.to_owned()))
        };
        match flag {
            "--full-history" if inline.is_none() => depth = None,
            "--single-branch" if inline.is_none() => {}
            "--depth" => {
                let n = value()?.parse().ok().filter(|&n: &u32| n > 0);
                depth = Some(n.ok_or_else(|| Refusal::MissingValue(flag.to_owned()))?);
            }
            "-b" | "--branch" => {
                let name = value()?;
                check_argument(&name)?;
                branch = Some(name);
            }
            _ if arg.starts_with('-') => return Err(Refusal::Flag(arg.clone())),
            _ => rest.push(arg),
        }
    }
    let url = rest.first().ok_or(Refusal::Url)?;
    let default_folder = check_url(url).ok_or(Refusal::Url)?;
    if let Some(extra) = rest.get(2) {
        return Err(Refusal::Argument(extra.to_string()));
    }
    Ok(CloneRequest {
        url: url.to_string(),
        folder: rest.get(1).map_or(default_folder, |f| f.to_string()),
        branch,
        depth,
    })
}

/// Accepts `https://host/path` without credentials, and returns the folder name Git would use.
fn check_url(url: &str) -> Option<String> {
    let scheme = url.get(..8)?;
    if !scheme.eq_ignore_ascii_case("https://") {
        return None;
    }
    let (host, path) = url[8..].split_once('/')?;
    let host_ok = host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c));
    let path_ok = path
        .chars()
        .all(|c| c.is_ascii_graphic() && !r#"\"'`<>"#.contains(c));
    if !host_ok || !path_ok {
        return None;
    }
    let name = path.trim_end_matches('/').rsplit('/').next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    VPath::default().child(name).ok()?;
    Some(name.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub label: String,
    pub percent: u8,
}

pub enum Output {
    Line(String),
    ErrorLine(String),
    Progress(Progress),
    LowDisk,
}

pub enum RunError {
    Fs(FsError),
    Io(io::Error),
    /// Git has already explained the problem on its error output.
    Failed,
    Cancelled,
}

impl From<FsError> for RunError {
    fn from(e: FsError) -> Self {
        RunError::Fs(e)
    }
}

impl From<io::Error> for RunError {
    fn from(e: io::Error) -> Self {
        RunError::Io(e)
    }
}

/// Finds git.exe in absolute PATH folders or the usual install location.
pub fn find() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let installed = std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"Git\cmd"));
    std::env::split_paths(&path)
        .chain(installed)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("git.exe"))
        .find(|exe| exe.is_file())
}

/// Settings that win over anything a repository's own configuration says.
const SETTINGS: &[&str] = &[
    "advice.detachedHead=false",
    "checkout.workers=0",
    "color.ui=false",
    "core.askPass=",
    "core.fsmonitor=false",
    "core.hooksPath=/dev/null",
    "core.longpaths=true",
    "core.quotePath=false",
    "core.symlinks=false",
    "credential.helper=",
    "gc.auto=0",
    "http.sslBackend=schannel",
    "maintenance.auto=false",
    "pull.ff=only",
    "safe.bareRepository=explicit",
    "submodule.recurse=false",
];

/// Git with a clean environment: no system or user configuration, prompts, helpers or hooks.
fn command(git: &Path, root: &Path, folder: &Path) -> Command {
    let mut cmd = Command::new(git);
    cmd.env_clear();
    for name in [
        "PATH",
        "SystemRoot",
        "SystemDrive",
        "windir",
        "TEMP",
        "TMP",
        "HTTPS_PROXY",
        "NO_PROXY",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("GIT_ALLOW_PROTOCOL", "https")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C.UTF-8")
        // Never look for a repository above C:\.
        .env(
            "GIT_CEILING_DIRECTORIES",
            plain(root.parent().unwrap_or(root)),
        )
        .current_dir(plain(folder))
        .arg("--no-pager")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for setting in SETTINGS {
        cmd.args(["-c", setting]);
    }
    cmd
}

/// Git does not understand the `\\?\` prefix.
pub fn plain(path: &Path) -> OsString {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => rest.into(),
        None => path.into(),
    }
}

/// Runs a request in `cwd`. A clone that fails or is cancelled leaves nothing behind.
pub fn run(
    git: &Path,
    root: &Path,
    cwd: &VPath,
    request: &Request,
    job: &Job,
    emit: &mut dyn FnMut(Output),
) -> Result<(), RunError> {
    let resolve = |path: &VPath| vpath::resolve(root, path).map_err(FsError::Path);
    let clone = match request {
        Request::Other(args) => {
            let mut cmd = command(git, root, &resolve(cwd)?);
            cmd.args(args);
            return execute(cmd, root, job, emit);
        }
        Request::Clone(clone) => clone,
    };
    let target = cwd.join(&clone.folder).map_err(FsError::Path)?;
    fsops::check_new(root, &target)?;
    let (Some(parent), Some(name)) = (target.parent(), target.name()) else {
        return Err(FsError::Root.into());
    };
    if !fsops::is_folder(root, &parent) {
        return Err(FsError::NotFound.into());
    }
    let mut cmd = command(git, root, &resolve(&parent)?);
    cmd.args(["clone", "--progress", "--template="]);
    if let Some(depth) = clone.depth {
        cmd.args(["--single-branch", "--depth", &depth.to_string()]);
    }
    if let Some(branch) = &clone.branch {
        cmd.args(["--branch", branch]);
    }
    cmd.args(["--", &clone.url, name]);
    let result = execute(cmd, root, job, emit);
    if result.is_err() {
        // `check_new` proved that the folder did not exist before, so all of it is the clone's.
        match fsops::delete(root, &target, Delete::Any) {
            Ok(()) | Err(FsError::NotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    result
}

fn execute(
    mut cmd: Command,
    root: &Path,
    job: &Job,
    emit: &mut dyn FnMut(Output),
) -> Result<(), RunError> {
    let mut child = job.spawn(&mut cmd)?;
    let (send, receive) = mpsc::sync_channel(256);
    let send_errors = send.clone();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            for_each_line(stdout, |line, _| {
                let _ = send.send(Output::Line(line));
            });
        });
        scope.spawn(move || {
            for_each_line(stderr, |line, unfinished| {
                let _ = send_errors.send(match parse_progress(&line) {
                    Some(progress) => Output::Progress(progress),
                    None if unfinished => return,
                    None => Output::ErrorLine(line),
                });
            });
        });
        let mut disk_checked = None::<Instant>;
        let mut warned = false;
        for output in receive {
            if !warned && disk_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                disk_checked = Some(Instant::now());
                if free_disk_space(root).is_some_and(|free| free < LOW_DISK) {
                    warned = true;
                    emit(Output::LowDisk);
                }
            }
            emit(match output {
                Output::Line(line) => Output::Line(hide_real_path(&line, root)),
                Output::ErrorLine(line) => Output::ErrorLine(hide_real_path(&line, root)),
                other => other,
            });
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

/// Splits on `\n` and `\r`. Git ends progress updates with `\r`, reported here as unfinished lines.
pub fn for_each_line(stream: Option<impl Read>, mut each: impl FnMut(String, bool)) {
    let Some(stream) = stream else { return };
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        let Ok(chunk) = reader.fill_buf() else { return };
        if chunk.is_empty() {
            break;
        }
        let end = chunk.iter().position(|&b| b == b'\n' || b == b'\r');
        line.extend_from_slice(&chunk[..end.unwrap_or(chunk.len())]);
        let used = end.map_or(chunk.len(), |i| i + 1);
        let finished = end.map(|i| chunk[i] == b'\n');
        reader.consume(used);
        if let Some(finished) = finished
            && (finished || !line.is_empty())
        {
            each(String::from_utf8_lossy(&line).into_owned(), !finished);
            line.clear();
        }
    }
    if !line.is_empty() {
        each(String::from_utf8_lossy(&line).into_owned(), false);
    }
}

/// Understands lines such as `Receiving objects:  45% (450/1000), 1.20 MiB | 3.00 MiB/s`.
fn parse_progress(line: &str) -> Option<Progress> {
    let line = line.trim();
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (_, rest) = line.split_once(": ")?;
    let (percent, _) = rest.trim_start().split_once("% (")?;
    let percent = percent.parse().ok().filter(|&p: &u8| p <= 100)?;
    Some(Progress {
        label: line.to_owned(),
        percent,
    })
}

/// Git prints absolute paths in some messages. The user only knows them as `C:\...`.
pub fn hide_real_path(line: &str, root: &Path) -> String {
    let real = plain(root).to_string_lossy().into_owned();
    line.replace(&real, "C:")
        .replace(&real.replace('\\', "/"), "C:")
}

const LOW_DISK: u64 = 2 << 30;

pub fn free_disk_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: `wide` ends with a zero and the unused outputs may be null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Request, Refusal> {
        filter(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    fn clone(line: &str) -> CloneRequest {
        match run(line) {
            Ok(Request::Clone(c)) => c,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn clone_is_shallow_by_default() {
        let c = clone("clone https://example.com/me/repo.git");
        assert_eq!(c.url, "https://example.com/me/repo.git");
        assert_eq!(
            (c.folder.as_str(), c.branch, c.depth),
            ("repo", None, Some(1))
        );
    }

    #[test]
    fn clone_options() {
        assert_eq!(clone("clone --full-history https://e.com/r").depth, None);
        assert_eq!(clone("clone --depth 5 https://e.com/r").depth, Some(5));
        assert_eq!(clone("clone https://e.com/r --depth=7").depth, Some(7));
        for line in [
            "clone -b dev https://e.com/r",
            "clone --branch dev https://e.com/r",
            "clone --branch=dev https://e.com/r",
        ] {
            assert_eq!(clone(line).branch.as_deref(), Some("dev"), "{line}");
        }
        assert_eq!(clone(r"clone https://e.com/r a\b").folder, r"a\b");
        assert_eq!(
            clone("clone --single-branch https://e.com/x/y/").folder,
            "y"
        );
    }

    #[test]
    fn only_plain_https_urls_can_be_cloned() {
        for url in [
            "http://e.com/r",
            "git://e.com/r",
            "ssh://git@e.com/r",
            "git@e.com:me/r",
            "file:///C:/Windows",
            "C:/Windows",
            r"\\server\share",
            "../other",
            "ext::sh",
            "https::https://e.com/r",
            "https://",
            "https:///r",
            "https://user:pass@e.com/r",
            "https://user@e.com/r",
            "https://e.com",
            "https://e.com/",
            "https://e.com/..",
            "https://e.com/a\nb",
            "https://-e.com/r",
        ] {
            let got = filter(&["clone".into(), url.into()]);
            assert_eq!(got, Err(Refusal::Url), "{url}");
        }
        assert!(run("clone HTTPS://e.com/r").is_ok());
    }

    #[test]
    fn dangerous_clone_flags_are_refused() {
        for flag in [
            "--upload-pack=calc",
            "-u",
            "-c",
            "--config=core.fsmonitor=calc",
            "--template=x",
            "--recurse-submodules",
            "--separate-git-dir=x",
            "--reference=x",
            "--bare",
            "--mirror",
            "-o",
            "--",
        ] {
            assert_eq!(
                run(&format!("clone {flag} https://e.com/r")),
                Err(Refusal::Flag(flag.into())),
                "{flag}"
            );
        }
        assert!(matches!(
            run("clone https://e.com/r --depth"),
            Err(Refusal::MissingValue(_))
        ));
        assert!(matches!(
            run("clone --depth x https://e.com/r"),
            Err(Refusal::MissingValue(_))
        ));
        assert!(matches!(
            run("clone --depth 0 https://e.com/r"),
            Err(Refusal::MissingValue(_))
        ));
        assert!(matches!(
            run("clone -b --bare https://e.com/r"),
            Err(Refusal::Argument(_))
        ));
        assert!(matches!(
            run("clone https://e.com/r a b"),
            Err(Refusal::Argument(_))
        ));
        assert_eq!(run("clone"), Err(Refusal::Url));
    }

    #[test]
    fn unknown_subcommands_and_global_options_are_refused() {
        for sub in [
            "push",
            "config",
            "submodule",
            "daemon",
            "gc",
            "CLONE",
            "-c",
            "-C",
            "--exec-path=x",
            "--git-dir=x",
            "",
        ] {
            assert_eq!(run(sub), Err(Refusal::Subcommand(sub.into())), "{sub}");
        }
        assert_eq!(filter(&[]), Err(Refusal::NoSubcommand));
    }

    #[test]
    fn allowed_flags_pass_and_every_other_flag_is_refused() {
        for line in [
            "status",
            "status -s",
            "status --short --branch",
            "log",
            "log --oneline -5",
            "log -n 10 --graph --stat",
            "log --max-count=3 main",
            "log main..dev",
            "log -- src/main.rs",
            "diff",
            "diff --stat",
            "diff --cached src/main.rs",
            "diff HEAD~1 HEAD",
            r"diff -- src\a.rs",
            "branch",
            "branch -a",
            "branch new-idea",
            "branch -d old",
            "branch --show-current",
            "checkout main",
            "checkout -b feature/x",
            "checkout -- a.txt",
            "pull",
            "pull --ff-only",
        ] {
            assert!(run(line).is_ok(), "{line}: {:?}", run(line));
        }
        for (sub, flag) in [
            ("status", "--ignored=x"),
            ("log", "--output=x"),
            ("log", "-p"),
            ("log", "--ext-diff"),
            ("log", "--textconv"),
            ("log", "-1x"),
            ("log", "-"),
            ("diff", "--output=x"),
            ("diff", "--no-index"),
            ("diff", "--ext-diff"),
            ("diff", "--output"),
            ("branch", "-D"),
            ("branch", "--edit-description"),
            ("checkout", "--recurse-submodules"),
            ("checkout", "-f"),
            ("pull", "--upload-pack=calc"),
            ("pull", "--rebase"),
            ("pull", "-c"),
        ] {
            assert_eq!(
                run(&format!("{sub} {flag}")),
                Err(Refusal::Flag(flag.into())),
                "{sub} {flag}"
            );
        }
        assert!(matches!(run("log -n"), Err(Refusal::MissingValue(_))));
        assert!(matches!(run("log -n x"), Err(Refusal::MissingValue(_))));
    }

    /// Outside a repository `git diff a b` compares any two files on the real disk.
    #[test]
    fn arguments_cannot_point_outside_the_current_folder() {
        for arg in [
            "..",
            "../x",
            r"..\x",
            r"a\..\..\x",
            "a/../../x",
            "/etc/passwd",
            r"\Windows",
            "C:/Windows",
            r"C:\Windows",
            "HEAD:x",
            ":(top)x",
            "https://e.com/r",
            "a b\n",
            "",
            "$(x)",
        ] {
            for sub in ["diff", "log", "checkout"] {
                for prefix in [vec![], vec!["--".to_string()]] {
                    let mut args = vec![sub.to_string()];
                    args.extend(prefix);
                    args.push(arg.into());
                    assert_eq!(
                        filter(&args),
                        Err(Refusal::Argument(arg.into())),
                        "{args:?}"
                    );
                }
            }
        }
        assert!(matches!(run("pull origin"), Err(Refusal::Argument(_))));
        assert!(matches!(run("diff -- -x --"), Err(Refusal::Argument(_))));
    }

    #[test]
    fn diffs_never_run_external_programs() {
        for sub in ["diff", "log"] {
            let Ok(Request::Other(args)) = run(sub) else {
                panic!()
            };
            assert!(
                args.contains(&"--no-ext-diff".into()) && args.contains(&"--no-textconv".into())
            );
        }
    }

    #[test]
    fn progress_lines_are_recognised() {
        let p =
            parse_progress("Receiving objects:  45% (450/1000), 1.20 MiB | 3.00 MiB/s").unwrap();
        assert_eq!(p.percent, 45);
        let p = parse_progress("remote: Counting objects: 100% (5/5), done.").unwrap();
        assert_eq!((p.percent, p.label.starts_with("Counting")), (100, true));
        for line in [
            "Cloning into 'x'...",
            "fatal: 50% broken",
            "remote: hi",
            "a: 300% b",
        ] {
            assert_eq!(parse_progress(line), None, "{line}");
        }
    }

    #[test]
    fn carriage_returns_split_progress_from_lines() {
        let mut got = Vec::new();
        let text = "a: 1% x\ra: 2% x\r\nhello\r\n\nlast";
        for_each_line(Some(text.as_bytes()), |l, unfinished| {
            got.push((l, unfinished))
        });
        let brief: Vec<_> = got.iter().map(|(l, u)| (l.as_str(), *u)).collect();
        assert_eq!(
            brief,
            [
                ("a: 1% x", true),
                ("a: 2% x", true),
                ("", false),
                ("hello", true),
                ("", false),
                ("", false),
                ("last", false)
            ]
        );
    }

    #[test]
    fn real_paths_are_hidden_in_both_slash_styles() {
        let root = Path::new(r"\\?\C:\Users\me\PoofPC\files");
        assert_eq!(
            hide_real_path(
                r"at 'C:/Users/me/PoofPC/files/r' and C:\Users\me\PoofPC\files\r",
                root
            ),
            r"at 'C:/r' and C:\r"
        );
    }

    #[test]
    fn free_disk_space_is_reported() {
        assert!(free_disk_space(&std::env::temp_dir()).unwrap() > 0);
    }

    fn session() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("files");
        std::fs::create_dir(&root).unwrap();
        (tmp, root)
    }

    fn run_in(root: &Path, line: &str) -> (Result<(), RunError>, String) {
        let git = find().expect("these tests need Git for Windows");
        let mut text = String::new();
        let request = super::filter(&line.split(' ').map(String::from).collect::<Vec<_>>());
        let result = super::run(
            &git,
            root,
            &VPath::default(),
            &request.unwrap(),
            &Job::new().unwrap(),
            &mut |o| {
                if let Output::Line(l) | Output::ErrorLine(l) = o {
                    text += &l;
                    text += "\n";
                }
            },
        );
        (result, text)
    }

    /// The session folder sits inside a repository here, and Git must not find it.
    #[test]
    fn git_does_not_look_above_the_root() {
        let (tmp, root) = session();
        let git = find().unwrap();
        let ok = Command::new(git)
            .args(["init", "-q"])
            .current_dir(tmp.path())
            .status();
        assert!(ok.unwrap().success());
        let (result, text) = run_in(&root, "status");
        assert!(matches!(result, Err(RunError::Failed)));
        assert!(text.contains("not a git repository"), "{text}");
    }

    #[test]
    fn repository_configuration_cannot_start_programs() {
        let (_tmp, root) = session();
        let init = Command::new(find().unwrap())
            .args(["init", "-q"])
            .current_dir(plain(&root))
            .status();
        assert!(init.unwrap().success());
        let config = "[core]\n\tfsmonitor = echo x > fired; false\n\thooksPath = hooks\n\tpager = echo x > fired\n\
             [diff]\n\texternal = echo x > fired\n[diff \"d\"]\n\ttextconv = echo x > fired; cat\n";
        std::fs::write(root.join(r".git\config"), config).unwrap();
        std::fs::write(root.join(".gitattributes"), "*.txt diff=d\n").unwrap();
        std::fs::write(root.join("a.txt"), "x\n").unwrap();
        for line in ["status", "diff", "log", "branch"] {
            let _ = run_in(&root, line);
        }
        assert!(!root.join("fired").exists());
    }

    #[test]
    fn a_failed_clone_leaves_nothing_behind() {
        let (_tmp, root) = session();
        // Port 1 refuses connections, so this needs no network.
        let (result, text) = run_in(&root, "clone https://localhost:1/me/repo");
        assert!(matches!(result, Err(RunError::Failed)), "{text}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_clone_never_replaces_an_existing_folder() {
        let (_tmp, root) = session();
        std::fs::create_dir(root.join("repo")).unwrap();
        std::fs::write(root.join(r"repo\mine.txt"), "x").unwrap();
        let (result, _) = run_in(&root, "clone https://localhost:1/me/repo");
        assert!(matches!(result, Err(RunError::Fs(FsError::Exists))));
        assert!(root.join(r"repo\mine.txt").exists());
    }

    #[test]
    #[ignore = "needs the network"]
    fn network_clone_and_every_other_subcommand() {
        let (_tmp, root) = session();
        let (result, text) = run_in(&root, "clone https://github.com/octocat/Hello-World");
        assert!(result.is_ok(), "{text}");
        assert!(!text.contains("Users"), "{text}");
        assert!(root.join(r"Hello-World\README").exists());
        let repo = root.join("Hello-World");
        std::fs::write(repo.join("README"), "changed\n").unwrap();
        for (line, want) in [
            ("status -s", "M README"),
            ("diff", "+changed"),
            ("checkout -- README", ""),
            ("log --oneline -1", "Merge pull request"),
            ("checkout -b idea", "idea"),
            ("branch", "* idea"),
            ("checkout master", ""),
            ("branch -d idea", "Deleted"),
            ("pull", "up to date"),
        ] {
            let request = filter(&line.split(' ').map(String::from).collect::<Vec<_>>()).unwrap();
            let mut text = String::new();
            let cwd = VPath::default().child("Hello-World").unwrap();
            let job = Job::new().unwrap();
            let result = super::run(&find().unwrap(), &root, &cwd, &request, &job, &mut |o| {
                if let Output::Line(l) | Output::ErrorLine(l) = o {
                    text += &l;
                }
            });
            assert!(result.is_ok() && text.contains(want), "{line}: {text}");
        }
    }

    #[test]
    #[ignore = "needs the network"]
    fn network_cancelled_clone_leaves_nothing_behind() {
        let (_tmp, root) = session();
        let request =
            filter(&["clone".into(), "https://github.com/rust-lang/rust".into()]).unwrap();
        let job = Job::new().unwrap();
        let mut seen = false;
        let start = Instant::now();
        let mut cancelled_at = None;
        let result = super::run(
            &find().unwrap(),
            &root,
            &VPath::default(),
            &request,
            &job,
            &mut |o| {
                if let Output::Progress(p) = o
                    && p.label.starts_with("Receiving")
                    && p.percent >= 5
                    && !seen
                {
                    seen = true;
                    assert!(root.join("rust").exists());
                    cancelled_at = Some(Instant::now());
                    job.cancel();
                }
            },
        );
        assert!(matches!(result, Err(RunError::Cancelled)));
        assert!(!root.join("rust").exists());
        println!(
            "started {:?}, stopped and deleted in {:?}",
            start.elapsed(),
            cancelled_at.unwrap().elapsed()
        );
    }

    #[test]
    #[ignore = "needs the network"]
    fn network_private_or_missing_repositories_fail_without_a_prompt() {
        let (_tmp, root) = session();
        let start = Instant::now();
        let (result, text) = run_in(
            &root,
            "clone https://github.com/octocat/this-does-not-exist-42",
        );
        assert!(matches!(result, Err(RunError::Failed)), "{text}");
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    #[ignore = "needs the network and about 1 GB of disk space"]
    fn network_large_repository_clones_completely_and_can_be_deleted() {
        let (_tmp, root) = session();
        let start = Instant::now();
        let (result, text) = run_in(&root, "clone https://github.com/rust-lang/rust");
        assert!(result.is_ok(), "{text}");
        let cloned = start.elapsed();
        assert!(root.join(r"rust\library\std\src\lib.rs").exists());
        let start = Instant::now();
        fsops::delete(&root, &VPath::default().child("rust").unwrap(), Delete::Any).unwrap();
        println!("cloned in {cloned:?}, deleted in {:?}", start.elapsed());
        assert!(!root.join("rust").exists());
    }
}
