//! The terminal's commands. Everything is implemented here; no system shell is ever started.

mod apps;
mod files;
mod network;
mod system;
mod text;

use crate::command_line::{self, CommandLine, Pipeline};
use crate::fsops::{self, Entry, FsError, SortBy};
use crate::git;
use crate::help;
use crate::job::Job;
use crate::processes::Processes;
use crate::vpath::VPath;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::time::Instant;

/// The largest text that commands work with, from a file or from a pipe.
const TEXT_LIMIT: u64 = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Normal,
    Dim,
    Error,
    Input,
}

#[derive(Debug)]
pub enum Event {
    Line(Style, String),
    Clear,
    Folder(VPath),
    Progress(git::Progress),
    /// A script of the user has a page ready at this address.
    Server(String),
    Exit,
    /// Changes a variable, or removes it.
    Variable(String, Option<String>),
    ForgetHistory,
    Title(Option<String>),
    /// Background and text, as numbers of `color`.
    Colors(Option<(u8, u8)>),
    /// `more` waits for a key. This many lines are left.
    More(usize, SyncSender<More>),
    Ask(Request),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum More {
    Page,
    Line,
    Quit,
}

/// What only the app can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    End { id: u32, force: bool },
    ShutDown,
    Restart,
    Edit(Option<VPath>),
    OpenFolder(VPath),
    OpenPage(String),
}

/// What a command needs to know about the computer it runs on.
#[derive(Clone)]
pub struct Machine {
    pub root: PathBuf,
    pub address: Ipv4Addr,
    pub git: Option<PathBuf>,
    /// The name chosen in Settings. It has nothing to do with the Windows account.
    pub user: String,
    pub started: Instant,
    pub processes: Processes,
}

impl Machine {
    pub fn new(root: PathBuf, git: Option<PathBuf>) -> Self {
        Self {
            root,
            address: random_address(),
            git,
            user: crate::settings::DEFAULT_USER.to_owned(),
            started: Instant::now(),
            processes: Processes::default(),
        }
    }
}

/// A private address with no relation to the real network.
fn random_address() -> Ipv4Addr {
    let [a, b, ..] = *uuid::Uuid::new_v4().as_bytes();
    Ipv4Addr::new(192, 168, a, b.clamp(2, 254))
}

/// What a terminal remembers between commands.
#[derive(Clone, Default)]
pub struct Env {
    pub history: Vec<String>,
    pub variables: BTreeMap<String, String>,
    /// The lines that fit in the window, for `more`. None if there is no window.
    pub rows: Option<usize>,
}

pub struct Shell<'a> {
    machine: &'a Machine,
    job: &'a Job,
    cwd: VPath,
    env: Env,
    emit: &'a mut dyn FnMut(Event),
    /// What the previous command of the pipe has written.
    input: Option<Vec<String>>,
    /// Collects the output for a pipe or a file.
    output: Option<Output>,
}

#[derive(Default)]
struct Output {
    lines: Vec<String>,
    bytes: u64,
    /// The output did not fit.
    full: bool,
}

/// The message of a problem. An empty one means that the command has already said everything, but
/// that what follows `&&` must not run.
type Outcome = Result<(), String>;

impl<'a> Shell<'a> {
    pub fn new(
        machine: &'a Machine,
        job: &'a Job,
        cwd: VPath,
        env: Env,
        emit: &'a mut dyn FnMut(Event),
    ) -> Self {
        Self {
            machine,
            job,
            cwd,
            env,
            emit,
            input: None,
            output: None,
        }
    }

