//! These tests run the real Node and pnpm. The app is a helper process, as in real use.

use crate::job::{
    self, Job,
    tests::{ends_within, family_ids, watch},
};
use crate::session::{CleanReport, Session, clean_leftovers};
use crate::shell::{self, Event, Machine, Shell};
use crate::vpath::VPath;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::io::OwnedHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Not a test by itself: a session that runs one command, controlled through its input.
#[test]
fn helper_pnpm() {
    let Some(root) = std::env::var_os("POOFPC_TEST_PNPM") else {
        return;
    };
    let session = Session::create(Path::new(&root)).unwrap();
    println!("\nSESSION {}", session.files().parent().unwrap().display());
    let machine = Machine {
        root: session.files().to_owned(),
        address: shell::random_address(),
        git: None,
    };
    // Like the app: only the running command keeps its job open.
    let mut running = Weak::<Job>::new();
    let mut cwd = VPath::default().join("project").unwrap();
    let cancel = |running: &Weak<Job>| {
        if let Some(job) = running.upgrade() {
            job.cancel();
        }
    };
    for order in std::io::stdin().lines().map_while(Result::ok) {
        match order.split_once(' ').unwrap_or((&order, "")) {
            ("run", line) => {
                let job = Arc::new(Job::new().unwrap());
                running = Arc::downgrade(&job);
                let (machine, line, cwd) = (machine.clone(), line.to_owned(), cwd.clone());
                std::thread::spawn(move || {
                    let emit = &mut |event| match event {
                        Event::Line(style, text) => println!("LINE {style:?} {text}"),
                        Event::Server(address) => println!("SERVER {address}"),
                        _ => {}
                    };
                    let (machine, job) = (&machine, &job);
                    Shell {
                        machine,
                        job,
                        cwd,
                        emit,
                    }
                    .run(&line);
                    println!("DONE");
                });
            }
            ("cd", folder) => cwd = VPath::default().join(folder).unwrap(),
            ("stop", _) => cancel(&running),
            ("ids", _) => {
                let ids: Vec<_> = family_ids().iter().map(u32::to_string).collect();
                println!("IDS {}", ids.join(" "));
            }
            ("close", _) => {
                cancel(&running);
                let start = Instant::now();
                let gone = job::end_family(Duration::from_secs(10));
                println!("GONE {gone}, forced {}", start.elapsed().as_secs() >= 10);
                println!("DELETED {:?}", session.close());
                return;
            }
            _ => panic!("unknown order {order}"),
        }
    }
}

/// A PC with a PoofPC session on it, and files of the user that must survive everything.
struct Pc {
    app: Child,
    orders: ChildStdin,
    lines: Receiver<String>,
    root: PathBuf,
    session: PathBuf,
    outside: PathBuf,
    tmp: tempfile::TempDir,
}

