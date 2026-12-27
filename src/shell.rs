//! The terminal's commands. Everything is implemented here; no system shell is ever started.

use crate::command_line::{self, CommandLine};
use crate::fsops::{self, Delete, Entry, FsError, SortBy};
use crate::git;
use crate::job::Job;
use crate::lang::Lang;
use crate::vpath::VPath;
use crate::{clock, vpath};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

const TEXT_LIMIT: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Normal,
    Dim,
    Error,
    Input,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Line(Style, String),
    Clear,
    Folder(VPath),
    Progress(git::Progress),
    Exit,
}

/// What a command needs to know about the computer it runs on.
#[derive(Clone)]
pub struct Machine {
    pub root: PathBuf,
    pub address: Ipv4Addr,
    pub git: Option<PathBuf>,
}

/// A private address with no relation to the real network.
pub fn random_address() -> Ipv4Addr {
    let [a, b, ..] = *uuid::Uuid::new_v4().as_bytes();
    Ipv4Addr::new(192, 168, a, b.clamp(2, 254))
}

const COMMANDS: &[(&str, &str, &str)] = &[
    ("help", "Show this list", "Muestra esta lista"),
    (
        "dir",
        "List a folder (also: ls)",
        "Lista una carpeta (también: ls)",
    ),
    ("cd", "Change folder", "Cambia de carpeta"),
    ("mkdir", "Create a folder", "Crea una carpeta"),
    (
        "rmdir",
        "Delete a folder; /s includes its contents",
        "Borra una carpeta; /s incluye su contenido",
    ),
    (
        "type",
        "Show a text file (also: cat)",
        "Muestra un archivo de texto (también: cat)",
    ),
    (
        "echo",
        "Print text; > writes and >> appends to a file",
        "Escribe texto; > lo guarda y >> lo añade a un archivo",
    ),
    (
        "copy",
        "Copy a file or folder",
        "Copia un archivo o carpeta",
    ),
    (
        "move",
        "Move a file or folder",
        "Mueve un archivo o carpeta",
    ),
    (
        "ren",
        "Rename a file or folder",
        "Cambia el nombre de un archivo o carpeta",
    ),
    ("del", "Delete files", "Borra archivos"),
    ("cls", "Clear the screen", "Limpia la pantalla"),
    (
        "tree",
        "Show folders as a tree",
        "Muestra las carpetas en árbol",
    ),
    (
        "ipconfig",
        "Show the simulated network address",
        "Muestra la dirección de red simulada",
    ),
    (
        "git",
        "clone, status, log, diff, branch, checkout, pull",
        "clone, status, log, diff, branch, checkout, pull",
    ),
    ("exit", "Close this terminal", "Cierra este terminal"),
];

pub struct Shell<'a> {
    pub machine: &'a Machine,
    pub lang: Lang,
    pub job: &'a Job,
    pub cwd: VPath,
    pub emit: &'a mut dyn FnMut(Event),
}

type Outcome = Result<(), String>;

