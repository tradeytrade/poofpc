use super::*;
use crate::network::tests::website;
use crate::processes::{Kind, Process, SYSTEM_ID};
use std::fs;
use std::time::Duration;

struct Pc {
    _tmp: tempfile::TempDir,
    machine: Machine,
    cwd: VPath,
    env: Env,
    asked: Vec<Request>,
    /// What to answer when `more` waits.
    keys: Vec<More>,
}

fn pc() -> Pc {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("files");
    fs::create_dir(&root).unwrap();
    Pc {
        machine: Machine::new(root, None),
        _tmp: tmp,
        cwd: VPath::default(),
        env: Env::default(),
        asked: Vec::new(),
        keys: Vec::new(),
    }
}

impl Pc {
    /// Runs a command and returns its visible output. Errors are marked with "!".
    fn run(&mut self, line: &str) -> String {
        self.run_in(&Job::new().unwrap(), line)
    }

    fn run_in(&mut self, job: &Job, line: &str) -> String {
        let mut out = Vec::new();
        let mut cwd = None;
        let (mut variables, asked) = (Vec::new(), &mut self.asked);
        let keys = &mut self.keys;
        let mut emit = |e| match e {
            Event::Line(Style::Error, l) => out.push(format!("!{l}")),
            Event::Line(_, l) => out.push(l),
            Event::Folder(f) => cwd = Some(f),
            Event::Variable(name, value) => variables.push((name, value)),
            Event::Ask(request) => asked.push(request),
            Event::More(left, reply) => {
                out.push(format!("--{left}--"));
                let _ = reply.send(keys.remove(0));
            }
            Event::Progress(_) => {}
            other => out.push(format!("{other:?}")),
        };
        let (cwd_now, env) = (self.cwd.clone(), self.env.clone());
        Shell::new(&self.machine, job, cwd_now, env, &mut emit).run(line);
        self.cwd = cwd.unwrap_or(self.cwd.clone());
        for (name, value) in variables {
            match value {
                Some(value) => self.env.variables.insert(name, value),
                None => self.env.variables.remove(&name),
            };
        }
        out.join("\n")
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.machine.root.join(path)).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.machine.root.join(path), text).unwrap();
    }

    fn names(&self) -> Vec<String> {
        let items = fs::read_dir(&self.machine.root).unwrap();
        let mut names: Vec<_> = items
            .map(|i| i.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn a_working_session() {
    let mut pc = pc();
    assert_eq!(pc.run(r#"mkdir docs "my files""#), "");
    assert_eq!(pc.run("cd docs"), "");
    assert_eq!(pc.cwd.to_string(), r"C:\docs");
    assert_eq!(pc.run("echo hello  world > a.txt"), "");
    assert_eq!(pc.run("echo again >> a.txt"), "");
    assert_eq!(pc.run("type a.txt"), "hello  world\nagain");
    assert_eq!(pc.run(r#"copy a.txt "\my files""#), "");
    assert_eq!(pc.read(r"my files\a.txt"), "hello  world\r\nagain\r\n");
    assert_eq!(pc.run("ren a.txt b.txt"), "");
    assert_eq!(pc.run(r"move b.txt \c.txt"), "");
    assert_eq!(pc.run("cd.."), "");
    let dir = pc.run("dir");
    assert!(
        dir.contains("<DIR>  docs") && dir.contains("c.txt"),
        "{dir}"
    );
    assert!(dir.ends_with("Files: 1   Folders: 2   21 B"), "{dir}");
    assert_eq!(
        pc.run("tree"),
        "C:\\\n├── docs\n├── my files\n│   └── a.txt\n└── c.txt"
    );
    assert_eq!(pc.run("del c.txt"), "");
    assert!(pc.run("type c.txt").starts_with('!'));
}

#[test]
fn rmdir_needs_a_flag_for_full_folders_and_never_deletes_the_root() {
    let mut pc = pc();
    pc.run(r"mkdir a\b");
    assert!(pc.run("rmdir a").starts_with("!a: The folder is not empty"));
    assert!(pc.run(r"rmdir /s \").starts_with('!'));
    assert!(pc.run("rmdir /s .").starts_with('!'));
    assert!(pc.run("del .").starts_with('!'));
    pc.run("echo x > f.txt");
    assert!(pc.run("rmdir /s f.txt").starts_with('!'));
    assert_eq!(pc.read("f.txt"), "x\r\n");
    assert_eq!(pc.run("rmdir /S /q a"), "");
    assert!(!pc.machine.root.join("a").exists());
    assert!(pc.machine.root.is_dir());
}

#[test]
fn deleting_the_current_folder_moves_up_to_one_that_exists() {
    let mut pc = pc();
    pc.run(r"mkdir a\b\c");
    pc.run(r"cd a\b\c");
    assert_eq!(pc.run(r"rmdir /s \a\b"), "");
    assert_eq!(pc.cwd.to_string(), r"C:\a");
}

#[test]
fn commands_cannot_leave_the_session() {
    let mut pc = pc();
    for line in [
        "cd ..",
        r"type ..\marker",
        r"dir D:\",
        r"copy \\server\x y",
        "echo x > nul",
        "echo x > a.txt:b",
        r"mkdir C:\..\x",
        r"ren nothing ..\x",
    ] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
    assert_eq!(pc.cwd, VPath::default());
    assert_eq!(fs::read_dir(&pc.machine.root).unwrap().count(), 0);
}

#[test]
fn mistakes_are_explained() {
    let mut pc = pc();
    assert!(pc.run("format c:").contains("unknown command"));
    assert!(pc.run("git push").contains("not available"));
    assert!(pc.run("git status").contains("not installed"));
    assert!(pc.run("cd nowhere").contains("does not exist"));
}

#[test]
fn ipconfig_shows_the_session_address_and_says_it_is_simulated() {
    let mut pc = pc();
    let text = pc.run("ipconfig");
    assert!(text.contains(&pc.machine.address.to_string()) && text.contains("simulated"));
    assert!(pc.machine.address.is_private());
}

#[test]
fn help_lists_every_command_and_every_command_exists() {
    let mut pc = pc();
    let list = pc.run("help");
    for command in help::COMMANDS {
        let name = command.names[0];
        assert!(list.contains(&format!("  {name} ")), "{name}");
        assert!(!pc.run(name).contains("unknown command"), "{name}");
    }
}

#[test]
fn completion_offers_commands_folders_and_quoted_names() {
    let mut pc = pc();
    pc.run(r#"mkdir docs "my files" docs\deep"#);
    pc.run("echo x > data.txt");
    let c = |line| completions(&pc.machine.root, &VPath::default(), line);
    assert_eq!(c("mk"), ["mkdir "]);
    assert_eq!(c("type D"), ["type docs", "type data.txt"]);
    assert_eq!(c("cd d"), ["cd docs"]);
    assert_eq!(c("cd my"), [r#"cd "my files""#]);
    assert_eq!(c(r#"cd "my f"#), [r#"cd "my files""#]);
    assert_eq!(c(r"cd docs\"), [r"cd docs\deep"]);
    assert_eq!(c("echo x > da"), ["echo x > data.txt"]);
    assert!(c(r"cd ..\").is_empty());
    assert_eq!(c("dir | so"), ["dir | sort "]);
    assert_eq!(c("dir && cd d"), ["dir && cd docs"]);
}

#[test]
fn sizes_are_readable() {
    assert_eq!(size(512), "512 B");
    assert_eq!(size(1536), "1.5 KB");
    assert_eq!(size(20 << 20), "20.0 MB");
}

#[test]
fn text_flows_through_pipes_and_into_files() {
    let mut pc = pc();
    pc.write("n.txt", "pera\nManzana\nñora\npera\n");
    assert_eq!(pc.run("type n.txt | sort"), "Manzana\npera\npera\nñora");
    assert_eq!(pc.run("type n.txt | sort /u | wc -l"), "3");
    assert_eq!(pc.run("cat n.txt | grep -i ÑORA"), "ñora");
    assert_eq!(pc.run("type n.txt | head -n 3 | tail -n 1"), "ñora");
    assert_eq!(pc.run("type n.txt | find \"era\" > out.txt"), "");
    assert_eq!(pc.read("out.txt"), "pera\r\npera\r\n");
    assert_eq!(pc.run("echo more | sort >> out.txt"), "");
    assert_eq!(pc.read("out.txt"), "pera\r\npera\r\nmore\r\n");
    assert_eq!(pc.run("dir > list.txt"), "");
    assert!(pc.read("list.txt").contains("n.txt"));
    // An operator in quotes is only text.
    assert_eq!(pc.run(r#"echo "a | b && c > d""#), r#""a | b && c > d""#);
}

#[test]
fn a_mistake_in_a_pipe_stops_it_and_is_never_piped() {
    let mut pc = pc();
    pc.write("keep.txt", "keep");
    let text = pc.run("type missing.txt | sort > keep.txt");
    assert!(
        text.starts_with('!') && text.contains("does not exist"),
        "{text}"
    );
    assert_eq!(pc.read("keep.txt"), "keep");
    assert!(
        pc.run("type keep.txt | dir")
            .contains("does not read from a pipe")
    );
    assert!(pc.run("sort").starts_with("!Usage: sort"));
    for line in [
        "|",
        "dir |",
        "| sort",
        "dir && ",
        "dir || sort",
        "dir & dir",
        "dir > a > b",
        "sort < a",
    ] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
    assert_eq!(pc.names(), ["keep.txt"]);
}

#[test]
fn programs_and_windows_do_not_work_in_pipes() {
    let mut pc = pc();
    for line in [
        "git status | sort",
        "pnpm install | sort",
        "echo x | git status",
        "echo x | pnpm dev",
        "pnpm dev > a.txt",
        "restart | sort",
        "shutdown > a.txt",
        "echo x | notepad",
        "start . | sort",
        "exit | sort",
    ] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
    assert!(pc.asked.is_empty() && pc.names().is_empty());
}

#[test]
fn the_second_command_only_runs_if_the_first_worked() {
    let mut pc = pc();
    assert_eq!(
        pc.run("mkdir a && cd a && echo hi > x.txt && type x.txt"),
        "hi"
    );
    assert_eq!(pc.cwd.to_string(), r"C:\a");
    assert!(pc.run("cd nowhere && echo no").starts_with("!"));
    assert!(!pc.run("cd nowhere && echo no").contains("no\n"));
    // A search without results counts as a failure, without a message.
    assert_eq!(pc.run("find \"zzz\" x.txt && echo found"), "");
    assert_eq!(pc.run("find \"hi\" x.txt && echo found"), "hi\nfound");
}

#[test]
fn a_pipe_cannot_grow_without_limit() {
    let mut pc = pc();
    pc.write("big.txt", &"0123456789\n".repeat(1 << 20));
    let files = ["big.txt"; 3].join(" ");
    let text = pc.run(&format!("type {files} > out.txt"));
    assert!(text.contains("limit is 16 MB"), "{text}");
    let text = pc.run(&format!("type {files} | wc -l"));
    assert!(text.contains("limit is 16 MB"), "{text}");
    assert_eq!(pc.names(), ["big.txt"]);
    pc.write("huge.txt", &"0123456789\n".repeat(2 << 20));
    for line in [
        "sort huge.txt",
        "wc huge.txt",
        "grep x huge.txt",
        "more huge.txt",
    ] {
        assert!(pc.run(line).contains("too large"), "{line}");
    }
    assert_eq!(pc.run("head -n 1 huge.txt"), "0123456789");
    assert_eq!(pc.run("tail -n 1 huge.txt"), "0123456789");
}

#[test]
fn wildcards_choose_files_but_never_links_or_folders_to_delete() {
    let mut pc = pc();
    let outside = pc._tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("canary.txt"), "alive").unwrap();
    junction::create(&outside, pc.machine.root.join("jump.txt")).unwrap();
    pc.run("mkdir dir.txt to");
    for name in ["a.txt", "b.TXT", "c.md"] {
        pc.write(name, name);
    }
    assert_eq!(pc.run("copy *.txt to"), "");
    assert_eq!(fs::read_dir(pc.machine.root.join("to")).unwrap().count(), 2);
    assert!(pc.run("copy *.txt new").contains("not a folder"));
    assert!(pc.run("del *.zip").contains("nothing fits"));
    assert!(pc.run(r"del jump.txt\*").starts_with('!'));
    assert!(pc.run(r"del ..\*").starts_with('!'));
    assert_eq!(pc.run("del *.txt"), "");
    assert_eq!(pc.names(), ["c.md", "dir.txt", "jump.txt", "to"]);
    assert_eq!(pc.run("del *"), "");
    assert_eq!(pc.names(), ["dir.txt", "jump.txt", "to"]);
    assert_eq!(fs::read(outside.join("canary.txt")).unwrap(), b"alive");
    // Folders are always named one by one.
    assert!(pc.run("rmdir /s *").starts_with('!'));
    assert_eq!(pc.names(), ["dir.txt", "jump.txt", "to"]);
}

#[test]
fn searching_text() {
    let mut pc = pc();
    pc.run(r"mkdir src\deep");
    pc.write("a.txt", "One\ntwo\nThree one\n");
    pc.write(r"src\x.js", "todo: one\n");
    pc.write(r"src\deep\y.js", "nothing\nTODO two\n");
    pc.write(r"src\bin.dat", "todo\0");
    assert_eq!(pc.run("find \"one\" a.txt"), "Three one");
    assert_eq!(pc.run("find /i /n \"one\" a.txt"), "1:One\n3:Three one");
    assert_eq!(pc.run("find /c /v \"two\" a.txt"), "2");
    assert_eq!(pc.run("findstr -in \"^t.o$\" a.txt"), "2:two");
    assert!(pc.run("grep ( a.txt").contains("not a valid expression"));
    let found = pc.run("grep -r -i -n todo src");
    assert_eq!(
        found,
        "C:\\src\\x.js:1:todo: one\nC:\\src\\deep\\y.js:2:TODO two\nFiles without readable text: 1"
    );
}

#[test]
fn counting_sorting_and_comparing() {
    let mut pc = pc();
    pc.write("a.txt", "10 x\n9 y\n");
    pc.write("b.txt", "10 x\n8 z\n");
    assert_eq!(pc.run("sort /n a.txt"), "9 y\n10 x");
    assert_eq!(pc.run("wc -lw a.txt"), "2       4  C:\\a.txt");
    assert_eq!(pc.run("fc a.txt b.txt"), "Line 2 / 2\n- 9 y\n+ 8 z");
    assert_eq!(pc.run("diff a.txt a.txt"), "The files have the same text.");
    pc.write("x.bin", "a\0b");
    pc.write("y.bin", "a\0c");
    assert_eq!(pc.run("fc x.bin y.bin"), "The files are different.");
    assert_eq!(pc.run("fc x.bin x.bin"), "The files are identical.");
}

#[test]
fn hashes_attributes_and_places() {
    let mut pc = pc();
    pc.run("mkdir docs");
    pc.write(r"docs\abc.txt", "abc");
    assert_eq!(
        pc.run(r"hash docs\abc.txt"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  abc.txt"
    );
    assert_eq!(pc.run("where *.TXT"), r"C:\docs\abc.txt");
    assert!(pc.run("where git").starts_with("git: a command"));
    assert!(pc.run("where nothing.x").starts_with('!'));
    assert_eq!(pc.run(r"attrib docs\*"), "A      C:\\docs\\abc.txt");
    assert!(pc.run(r"attrib +h docs\abc.txt").contains("only be viewed"));
}

#[test]
fn zip_and_unzip() {
    let mut pc = pc();
    pc.run(r"mkdir docs\sub");
    pc.write(r"docs\sub\ñ.txt", "text");
    assert_eq!(pc.run("zip docs.zip docs"), "Files: 1   4 B");
    assert_eq!(
        pc.run("unzip docs.zip copy"),
        "Files: 1   4 B   in C:\\copy"
    );
    assert_eq!(pc.read(r"copy\docs\sub\ñ.txt"), "text");
    assert!(pc.run("unzip docs.zip").contains("already exists"));
    assert!(pc.run(r"unzip docs.zip ..\x").starts_with('!'));
    assert!(pc.run(r"zip ..\x.zip docs").starts_with('!'));
    assert!(pc.run("unzip copy").starts_with('!'));
}

#[test]
fn more_waits_only_in_a_window() {
    let mut pc = pc();
    pc.write("n.txt", "1\n2\n3\n4\n5\n6\n7\n");
    assert_eq!(pc.run("more n.txt"), "1\n2\n3\n4\n5\n6\n7");
    pc.env.rows = Some(3);
    pc.keys = vec![More::Page, More::Line, More::Quit];
    assert_eq!(pc.run("more n.txt"), "1\n2\n--5--\n3\n4\n--3--\n5\n--2--");
    assert_eq!(pc.run("more n.txt | wc -l"), "7");
    pc.write("short.txt", "1\n2\n");
    assert_eq!(pc.run("type short.txt | more"), "1\n2");
}

#[test]
fn variables_stay_in_the_terminal() {
    let mut pc = pc();
    pc.run("mkdir docs");
    assert_eq!(pc.run("set Dir=docs"), "");
    assert_eq!(pc.run("cd %DIR% && echo %cd%"), r"C:\docs");
    assert_eq!(
        pc.run("echo %cd% %username% %COMPUTERNAME%"),
        r"C:\docs guest POOFPC"
    );
    assert_eq!(pc.run("echo 100% %nothing% %"), "100% %nothing% %");
    assert_eq!(pc.run("set d"), "DIR=docs");
    // A value is only text, whatever it contains.
    pc.run(r"set EVIL=x && del *");
    pc.run("set PIPE=a|b");
    pc.env
        .variables
        .insert("OP".into(), r"a && rmdir /s \docs".into());
    assert_eq!(pc.run("echo %OP%"), r"a && rmdir /s \docs");
    assert!(pc.machine.root.join("docs").exists());
    assert_eq!(pc.run("set DIR="), "");
    assert!(pc.run("set DIR").starts_with('!'));
    assert!(pc.run("set a b=c").starts_with('!'));
    // Growing a value again and again soon reaches the limit.
    pc.run("set X=0123456789");
    let mut last = String::new();
    for _ in 0..20 {
        last = pc.run("set X=%X%%X%");
    }
    assert!(last.contains("too long"), "{last}");
    for i in 0..200 {
        last = pc.run(&format!("set V{i}=1"));
    }
    assert!(last.contains("already"), "{last}");
}

#[test]
fn nothing_shows_the_real_pc() {
    let mut pc = pc();
    let everything = [
        "set",
        "systeminfo",
        "whoami",
        "hostname",
        "ver",
        "ipconfig",
        "tasklist",
        "netstat",
        "dir",
        "attrib",
        "help",
        "where *",
        "echo %PATH% %USERPROFILE% %LOCALAPPDATA% %USERDOMAIN% %OS%",
        "ping poofpc",
        "nslookup poofpc",
        "help systeminfo",
        "uptime",
        "echo %USERNAME% %COMPUTERNAME%",
    ];
    let text: Vec<_> = everything.iter().map(|l| pc.run(l)).collect();
    let text = text.join("\n").to_lowercase();
    for name in [
        "USERNAME",
        "COMPUTERNAME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "PROCESSOR_IDENTIFIER",
        "PATH",
    ] {
        let real = std::env::var(name).unwrap_or_default().to_lowercase();
        assert!(real.is_empty() || !text.contains(&real), "{name} is shown");
    }
    for line in ["set PATH", "set USERPROFILE", "set TEMP"] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
    let simulated = pc.run("systeminfo");
    for name in ["Processor", "Memory", "Graphics", "Network"] {
        let line = simulated.lines().find(|l| l.starts_with(name)).unwrap();
        assert!(line.ends_with("(simulated)"), "{line}");
    }
}

#[test]
fn system_commands() {
    let mut pc = pc();
    pc.machine.user = "Zoë".into();
    pc.env.history = vec!["dir".into(), "cd docs".into()];
    assert_eq!(pc.run("whoami"), r"poofpc\Zoë");
    assert_eq!(pc.run("hostname"), "poofpc");
    assert!(pc.run("ver").starts_with("PoofPC "));
    assert_eq!(pc.run("uptime"), "0:00:00");
    assert_eq!(pc.run("history | find \"docs\""), "    2  cd docs");
    assert_eq!(pc.run("date").len(), 10);
    assert!(pc.run("date 2020-01-01").contains("only be viewed"));
    assert!(pc.run("time 10:00").contains("only be viewed"));
    assert_eq!(pc.run("title Mi ñ window"), "Title(Some(\"Mi ñ window\"))");
    assert_eq!(pc.run("title"), "Title(None)");
    assert_eq!(pc.run("color 1F"), "Colors(Some((1, 15)))");
    assert_eq!(pc.run("color"), "Colors(None)");
    for line in ["color 11", "color x", "color 123", "color ñ"] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
}

fn with_processes(pc: &Pc) {
    let process = |id, kind, name, detail| Process::new(id, kind, name, detail);
    *pc.machine.processes.lock().unwrap() = vec![
        process(SYSTEM_ID, Kind::System, "poofpc", ""),
        process(1000, Kind::App, "notepad", "a.txt"),
        process(1004, Kind::App, "notepad", "b.txt"),
        process(1008, Kind::Server, "server", "http://localhost:5173/"),
    ];
}

#[test]
fn taskkill_only_reaches_what_runs_in_poofpc() {
    let mut pc = pc();
    with_processes(&pc);
    let list = pc.run("tasklist");
    assert!(list.contains("notepad") && list.contains("5173") && !list.contains("explorer"));
    // Numbers and names of real programs, among them this one.
    let own = format!("taskkill /f /pid {}", std::process::id());
    for line in [
        own.as_str(),
        "taskkill /im explorer.exe /f",
        "taskkill /im svchost*",
        "taskkill /pid 0",
        "taskkill /pid -1",
        "taskkill /pid 99999999999",
        "taskkill /im poofpc",
        "taskkill /pid 4 /f",
        "taskkill",
        "taskkill /f",
        "taskkill notepad",
        "taskkill /pid",
        "taskkill /im *x*",
        "taskkill /pid 1000 /pid 5",
    ] {
        assert!(pc.run(line).starts_with('!'), "{line}");
        assert_eq!(pc.asked, [], "{line}");
    }
    pc.run("taskkill /pid 1000");
    pc.run("taskkill /F /IM server");
    pc.run("taskkill /im NOTE*");
    let end = |id, force| Request::End { id, force };
    assert_eq!(
        pc.asked,
        [
            end(1000, false),
            end(1008, true),
            end(1000, false),
            end(1004, false)
        ]
    );
    // Everything includes PoofPC itself for no pattern.
    pc.asked.clear();
    pc.run("taskkill /im *");
    assert_eq!(pc.asked.len(), 3);
    assert!(!pc.asked.contains(&end(SYSTEM_ID, false)));
}

#[test]
fn netstat_lists_only_servers_of_poofpc() {
    let mut pc = pc();
    assert_eq!(pc.run("netstat"), "No server is running in PoofPC.");
    with_processes(&pc);
    let list = pc.run("netstat");
    assert_eq!(list.lines().count(), 2, "{list}");
    assert!(
        list.contains("localhost:5173") && list.contains("1008"),
        "{list}"
    );
}

#[test]
fn apps_open_through_the_app_and_nothing_is_run() {
    let mut pc = pc();
    pc.run("mkdir docs");
    pc.write("run.bat", "echo no");
    let v = |p: &str| VPath::default().join(p).unwrap();
    for line in [
        "notepad",
        "notepad new.txt",
        "start run.bat",
        "start docs",
        "start https://example.com/a?b=c",
        "shutdown",
        "shutdown /r",
        "restart",
    ] {
        assert_eq!(pc.run(line), "", "{line}");
    }
    let want = [
        Request::Edit(None),
        Request::Edit(Some(v("new.txt"))),
        Request::Edit(Some(v("run.bat"))),
        Request::OpenFolder(v("docs")),
        Request::OpenPage("https://example.com/a?b=c".into()),
        Request::ShutDown,
        Request::Restart,
        Request::Restart,
    ];
    assert_eq!(pc.asked, want);
    pc.asked.clear();
    for line in [
        "start file:///C:/Windows/win.ini",
        "start mailto:a@b.c",
        "start calc.exe",
        r"start C:\Windows",
        "start http://u:p@x.com",
        "start ms-settings:",
        "start",
        r"notepad ..\x",
        "notepad docs",
        r"start \\server\x",
        "start javascript:alert(1)",
    ] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
    assert!(pc.asked.is_empty());
}

#[test]
fn curl_saves_inside_the_session_and_leaves_nothing_after_a_problem() {
    let (site, requests) = website();
    let mut pc = pc();
    assert_eq!(pc.run(&format!("curl {site}/small")), "hello\nworld");
    assert_eq!(
        pc.run(&format!("curl {site}/small | find \"wor\"")),
        "world"
    );
    assert_eq!(
        pc.run(&format!("curl -o a.txt {site}/small")),
        "Saved 12 B in C:\\a.txt"
    );
    assert_eq!(pc.read("a.txt"), "hello\nworld\n");
    assert!(pc.run(&format!("curl {site}/binary")).contains("not text"));
    assert!(
        pc.run(&format!("curl {site}/missing"))
            .contains("error 404")
    );
    assert!(pc.run(&format!("curl {site}/moved")).contains("Add -L"));
    assert_eq!(pc.run(&format!("curl -L {site}/moved")), "hello\nworld");
    assert!(
        pc.run(&format!("curl {site}/endless"))
            .contains("larger than 1 MB")
    );
    assert!(
        pc.run(&format!("curl -o huge.bin {site}/huge"))
            .contains("larger than 200 MB")
    );
    assert_eq!(pc.names(), ["a.txt"]);

    while requests.try_recv().is_ok() {}
    pc.write("mine.txt", "mine");
    for line in [
        format!("curl -o mine.txt {site}/small"),
        format!(r"curl -o ..\x {site}/small"),
        format!(r"curl -o \\server\x {site}/small"),
        format!(r"curl -o .git\config {site}/small"),
        format!("curl -X POST {site}/small"),
        format!("curl -d x {site}/small"),
        format!("curl --upload-file mine.txt {site}/small"),
        "curl file:///C:/Windows/win.ini".into(),
        "curl ftp://example.com".into(),
        "curl".into(),
    ] {
        assert!(pc.run(&line).starts_with('!'), "{line}");
    }
    assert_eq!(pc.read("mine.txt"), "mine");
    assert!(
        requests.try_recv().is_err(),
        "a refused command used the network"
    );
}

#[test]
fn a_cancelled_download_leaves_nothing_behind() {
    let (site, _requests) = website();
    let mut pc = pc();
    let job = std::sync::Arc::new(Job::new().unwrap());
    let other = job.clone();
    let file = pc.machine.root.join("part.bin");
    let cancel = std::thread::spawn(move || {
        while !file.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        other.cancel();
        Instant::now()
    });
    let text = pc.run_in(&job, &format!("curl -o part.bin {site}/stuck"));
    assert!(cancel.join().unwrap().elapsed() < Duration::from_secs(1));
    assert_eq!(text, "!Cancelled.");
    assert!(pc.names().is_empty());
}

#[test]
fn ping_and_nslookup_answer_for_this_pc_without_the_network() {
    let mut pc = pc();
    let text = pc.run("ping -n 2 localhost");
    assert_eq!(text.matches("(simulated)").count(), 3, "{text}");
    let text = pc.run("nslookup poofpc");
    assert!(text.contains(&pc.machine.address.to_string()) && text.contains("(simulated)"));
    for line in [
        "ping 192.168.1.1",
        "ping router",
        "ping -n 0 localhost",
        "ping -n 5000 localhost",
        "ping",
        "nslookup 10.0.0.1",
    ] {
        assert!(pc.run(line).starts_with('!'), "{line}");
    }
}

#[test]
fn help_explains_every_command_in_both_ways() {
    let mut pc = pc();
    let list = pc.run("help");
    for (_, title) in help::GROUPS {
        assert!(list.lines().any(|l| l == *title), "{title}");
    }
    for command in help::COMMANDS {
        for name in command.names {
            let text = pc.run(&format!("help {name}"));
            assert!(
                text.contains("Usage: ") && text.contains("Examples:"),
                "{name}"
            );
            assert_eq!(pc.run(&format!("{name} /?")), text, "{name}");
        }
    }
    assert!(pc.asked.is_empty(), "asking for help did something");
}

#[test]
fn a_typing_mistake_gets_a_suggestion() {
    let mut pc = pc();
    assert_eq!(
        pc.run("mkidr x"),
        "!mkidr: unknown command. Did you mean mkdir?"
    );
    assert!(pc.run("help grpe").contains("Did you mean grep?"));
    assert!(pc.run("qwertyuiop").contains("Type help"));
    assert!(pc.names().is_empty(), "the suggestion was run");
}
