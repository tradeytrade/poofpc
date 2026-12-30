//! Commands about this pretend PC. They never ask the real one for its name, user or hardware.

use super::{Event, Outcome, Request, Shell, Style, size, split_flags, wrong_use};
use crate::clock;
use crate::help::{self, COMMANDS, Command, GROUPS};
use crate::network::PC_NAME;
use crate::processes::{Kind, Process, SYSTEM_ID};
use std::time::SystemTime;

const VERSION: &str = concat!("PoofPC ", env!("CARGO_PKG_VERSION"));

impl Shell<'_> {
    pub(super) fn help(&mut self, args: &[String]) -> Outcome {
        if let Some(name) = args.first() {
            let name = name.to_lowercase();
            let Some(command) = help::find(&name) else {
                let tip = help::closest(&name).map(|n| format!(" Did you mean {n}?"));
                let tip = tip.unwrap_or_default();
                return Err(format!("{name}: unknown command.{tip}"));
            };
            return self.explain(command);
        }
        for (group, title) in GROUPS {
            self.line(Style::Input, *title);
            for command in COMMANDS.iter().filter(|c| c.group == *group) {
                let name = command.names[0];
                self.print(format!("  {name:<12}{}", command.summary));
            }
        }
        for tip in [
            "help <command> or <command> /? explains one command with examples.",
            "a | b hands the text of a to b, a && b runs b if a worked, and > file saves the text.",
            "Tab completes names, Up and Down recall commands, Ctrl+C cancels.",
        ] {
            self.line(Style::Dim, tip);
        }
        Ok(())
    }

    pub(super) fn explain(&mut self, command: &Command) -> Outcome {
        let (name, aliases) = (command.names[0], &command.names[1..]);
        self.print(format!("{}.", command.summary));
        self.print(format!("Usage: {name} {}", command.usage).trim_end());
        for detail in command.details {
            self.print(format!("  {detail}"));
        }
        if !aliases.is_empty() {
            self.print(format!("Also called: {}", aliases.join(", ")));
        }
        self.line(Style::Dim, "Examples:");
        for example in command.examples {
            self.print(format!("  {example}"));
        }
        Ok(())
    }

    pub(super) fn about(&mut self, what: &str, args: &[String]) -> Outcome {
        if !args.is_empty() {
            return Err(match what {
                "date" | "time" => format!("The {what} can only be viewed."),
                _ => wrong_use(what),
            });
        }
        let now = clock::date_time(SystemTime::now());
        let (date, time) = now.split_once(' ').unwrap_or_default();
        let user = &self.machine.user;
        let lines = match what {
            "ver" => vec![VERSION.to_owned()],
            "hostname" => vec![PC_NAME.to_owned()],
            "whoami" => vec![format!(r"{PC_NAME}\{user}")],
            "date" => vec![date.to_owned()],
            "time" => vec![time.to_owned()],
            "uptime" => vec![self.uptime()],
            _ => {
                let line = |name: &str, value: &str| format!("{name:<18}{value}");
                vec![
                    line("Name", PC_NAME),
                    line("User", user),
                    line("System", VERSION),
                    line("Up for", &self.uptime()),
                    line("Processor", "Puff One, 2 cores at 1.0 GHz (simulated)"),
                    line("Memory", "4.0 GB (simulated)"),
                    line("Graphics", "Puff Graphics (simulated)"),
                    line("Network", &format!("{} (simulated)", self.machine.address)),
                    "The hardware is invented. Your real PC is not shown.".to_owned(),
                ]
            }
        };
        for line in lines {
            self.print(line);
        }
        Ok(())
    }

    fn uptime(&self) -> String {
        let seconds = self.machine.started.elapsed().as_secs();
        let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
        format!("{hours}:{minutes:02}:{:02}", seconds % 60)
    }

    pub(super) fn set(&mut self, text: &str) -> Outcome {
        const MOST: usize = 100;
        const LONGEST_NAME: usize = 50;
        const LONGEST_VALUE: usize = 4096;
        let text = text.trim_matches('"');
        let Some((name, value)) = text.split_once('=') else {
            let wanted = text.trim().to_uppercase();
            let mut names = vec!["CD", "COMPUTERNAME", "USERNAME"];
            names.extend(self.env.variables.keys().map(String::as_str));
            names.sort_unstable();
            names.dedup();
            names.retain(|n| n.starts_with(&wanted));
            let lines: Vec<_> = names
                .iter()
                .filter_map(|n| Some(format!("{n}={}", self.variable(n)?)))
                .collect();
            if lines.is_empty() {
                return Err(format!("{wanted}: there is no variable with that name."));
            }
            lines.into_iter().for_each(|l| self.print(l));
            return Ok(());
        };
        let name = name.trim().to_uppercase();
        let plain = |c: char| c.is_alphanumeric() || c == '_';
        if name.is_empty() || !name.chars().all(plain) || name.chars().count() > LONGEST_NAME {
            return Err("Use letters, digits and _ in the name, 50 at most.".to_owned());
        }
        if value.len() > LONGEST_VALUE {
            return Err("The value is too long.".to_owned());
        }
        if value.is_empty() {
            self.env.variables.remove(&name);
            return self.tell(Event::Variable(name, None));
        }
        if self.env.variables.len() >= MOST && !self.env.variables.contains_key(&name) {
            return Err(format!("There are already {MOST} variables."));
        }
        self.env.variables.insert(name.clone(), value.to_owned());
        self.tell(Event::Variable(name, Some(value.to_owned())))
    }

    pub(super) fn history(&mut self, args: &[String]) -> Outcome {
        match args {
            [] => {
                for (i, line) in std::mem::take(&mut self.env.history).iter().enumerate() {
                    self.print(format!("{:>5}  {line}", i + 1));
                }
                Ok(())
            }
            [flag] if flag == "/c" || flag == "-c" => self.tell(Event::ForgetHistory),
            _ => Err(wrong_use("history")),
        }
    }

    pub(super) fn title(&mut self, text: &str) -> Outcome {
        const LONGEST: usize = 60;
        let plain = text.chars().filter(|c| !c.is_control());
        let title: String = plain.take(LONGEST).collect();
        self.tell(Event::Title(Some(title).filter(|t| !t.is_empty())))
    }

    pub(super) fn color(&mut self, args: &[String]) -> Outcome {
        let colors = match args {
            [] => None,
            [both] => {
                let digits: Vec<_> = both.chars().map(|c| c.to_digit(16)).collect();
                let [Some(back), Some(text)] = digits[..] else {
                    return Err(wrong_use("color"));
                };
                if back == text {
                    return Err("The text would be invisible.".to_owned());
                }
                Some((back as u8, text as u8))
            }
            _ => return Err(wrong_use("color")),
        };
        self.tell(Event::Colors(colors))
    }

    fn processes(&self) -> Vec<Process> {
        self.machine.processes.lock().unwrap().clone()
    }

    pub(super) fn list_tasks(&mut self) -> Outcome {
        self.line(
            Style::Dim,
            format!(
                "{:<14}{:>7}  {:<9}{:>10}  About",
                "Name", "PID", "Kind", "Memory"
            ),
        );
        for p in self.processes() {
            let memory = p.usage().map_or("-".to_owned(), |u| size(u.memory));
            let (name, kind) = (&p.name, p.kind.name());
            self.print(
                format!("{name:<14}{:>7}  {kind:<9}{memory:>10}  {}", p.id, p.detail).trim_end(),
            );
        }
        self.line(
            Style::Dim,
            "Only what runs inside PoofPC. Windows are a part of poofpc.",
        );
        Ok(())
    }

    pub(super) fn end_tasks(&mut self, args: &[String]) -> Outcome {
        let (flags, rest) = split_flags(args, &["/f", "/t"]);
        let force = flags.contains(&"/f");
        let running = self.processes();
        let mut chosen: Vec<Process> = Vec::new();
        let mut rest = rest.iter();
        while let Some(arg) = rest.next() {
            let value = rest.next().ok_or_else(|| wrong_use("taskkill"))?;
            let id = value.parse::<u32>().ok();
            let fits = |p: &&Process| match arg.to_lowercase().as_str() {
                "/pid" => Some(p.id) == id,
                "/im" => crate::text::fits(value, &p.name) && p.kind != Kind::System,
                _ => false,
            };
            if !["/pid", "/im"].contains(&arg.to_lowercase().as_str()) {
                return Err(wrong_use("taskkill"));
            }
            if value.eq_ignore_ascii_case("poofpc") || id == Some(SYSTEM_ID) {
                return Err("PoofPC itself ends with shutdown.".to_owned());
            }
            let before = chosen.len();
            chosen.extend(running.iter().filter(fits).cloned());
            if chosen.len() == before {
                return Err(format!(
                    "{value}: nothing in PoofPC has that name or number. See tasklist."
                ));
            }
        }
        if chosen.is_empty() {
            return Err(wrong_use("taskkill"));
        }
        for p in chosen {
            self.print(format!("Ending {} ({}).", p.name, p.id));
            self.tell(Event::Ask(Request::End { id: p.id, force }))?;
        }
        Ok(())
    }

    pub(super) fn list_servers(&mut self) -> Outcome {
        let servers = self.processes();
        let servers: Vec<_> = servers.iter().filter(|p| p.kind == Kind::Server).collect();
        if servers.is_empty() {
            self.print("No server is running in PoofPC.");
            return Ok(());
        }
        self.line(
            Style::Dim,
            format!(
                "{:<7}{:<28}{:<11}{:>7}",
                "Proto", "Local address", "State", "PID"
            ),
        );
        for server in servers {
            let address = server.detail.split('/').nth(2).unwrap_or(&server.detail);
            self.print(format!(
                "{:<7}{address:<28}{:<11}{:>7}",
                "TCP", "LISTENING", server.id
            ));
        }
        Ok(())
    }

    pub(super) fn shut_down(&mut self, args: &[String]) -> Outcome {
        let request = match args {
            [] => Request::ShutDown,
            [flag] if flag.eq_ignore_ascii_case("/s") => Request::ShutDown,
            [flag] if flag.eq_ignore_ascii_case("/r") => Request::Restart,
            _ => return Err(wrong_use("shutdown")),
        };
        self.tell(Event::Ask(request))
    }
}