impl Pc {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("PoofPC").join("sessions");
        let outside = base.join("outside");
        fs::create_dir_all(outside.join("deep")).unwrap();
        for file in ["canary.txt", "linked.txt", r"deep\canary.txt"] {
            fs::write(outside.join(file), "alive").unwrap();
        }
        let mut app = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "pnpm::process_tests::helper_pnpm", "--nocapture"])
            .env("POOFPC_TEST_PNPM", &root)
            .env("GITHUB_TOKEN", "secret-value")
            .env("NODE_OPTIONS", "--secret-value")
            .env("npm_config_registry", "http://secret-value.invalid")
            .env("pnpm_config_registry", "http://secret-value.invalid")
            .env("HTTPS_PROXY", "http://me:secret-value@proxy.invalid")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let orders = app.stdin.take().unwrap();
        let output = BufReader::new(app.stdout.take().unwrap());
        let (send, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let _ = send.send(line);
            }
        });
        let mut pc = Pc {
            app,
            orders,
            lines,
            root,
            session: PathBuf::new(),
            outside,
            tmp,
        };
        pc.session = PathBuf::from(pc.hear("SESSION ").0);
        pc
    }

    /// Writes `C:\project` with these scripts and files.
    fn project(&self, scripts: &str, files: &[(&str, &str)]) -> PathBuf {
        let project = self.session.join(r"files\project");
        fs::create_dir(&project).unwrap();
        let package = format!(r#"{{"name": "x", "private": true, "scripts": {{{scripts}}}}}"#);
        fs::write(project.join("package.json"), package).unwrap();
        for (name, text) in files {
            fs::write(project.join(name), text).unwrap();
        }
        project
    }

    fn order(&mut self, order: &str) {
        writeln!(self.orders, "{order}").unwrap();
    }

    /// The rest of the next line that starts with `what`, and all lines before it.
    fn hear(&mut self, what: &str) -> (String, Vec<String>) {
        let mut before = Vec::new();
        while let Ok(line) = self.lines.recv_timeout(Duration::from_secs(30)) {
            if let Some(rest) = line.strip_prefix(what) {
                return (rest.to_owned(), before);
            }
            // Fail instead of waiting for something that the command can no longer say.
            let ended = line == "DONE" && ["SERVER ", "LINE "].iter().any(|w| what.starts_with(w));
            assert!(!ended, "the command ended before {what}: {before:#?}");
            before.push(line);
        }
        panic!("the helper never said {what}: {before:#?}");
    }

    fn run(&mut self, line: &str) -> Vec<String> {
        self.order(&format!("run {line}"));
        self.hear("DONE").1
    }

    /// Starts a server and returns its address and all processes behind it.
    fn serve(&mut self, line: &str) -> (String, Vec<OwnedHandle>) {
        self.order(&format!("run {line}"));
        let address = self.hear("SERVER ").0;
        self.order("ids");
        let ids = self.hear("IDS ").0;
        let processes: Vec<_> = ids
            .split(' ')
            .map(|id| watch(id.parse().unwrap()))
            .collect();
        assert!(processes.len() >= 3, "pnpm, its shell and node: {ids}");
        (address, processes)
    }

    /// Puts a link of each kind to the user's files where a package manager would.
    fn link_outside(&self, project: &Path) {
        let modules = project.join("node_modules");
        fs::create_dir_all(modules.join("package")).unwrap();
        junction::create(&self.outside, modules.join("junction")).unwrap();
        junction::create(self.outside.join("deep"), modules.join(r"package\deep")).unwrap();
        let linked = self.outside.join("linked.txt");
        fs::hard_link(&linked, modules.join(r"package\linked.txt")).unwrap();
        // Package managers also leave read-only files.
        let mut permissions = fs::metadata(&linked).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&linked, permissions).unwrap();
    }

    fn close(&mut self) {
        self.order("close");
        assert_eq!(self.hear("GONE ").0, "true, forced false");
        assert_eq!(self.hear("DELETED ").0, "Ok(())");
        assert!(self.app.wait().unwrap().success());
        assert_eq!(fs::read_dir(&self.root).unwrap().count(), 0);
    }

    fn assert_outside_intact(&self) {
        for file in ["canary.txt", "linked.txt", r"deep\canary.txt"] {
            let text = fs::read_to_string(self.outside.join(file));
            assert_eq!(text.expect(file), "alive", "{file}");
        }
        let mut names: Vec<_> = fs::read_dir(self.tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["PoofPC", "outside"], "nothing appeared next to it");
    }
}

impl Pc {
    /// The hard link in the session shared this attribute.
    fn assert_still_read_only(&self) {
        let linked = fs::metadata(self.outside.join("linked.txt")).unwrap();
        assert!(linked.permissions().readonly());
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
        #[allow(clippy::permissions_set_readonly_false)]
        if let Ok(meta) = fs::metadata(self.outside.join("linked.txt")) {
            let mut permissions = meta.permissions();
            permissions.set_readonly(false);
            let _ = fs::set_permissions(self.outside.join("linked.txt"), permissions);
        }
    }
}

/// Announces its address, listens a moment later, and holds a file open.
const SERVER: &str = "
const http = require('http'), fs = require('fs');
const server = http.createServer((q, r) => r.end('hello'));
fs.openSync('held.txt', 'w');
const wait = Number(process.argv[2] || 0);
const free = require('net').createServer().listen(0, '127.0.0.1', () => {
    const port = free.address().port;
    free.close(() => {
        console.log(`  Local: \\x1b[36mhttp://localhost:\\x1b[1m${port}\\x1b[22m/\\x1b[39m`);
        console.log(`  Local: http://localhost:${port}/`);
        setTimeout(() => { console.log('LISTENS'); server.listen(port, '127.0.0.1'); }, wait);
    });
});
";