impl Shell<'_> {
    pub fn run(&mut self, line: &str) {
        let result = match command_line::parse(line) {
            Ok(None) => Ok(()),
            Ok(Some(command)) => self.dispatch(command),
            Err(e) => Err(self.lang.parse_error(&e)),
        };
        if let Err(message) = result {
            self.line(Style::Error, message);
        }
        // The current folder may be gone, for example after `rmdir`.
        let mut folder = self.cwd.clone();
        while !folder.is_root() && !fsops::is_folder(&self.machine.root, &folder) {
            folder = folder.parent().unwrap_or_default();
        }
        if folder != self.cwd {
            (self.emit)(Event::Folder(folder));
        }
    }

    fn dispatch(&mut self, command: CommandLine) -> Outcome {
        let CommandLine {
            name,
            args,
            text,
            redirect,
        } = command;
        if redirect.is_some() && name != "echo" {
            return Err(self.say(
                "Only echo can write to a file with >.",
                "Solo echo puede escribir en un archivo con >.",
            ));
        }
        match name.as_str() {
            "help" => self.help(),
            "dir" | "ls" => self.dir(&args),
            "cd" => self.cd(&args),
            "mkdir" | "md" => self.each(&args, |s, p| fsops::create_folder(s.root(), p)),
            "rmdir" | "rd" => {
                let (flags, paths) = split_flags(&args, &["/s", "/q"]);
                let what = if flags.contains(&"/s") {
                    Delete::Any
                } else {
                    Delete::EmptyFolder
                };
                self.each(&paths, |s, p| {
                    // `/s` is for folders; files are deleted with `del`.
                    if what == Delete::Any && fsops::is_file(s.root(), p) {
                        return Err(FsError::NotFolder);
                    }
                    fsops::delete(s.root(), p, what)
                })
            }
            "del" | "erase" | "rm" => {
                self.each(&args, |s, p| fsops::delete(s.root(), p, Delete::File))
            }
            "type" | "cat" => self.show_text(&args),
            "echo" => match redirect {
                None => {
                    self.line(Style::Normal, text);
                    Ok(())
                }
                Some(r) => {
                    let path = self.path(&r.target)?;
                    self.done(fsops::write(self.root(), &path, &(text + "\r\n"), r.append))
                }
            },
            "copy" | "cp" => self.transfer(&args, |s, from, to| {
                fsops::copy(s.root(), from, to, &s.job.cancelled)
            }),
            "move" | "mv" => self.transfer(&args, |s, from, to| fsops::rename(s.root(), from, to)),
            "ren" | "rename" => {
                let [from, name] = args.as_slice() else {
                    return Err(self.usage("ren <old> <new>", "ren <antiguo> <nuevo>"));
                };
                let from = self.path(from)?;
                let folder = from.parent().unwrap_or_default();
                let to = folder.child(name).map_err(|e| self.lang.path_error(&e))?;
                self.done(fsops::rename(self.root(), &from, &to))
            }
            "cls" | "clear" => {
                (self.emit)(Event::Clear);
                Ok(())
            }
            "tree" => self.tree(&args),
            "ipconfig" => self.ipconfig(),
            "git" => self.git(&args),
            "exit" => {
                (self.emit)(Event::Exit);
                Ok(())
            }
            _ => Err(format!(
                "{name}: {}",
                self.say(
                    "unknown command. Type help to see the list.",
                    "comando desconocido. Escribe help para ver la lista."
                )
            )),
        }
    }

    fn root(&self) -> &Path {
        &self.machine.root
    }

    fn say(&self, en: &str, es: &str) -> String {
        self.lang.t(en, es).to_owned()
    }

    fn usage(&self, en: &str, es: &str) -> String {
        format!("{}: {}", self.lang.t("Usage", "Uso"), self.lang.t(en, es))
    }

    fn line(&mut self, style: Style, text: impl Into<String>) {
        (self.emit)(Event::Line(style, text.into()));
    }

    fn path(&self, input: &str) -> Result<VPath, String> {
        let path = self.cwd.join(input);
        path.map_err(|e| format!("{input}: {}", self.lang.path_error(&e)))
    }

    fn done<T>(&self, result: Result<T, FsError>) -> Result<T, String> {
        result.map_err(|e| self.lang.fs_error(&e))
    }

    fn each(
        &mut self,
        args: &[String],
        action: impl Fn(&Self, &VPath) -> Result<(), FsError>,
    ) -> Outcome {
        if args.is_empty() {
            return Err(self.say("Write at least one name.", "Escribe al menos un nombre."));
        }
        for arg in args {
            let path = self.path(arg)?;
            action(self, &path).map_err(|e| format!("{arg}: {}", self.lang.fs_error(&e)))?;
        }
        Ok(())
    }

    fn transfer(
        &mut self,
        args: &[String],
        action: impl Fn(&Self, &VPath, &VPath) -> Result<(), FsError>,
    ) -> Outcome {
        let [from, to] = args else {
            return Err(self.usage("copy|move <from> <to>", "copy|move <origen> <destino>"));
        };
        let from = self.path(from)?;
        let mut to = self.path(to)?;
        // Into an existing folder, the item keeps its name.
        if let Some(name) = from.name()
            && !to.same_as(&from)
            && fsops::is_folder(self.root(), &to)
        {
            to = to.child(name).map_err(|e| self.lang.path_error(&e))?;
        }
        self.done(action(self, &from, &to))
    }

    fn help(&mut self) -> Outcome {
        for (name, en, es) in COMMANDS {
            let text = format!("  {name:<10}{}", self.lang.t(en, es));
            self.line(Style::Normal, text);
        }
        let tip = self.say(
            "Tab completes names, Up and Down recall commands, Ctrl+C cancels.",
            "Tab completa nombres, Arriba y Abajo recuperan comandos, Ctrl+C cancela.",
        );
        self.line(Style::Dim, tip);
        Ok(())
    }

    fn dir(&mut self, args: &[String]) -> Outcome {
        let (_, paths) = split_flags(args, &["-l", "-a", "-la", "-al"]);
        let path = self.path(paths.first().map_or("", String::as_str))?;
        let mut entries = self.done(fsops::list(self.root(), &path))?;
        fsops::sort(&mut entries, SortBy::Name, false);
        self.line(Style::Dim, path.to_string());
        for e in &entries {
            if self.job.is_cancelled() {
                return Err(self.lang.fs_error(&FsError::Cancelled));
            }
            self.line(Style::Normal, dir_line(e));
        }
        let folders = entries.iter().filter(|e| e.is_dir).count();
        let bytes: u64 = entries.iter().map(|e| e.size).sum();
        let summary = format!(
            "{}: {}   {}: {folders}   {}",
            self.lang.t("Files", "Archivos"),
            entries.len() - folders,
            self.lang.t("Folders", "Carpetas"),
            size(bytes)
        );
        self.line(Style::Dim, summary);
        Ok(())
    }

    fn cd(&mut self, args: &[String]) -> Outcome {
        let Some(target) = args.first() else {
            let here = self.cwd.to_string();
            self.line(Style::Normal, here);
            return Ok(());
        };
        let path = self.path(target)?;
        let real = vpath::resolve(self.root(), &path).map_err(|e| self.lang.path_error(&e))?;
        if !real.is_dir() {
            let e = if real.exists() {
                FsError::NotFolder
            } else {
                FsError::NotFound
            };
            return Err(format!("{target}: {}", self.lang.fs_error(&e)));
        }
        self.cwd = path.clone();
        (self.emit)(Event::Folder(path));
        Ok(())
    }

    fn show_text(&mut self, args: &[String]) -> Outcome {
        let [file] = args else {
            return Err(self.usage("type <file>", "type <archivo>"));
        };
        let path = self.path(file)?;
        let (text, longer) = self.done(fsops::read_text(self.root(), &path, TEXT_LIMIT))?;
        for line in text.lines() {
            self.line(Style::Normal, line);
        }
        if longer {
            let note = self.say(
                "Only the first 1 MB is shown.",
                "Solo se muestra el primer MB.",
            );
            self.line(Style::Dim, note);
        }
        Ok(())
    }

    fn tree(&mut self, args: &[String]) -> Outcome {
        let path = self.path(args.first().map_or("", String::as_str))?;
        self.done(fsops::list(self.root(), &path))?;
        self.line(Style::Normal, path.to_string());
        self.branch(&path, "")
    }

    fn branch(&mut self, folder: &VPath, indent: &str) -> Outcome {
        if self.job.is_cancelled() {
            return Err(self.lang.fs_error(&FsError::Cancelled));
        }
        let mut entries = self.done(fsops::list(self.root(), folder))?;
        fsops::sort(&mut entries, SortBy::Name, false);
        for (i, e) in entries.iter().enumerate() {
            let last = i + 1 == entries.len();
            let (elbow, bar) = if last {
                ("└── ", "    ")
            } else {
                ("├── ", "│   ")
            };
            self.line(Style::Normal, format!("{indent}{elbow}{}", e.name));
            if e.is_dir
                && let Ok(child) = folder.child(&e.name)
            {
                self.branch(&child, &format!("{indent}{bar}"))?;
            }
        }
        Ok(())
    }

    fn ipconfig(&mut self) -> Outcome {
        let ip = self.machine.address;
        let [a, b, c, _] = ip.octets();
        let title = self.say(
            "Ethernet adapter PoofPC (simulated)",
            "Adaptador de Ethernet PoofPC (simulado)",
        );
        let note = self.say(
            "These values are invented for this session. Your real network is not shown or changed.",
            "Estos valores son inventados para esta sesión. Tu red real no se muestra ni se cambia.",
        );
        self.line(Style::Normal, title);
        self.line(Style::Normal, format!("   IPv4 . . . . . . : {ip}"));
        self.line(
            Style::Normal,
            format!(
                "   {} : 255.255.255.0",
                self.lang.t("Mask . . . . . .", "Máscara  . . . .")
            ),
        );
        self.line(
            Style::Normal,
            format!(
                "   {} : {a}.{b}.{c}.1",
                self.lang.t("Gateway  . . . .", "Puerta de enlace")
            ),
        );
        self.line(Style::Dim, note);
        Ok(())
    }

    fn git(&mut self, args: &[String]) -> Outcome {
        let request = git::filter(args).map_err(|e| self.lang.git_refusal(&e))?;
        let Some(exe) = &self.machine.git else {
            return Err(self.say(
                "Git is not installed on this PC. Get it at https://git-scm.com",
                "Git no está instalado en este PC. Descárgalo en https://git-scm.com",
            ));
        };
        let low_disk = self.say(
            "Warning: less than 2 GB of disk space left.",
            "Aviso: quedan menos de 2 GB de espacio en disco.",
        );
        let emit = &mut *self.emit;
        let result = git::run(
            exe,
            &self.machine.root,
            &self.cwd,
            &request,
            self.job,
            &mut |o| {
                emit(match o {
                    git::Output::Line(l) => Event::Line(Style::Normal, l),
                    git::Output::ErrorLine(l) => Event::Line(Style::Dim, l),
                    git::Output::Progress(p) => Event::Progress(p),
                    git::Output::LowDisk => Event::Line(Style::Error, low_disk.clone()),
                });
            },
        );
        match result {
            Ok(()) => {
                if matches!(request, git::Request::Clone(_)) {
                    let text = self.say("Clone finished.", "Clonación terminada.");
                    self.line(Style::Normal, text);
                }
                Ok(())
            }
            Err(git::RunError::Failed) => {
                Err(self.say("Git reported an error.", "Git ha informado de un error."))
            }
            Err(git::RunError::Cancelled) => Err(match request {
                git::Request::Clone(_) => self.say(
                    "Cancelled. The partial clone was deleted.",
                    "Cancelado. Se ha borrado la clonación parcial.",
                ),
                git::Request::Other(_) => self.lang.fs_error(&FsError::Cancelled),
            }),
            Err(git::RunError::Fs(e)) => Err(self.lang.fs_error(&e)),
            Err(git::RunError::Io(e)) => Err(e.to_string()),
        }
    }
}