    pub fn run(&mut self, line: &str) {
        let result = match command_line::parse(line) {
            Ok(pipelines) => pipelines.into_iter().try_for_each(|p| self.pipeline(p)),
            Err(e) => Err(e.to_string()),
        };
        self.output = None;
        if let Err(message) = result.as_ref()
            && !message.is_empty()
        {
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

    fn pipeline(&mut self, pipeline: Pipeline) -> Outcome {
        self.stop_if_cancelled()?;
        let Pipeline { commands, redirect } = pipeline;
        let target = match &redirect {
            Some(r) => Some((self.path(&self.expanded(&r.target))?, r.append)),
            None => None,
        };
        let count = commands.len();
        self.input = None;
        for (i, command) in commands.into_iter().enumerate() {
            let last = i + 1 == count;
            if (!last || target.is_some()) && !is_text_command(&command.name) {
                return Err(format!(
                    "{} does not work with | or >. Only PoofPC's own text commands do.",
                    command.name
                ));
            }
            if i > 0 && !reads_input(&command.name) {
                return Err(format!("{} does not read from a pipe.", command.name));
            }
            self.output = (!last || target.is_some()).then(Output::default);
            let result = self.dispatch(command);
            let output = self.output.take();
            // A search that finds nothing is a fine reason to write an empty file.
            if result.as_ref().is_err_and(|e| !e.is_empty()) || last && target.is_none() {
                return result;
            }
            let output = output.unwrap_or_default();
            if output.full {
                return Err("That is too much for a pipe or file. The limit is 16 MB.".to_owned());
            }
            if last && let Some((path, append)) = &target {
                let mut text = output.lines.join("\r\n");
                if !output.lines.is_empty() {
                    text += "\r\n";
                }
                self.done(fsops::write(self.root(), path, &text, *append))?;
                return result;
            }
            self.input = Some(output.lines);
        }
        Ok(())
    }

    fn dispatch(&mut self, command: CommandLine) -> Outcome {
        let CommandLine { name, args, text } = command;
        let Some(info) = help::find(&name) else {
            let known = help::closest(&name);
            let tip = known.map_or("Type help to see the list.".to_owned(), |known| {
                format!("Did you mean {known}?")
            });
            return Err(format!("{name}: unknown command. {tip}"));
        };
        if args.first().is_some_and(|a| a == "/?") {
            return self.explain(info);
        }
        let args: Vec<String> = args.iter().map(|a| self.expanded(a)).collect();
        let args = args.as_slice();
        match info.names[0] {
            "help" => self.help(args),
            "dir" => self.dir(args),
            "cd" => self.cd(args),
            "mkdir" => self.make_folders(args),
            "rmdir" => self.remove_folders(args),
            "del" => self.delete_files(args),
            "copy" => self.copy(args),
            "move" => self.rename_into(args),
            "ren" => self.rename(args),
            "touch" => self.touch(args),
            "tree" => self.tree(args),
            "where" => self.find_files(args),
            "attrib" => self.attributes(args),
            "hash" => self.hash(args),
            "zip" => self.zip(args),
            "unzip" => self.unzip(args),
            "type" => self.show_text(args),
            "echo" => {
                let text = self.expanded(&text);
                self.print(text);
                Ok(())
            }
            "more" => self.more(args),
            "head" => self.part_of_text(args, true),
            "tail" => self.part_of_text(args, false),
            "find" => self.find_text(args),
            "findstr" => self.find_pattern(args),
            "sort" => self.sort(args),
            "wc" => self.count(args),
            "fc" => self.compare(args),
            "cls" => self.tell(Event::Clear),
            "exit" => self.tell(Event::Exit),
            "ver" | "hostname" | "whoami" | "systeminfo" | "uptime" | "date" | "time" => {
                self.about(info.names[0], args)
            }
            "set" => self.set(&self.expanded(&text)),
            "history" => self.history(args),
            "title" => self.title(&self.expanded(&text)),
            "color" => self.color(args),
            "tasklist" => self.list_tasks(),
            "taskkill" => self.end_tasks(args),
            "shutdown" => self.shut_down(args),
            "restart" => self.tell(Event::Ask(Request::Restart)),
            "ipconfig" => self.ipconfig(),
            "ping" => self.ping(args),
            "nslookup" => self.look_up(args),
            "curl" => self.curl(args),
            "netstat" => self.list_servers(),
            "notepad" => self.notepad(args),
            "start" => self.start(args),
            "git" => self.git(args),
            "pnpm" => self.pnpm(args),
            other => Err(format!("{other}: not available.")),
        }
    }

    fn root(&self) -> &Path {
        &self.machine.root
    }

    fn tell(&mut self, event: Event) -> Outcome {
        (self.emit)(event);
        Ok(())
    }

    /// Writes to the terminal, or to the next command or file. Errors always go to the terminal.
    fn line(&mut self, style: Style, text: impl Into<String>) {
        let text = text.into();
        match &mut self.output {
            Some(output) if style != Style::Error => {
                output.bytes += text.len() as u64 + 2;
                output.full |= output.bytes > TEXT_LIMIT;
                if !output.full {
                    output.lines.push(text);
                }
            }
            _ => (self.emit)(Event::Line(style, text)),
        }
    }

    fn print(&mut self, text: impl Into<String>) {
        self.line(Style::Normal, text);
    }

    /// A remark that is not part of the output.
    fn note(&mut self, text: impl Into<String>) {
        (self.emit)(Event::Line(Style::Dim, text.into()));
    }

    fn path(&self, input: &str) -> Result<VPath, String> {
        let path = self.cwd.join(input);
        path.map_err(|e| format!("{input}: {e}"))
    }

    /// Finds the files that arguments mean. Patterns stand for all files that fit them.
    fn files(&self, args: &[String]) -> Result<Vec<VPath>, String> {
        self.items(args, false)
    }

    fn items(&self, args: &[String], folders_too: bool) -> Result<Vec<VPath>, String> {
        let mut found = Vec::new();
        for arg in args {
            if !fsops::has_wildcard(arg) {
                found.push(self.path(arg)?);
                continue;
            }
            let fitting = fsops::expand(self.root(), &self.cwd, arg);
            let mut fitting = fitting.map_err(|e| format!("{arg}: {e}"))?;
            fitting.retain(|(_, e)| folders_too || !e.is_dir);
            if fitting.is_empty() {
                return Err(format!("{arg}: nothing fits."));
            }
            found.extend(fitting.into_iter().map(|(path, _)| path));
        }
        Ok(found)
    }

    fn done<T>(&self, result: Result<T, FsError>) -> Result<T, String> {
        result.map_err(|e| e.to_string())
    }

    fn stop_if_cancelled(&self) -> Outcome {
        if self.job.is_cancelled() {
            return Err(FsError::Cancelled.to_string());
        }
        Ok(())
    }

    /// Replaces `%NAME%`. Unknown names stay as they are.
    fn expanded(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('%') {
            let after = &rest[start + 1..];
            let value = after
                .find('%')
                .and_then(|end| Some((self.variable(&after[..end])?, end)));
            out += &rest[..start];
            if let Some((value, end)) = value {
                out += &value;
                rest = &after[end + 1..];
            } else {
                out.push('%');
                rest = after;
            }
            if out.len() as u64 > TEXT_LIMIT {
                break;
            }
        }
        out + rest
    }

    fn variable(&self, name: &str) -> Option<String> {
        let name = name.to_uppercase();
        let own = self.env.variables.get(&name).cloned();
        own.or_else(|| match name.as_str() {
            "CD" => Some(self.cwd.to_string()),
            "USERNAME" => Some(self.machine.user.clone()),
            "COMPUTERNAME" => Some(crate::network::PC_NAME.to_uppercase()),
            _ => None,
        })
    }
}

fn wrong_use(name: &str) -> String {
    let usage = help::find(name).map_or("", |c| c.usage);
    format!("Usage: {name} {usage}\nSee examples with: help {name}")
}

/// These start other programs, change windows or wait for a key.
fn is_text_command(name: &str) -> bool {
    let special = [
        "git", "pnpm", "start", "notepad", "shutdown", "restart", "exit", "cls",
    ];
    // An unknown name gets a better message later.
    help::find(name).is_none_or(|c| !special.contains(&c.names[0]))
}

fn reads_input(name: &str) -> bool {
    let readers = ["more", "head", "tail", "find", "findstr", "sort", "wc"];
    help::find(name).is_none_or(|c| readers.contains(&c.names[0]))
}

/// Separates known flags from the rest. Unknown words count as the rest.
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
            ' ' | '>' | '|' | '&' if !quoted => start = i + c.len_utf8(),
            _ => {}
        }
    }
    let (before, word) = line.split_at(start);
    let word = word.replace('"', "");
    // A command also starts after `|` and `&&`.
    if before.trim().is_empty() || before.trim_end().ends_with(['|', '&']) {
        let typed = word.to_lowercase();
        let names = help::COMMANDS.iter().map(|c| c.names[0]);
        return names
            .filter(|n| n.starts_with(&typed))
            .map(|n| format!("{before}{n} "))
            .collect();
    }
    let split = word.rfind(['\\', '/']).map_or(0, |i| i + 1);
    let (folder, prefix) = word.split_at(split);
    let prefix = prefix.to_lowercase();
    let command = before.rsplit(['|', '&']).next().unwrap_or_default();
    let command = command.split_whitespace().next().unwrap_or_default();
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
#[path = "shell_tests.rs"]
mod tests;