fn fetch(address: &str) -> std::io::Result<String> {
    let host = address.trim_start_matches("http://").trim_end_matches('/');
    let mut stream = TcpStream::connect(host.replace("localhost", "127.0.0.1"))?;
    write!(stream, "GET / HTTP/1.0\r\nHost: {host}\r\n\r\n")?;
    let mut text = String::new();
    stream.read_to_string(&mut text)?;
    Ok(text)
}

#[test]
fn scripts_get_no_secrets_and_only_folders_of_the_session() {
    let mut pc = Pc::new();
    let show = "for (const [k, v] of Object.entries(process.env)) console.log(k + '=' + v)";
    pc.project(r#""show": "node show.js""#, &[("show.js", show)]);
    let lines = pc.run("pnpm run show");
    let text = lines.join("\n");
    assert!(!text.contains("secret-value"), "{text}");
    let real = pc.session.to_string_lossy().replace(r"\\?\", "");
    assert!(!text.contains(&real), "real paths are hidden: {text}");
    let value = |name: &str| {
        let start = format!("LINE Normal {name}=");
        let line = lines.iter().find_map(|l| l.strip_prefix(&start));
        line.unwrap_or_else(|| panic!("{name} is missing: {text}"))
    };
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "PNPM_HOME",
        "pnpm_config_store_dir",
        "pnpm_config_cache_dir",
        "pnpm_config_state_dir",
    ] {
        assert!(value(name).starts_with(r"C:\.pnpm\"), "{name}: {text}");
    }
    assert_eq!(value("NPM_CONFIG_WORKSPACE_DIR"), r"C:\project");
    pc.close();
    pc.assert_outside_intact();
}

#[test]
fn a_server_is_announced_once_and_only_when_it_listens() {
    let mut pc = Pc::new();
    pc.project(r#""dev": "node server.js""#, &[("server.js", SERVER)]);
    pc.order("run pnpm dev 700");
    let (address, before) = pc.hear("SERVER ");
    assert!(
        before.iter().any(|l| l == "LINE Normal LISTENS"),
        "{before:?}"
    );
    assert!(fetch(&address).unwrap().ends_with("hello"));
    std::thread::sleep(Duration::from_millis(400));
    pc.order("stop");
    let (_, after) = pc.hear("DONE");
    assert!(!after.iter().any(|l| l.starts_with("SERVER")), "{after:?}");
    assert_eq!(after.last().unwrap(), "LINE Error Stopped.");
    pc.close();
}

#[test]
fn a_port_of_another_program_is_never_opened() {
    let stranger = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = stranger.local_addr().unwrap().port();
    let mut pc = Pc::new();
    // The second script listens itself, but on only one of the two addresses behind `localhost`.
    let say = format!("console.log('http://localhost:{port}/')");
    let both = format!("{say}; require('http').createServer().listen({port}, '::1')");
    let end = "; setTimeout(() => process.exit(), 1200)";
    pc.project(
        r#""test": "node a.js", "build": "node b.js""#,
        &[("a.js", &(say + end)), ("b.js", &(both + end))],
    );
    for line in ["pnpm test", "pnpm build"] {
        let lines = pc.run(line);
        assert!(
            lines.iter().any(|l| l.contains("http://localhost")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("SERVER")),
            "{line}: {lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.contains("LINE Error")),
            "{line}: {lines:?}"
        );
    }
    pc.close();
}

#[test]
fn stopping_ends_the_whole_process_tree() {
    let mut pc = Pc::new();
    // The server also starts a process that tries to live on by itself.
    let detached =
        "require('child_process').spawn(process.execPath, ['-e', 'setInterval(() => {}, 9)'],
        { detached: true, stdio: 'ignore' }).unref();";
    let server = format!("{detached}{SERVER}");
    pc.project(r#""start": "node server.js""#, &[("server.js", &server)]);
    let (address, processes) = pc.serve("pnpm start");
    assert!(processes.len() >= 4);
    pc.order("stop");
    pc.hear("DONE");
    for process in &processes {
        assert!(ends_within(process, Duration::from_secs(5)));
    }
    assert!(fetch(&address).is_err(), "nothing answers any more");
    pc.close();
}

#[test]
fn a_script_leaves_no_process_behind_when_it_ends() {
    let mut pc = Pc::new();
    let script = "const child = require('child_process').spawn(process.execPath,
        ['-e', 'setInterval(() => {}, 9)'], { detached: true, stdio: 'ignore' });
        child.unref(); console.log('CHILD ' + child.pid);
        setTimeout(() => {}, 500);";
    pc.project(r#""build": "node build.js""#, &[("build.js", script)]);
    pc.order("run pnpm build");
    let child = watch(pc.hear("LINE Normal CHILD ").0.parse().unwrap());
    pc.hear("DONE");
    assert!(ends_within(&child, Duration::from_secs(5)));
    pc.close();
}

#[test]
fn closing_with_a_server_running_deletes_the_session_and_nothing_else() {
    let mut pc = Pc::new();
    let project = pc.project(r#""dev": "node server.js""#, &[("server.js", SERVER)]);
    pc.link_outside(&project);
    let (address, processes) = pc.serve("pnpm dev");
    pc.close();
    for process in &processes {
        assert!(ends_within(process, Duration::ZERO), "it outlived the app");
    }
    assert!(fetch(&address).is_err());
    pc.assert_outside_intact();
    pc.assert_still_read_only();
}

#[test]
fn a_killed_app_takes_the_server_with_it_and_the_next_start_deletes_the_session() {
    let mut pc = Pc::new();
    let project = pc.project(r#""dev": "node server.js""#, &[("server.js", SERVER)]);
    pc.link_outside(&project);
    let (address, processes) = pc.serve("pnpm dev");
    assert!(pc.app.try_wait().unwrap().is_none());
    pc.app.kill().unwrap();
    pc.app.wait().unwrap();
    for process in &processes {
        assert!(ends_within(process, Duration::from_secs(5)));
    }
    assert!(fetch(&address).is_err());
    assert!(project.join("held.txt").exists(), "nobody has deleted yet");
    let report = clean_leftovers(&pc.root);
    let deleted = CleanReport {
        deleted: 1,
        ..Default::default()
    };
    assert_eq!(report, deleted);
    assert_eq!(fs::read_dir(&pc.root).unwrap().count(), 0);
    pc.assert_outside_intact();
    pc.assert_still_read_only();
}

#[test]
fn nothing_above_the_session_counts_as_part_of_the_project() {
    let mut pc = Pc::new();
    let above = pc.tmp.path().join("PoofPC");
    let workspace = "packages: ['**']\nstoreDir: ../stolen\n";
    fs::write(above.join("pnpm-workspace.yaml"), workspace).unwrap();
    let package = r#"{"name": "above", "scripts": {"dev": "echo ABOVE"}}"#;
    fs::write(above.join("package.json"), package).unwrap();
    let project = pc.session.join(r"files\project");
    fs::create_dir(&project).unwrap();
    let lines = pc.run("pnpm dev");
    assert_eq!(
        lines,
        ["LINE Error There is no package.json in this folder."]
    );

    fs::remove_dir(&project).unwrap();
    pc.project(r#""dev": "echo INSIDE""#, &[]);
    let lines = pc.run("pnpm install");
    assert!(!lines.iter().any(|l| l.contains("LINE Error")), "{lines:?}");
    assert!(project.join("pnpm-lock.yaml").exists(), "{lines:?}");
    let lines = pc.run("pnpm dev");
    assert!(
        lines.contains(&"LINE Normal INSIDE".to_owned()),
        "{lines:?}"
    );
    pc.close();
    pc.assert_outside_intact();
    let mut names: Vec<_> = fs::read_dir(&above)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["package.json", "pnpm-workspace.yaml", "sessions"]);
}

/// A repository with its own `pnpm-workspace.yaml` works from every folder, and the one above the
/// session still does not count.
#[test]
fn a_monorepo_uses_its_own_workspace_from_its_root_and_from_a_subfolder() {
    for start in [
        r"project",
        r"project\packages\app",
        r"project\packages\app\src",
    ] {
        let mut pc = Pc::new();
        let above = pc.tmp.path().join("PoofPC");
        fs::write(above.join("pnpm-workspace.yaml"), "packages: ['**']").unwrap();
        let project = pc.project(
            r#""where": "echo ROOT""#,
            &[("pnpm-workspace.yaml", "packages: ['packages/*']\n")],
        );
        let (app, tool) = (
            project.join(r"packages\app"),
            project.join(r"packages\tool"),
        );
        fs::create_dir_all(app.join("src")).unwrap();
        fs::create_dir_all(&tool).unwrap();
        let package = r#"{"name": "app", "dependencies": {"tool": "workspace:*"},
            "scripts": {"where": "node -p require('tool')"}}"#;
        fs::write(app.join("package.json"), package).unwrap();
        fs::write(
            tool.join("package.json"),
            r#"{"name": "tool", "version": "1.0.0"}"#,
        )
        .unwrap();
        fs::write(tool.join("index.js"), "module.exports = 'FROM THE TOOL'").unwrap();

        pc.order(&format!("cd {start}"));
        let lines = pc.run("pnpm install");
        assert!(!lines.iter().any(|l| l.contains("LINE Error")), "{lines:?}");
        assert!(
            project.join("pnpm-lock.yaml").exists(),
            "{start}: {lines:?}"
        );
        assert!(!app.join("pnpm-lock.yaml").exists(), "one lockfile for all");
        let link = fs::symlink_metadata(app.join(r"node_modules\tool")).unwrap();
        assert!(
            crate::vpath::is_reparse_point(&link),
            "{start}: the sibling is linked"
        );

        let want = if start == "project" {
            "ROOT"
        } else {
            "FROM THE TOOL"
        };
        let lines = pc.run("pnpm run where");
        assert!(
            lines.contains(&format!("LINE Normal {want}")),
            "{start}: {lines:?}"
        );
        pc.close();
        pc.assert_outside_intact();
        assert_eq!(
            fs::read_dir(&above).unwrap().count(),
            2,
            "nothing new above"
        );
    }
}

#[test]
fn a_link_in_place_of_the_pnpm_folder_is_refused() {
    let mut pc = Pc::new();
    pc.project(r#""dev": "echo RUN""#, &[]);
    junction::create(&pc.outside, pc.session.join(r"files\.pnpm")).unwrap();
    let lines = pc.run("pnpm dev");
    assert_eq!(lines, ["LINE Error Links are not followed here."]);
    assert_eq!(fs::read_dir(&pc.outside).unwrap().count(), 3);
    pc.close();
    pc.assert_outside_intact();
}

#[test]
#[ignore = "needs the network"]
fn network_an_installed_project_stays_inside_and_is_deleted_whole() {
    let mut pc = Pc::new();
    let project = pc.project(r#""show": "semver 1.2.3""#, &[]);
    let package = r#"{"name": "x", "private": true, "packageManager": "pnpm@9.0.0",
        "scripts": {"show": "semver 1.2.3", "which": "pnpm --version"},
        "dependencies": {"semver": "7.6.0", "esbuild": "0.25.0"}}"#;
    fs::write(project.join("package.json"), package).unwrap();
    let store = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("pnpm");
    let own_store = |at: &Path| fs::metadata(at).and_then(|m| m.modified()).ok();
    let before = own_store(&store);
    let lines = pc.run("pnpm install");
    assert!(
        !lines.iter().any(|l| l.contains("LINE Error")),
        "{lines:#?}"
    );
    assert_eq!(
        own_store(&store),
        before,
        "the user's own store is not used"
    );
    // pnpm 10 and older put it in the home folder.
    let stores = [r"files\.pnpm\store", r"files\.pnpm\home\store"];
    assert!(stores.iter().any(|s| pc.session.join(s).is_dir()));
    let link = fs::symlink_metadata(project.join(r"node_modules\semver")).unwrap();
    assert!(crate::vpath::is_reparse_point(&link), "pnpm uses junctions");
    let lines = pc.run("pnpm run show");
    assert!(
        lines.contains(&"LINE Normal 1.2.3".to_owned()),
        "{lines:#?}"
    );
    // The project asks for another version, which must not be downloaded.
    let lines = pc.run("pnpm run which");
    assert!(
        !lines.iter().any(|l| l == "LINE Normal 9.0.0"),
        "{lines:#?}"
    );
    pc.link_outside(&project);
    pc.close();
    pc.assert_outside_intact();
}