/// Separates known flags from paths. Unknown words count as paths.
fn split_flags<'a>(args: &'a [String], known: &[&'a str]) -> (Vec<&'a str>, Vec<String>) {
    let mut flags = Vec::new();
    let mut paths = Vec::new();
    for arg in args {
        match known.iter().find(|k| arg.eq_ignore_ascii_case(k)) {
            Some(flag) => flags.push(*flag),
            None => paths.push(arg.clone()),
        }
    }
    (flags, paths)
}

fn dir_line(e: &Entry) -> String {
    let date = e.modified.map(clock::date_time).unwrap_or_default();
    let kind = if e.is_dir {
        "<DIR>".to_owned()
    } else if e.is_link {
        "<LINK>".to_owned()
    } else {
        size(e.size)
    };
    format!("{date:<16}  {kind:>10}  {}", e.name)
}

/// "512 B", "1.5 KB", "20.0 MB".
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "B" {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// Every way to complete the last word of `line`, as whole lines.
pub fn completions(root: &Path, cwd: &VPath, line: &str) -> Vec<String> {
    let mut start = 0;
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ' ' | '>' if !quoted => start = i + c.len_utf8(),
            _ => {}
        }
    }
    let (before, word) = line.split_at(start);
    let word = word.replace('"', "");
    if before.trim().is_empty() {
        let typed = word.to_lowercase();
        let names = COMMANDS.iter().map(|c| c.0);
        return names
            .filter(|n| n.starts_with(&typed))
            .map(|n| format!("{before}{n} "))
            .collect();
    }
    let split = word.rfind(['\\', '/']).map_or(0, |i| i + 1);
    let (folder, prefix) = word.split_at(split);
    let prefix = prefix.to_lowercase();
    let command = before.split_whitespace().next().unwrap_or_default();
    let folders_only = ["cd", "rmdir", "rd"].contains(&command.to_lowercase().as_str());
    let Ok(path) = cwd.join(folder) else {
        return Vec::new();
    };
    let mut entries = fsops::list(root, &path).unwrap_or_default();
    entries.retain(|e| (e.is_dir || !folders_only) && e.name.to_lowercase().starts_with(&prefix));
    fsops::sort(&mut entries, SortBy::Name, false);
    let complete = |e: &Entry| {
        let path = format!("{folder}{}", e.name);
        if path.contains(' ') {
            format!("{before}\"{path}\"")
        } else {
            format!("{before}{path}")
        }
    };
    entries.iter().map(complete).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Pc {
        _tmp: tempfile::TempDir,
        machine: Machine,
        cwd: VPath,
    }

    fn pc() -> Pc {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap().join("files");
        fs::create_dir(&root).unwrap();
        let machine = Machine {
            root,
            address: random_address(),
            git: None,
        };
        Pc {
            _tmp: tmp,
            machine,
            cwd: VPath::default(),
        }
    }

    impl Pc {
        /// Runs a command and returns its visible output. Errors are marked with "!".
        fn run(&mut self, line: &str) -> String {
            let mut out = Vec::new();
            let mut cwd = None;
            let job = Job::new().unwrap();
            Shell {
                machine: &self.machine,
                lang: Lang::En,
                job: &job,
                cwd: self.cwd.clone(),
                emit: &mut |e| match e {
                    Event::Line(Style::Error, l) => out.push(format!("!{l}")),
                    Event::Line(_, l) => out.push(l),
                    Event::Folder(f) => cwd = Some(f),
                    other => out.push(format!("{other:?}")),
                },
            }
            .run(line);
            self.cwd = cwd.unwrap_or(self.cwd.clone());
            out.join("\n")
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.machine.root.join(path)).unwrap()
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
        assert!(pc.run("dir > x.txt").starts_with("!Only echo"));
        assert!(pc.run("dir | more").starts_with("!'|'"));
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
        let help = pc.run("help");
        for (name, ..) in COMMANDS {
            assert!(help.contains(&format!("  {name} ")), "{name}");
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
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(20 << 20), "20.0 MB");
    }
}
