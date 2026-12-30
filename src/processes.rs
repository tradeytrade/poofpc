//! What runs inside PoofPC: its windows, commands, servers and browser. Other programs of the real PC
//! never appear here, so they can neither be listed nor ended.

use crate::job::{self, Job, Usage};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// PoofPC itself. It ends by shutting down.
    System,
    App,
    Command,
    Server,
    Browser,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::System => "System",
            Kind::App => "App",
            Kind::Command => "Command",
            Kind::Server => "Server",
            Kind::Browser => "Browser",
        }
    }
}

#[derive(Clone)]
pub struct Process {
    /// PoofPC's own number, not one of Windows. It is never used twice.
    pub id: u32,
    pub name: String,
    pub detail: String,
    pub kind: Kind,
    /// The programs of a command.
    pub job: Weak<Job>,
}

/// The current list. The app keeps it up to date and the terminal reads it.
pub type Processes = Arc<Mutex<Vec<Process>>>;

pub const SYSTEM_ID: u32 = 4;

pub fn new_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1000);
    NEXT.fetch_add(4, Ordering::Relaxed)
}

impl Process {
    pub fn new(id: u32, kind: Kind, name: &str, detail: &str) -> Self {
        const LONGEST: usize = 200;
        Self {
            id,
            name: name.to_owned(),
            detail: detail.chars().take(LONGEST).collect(),
            kind,
            job: Weak::new(),
        }
    }

    /// What it uses, or nothing for a window or a built-in command, which are a part of PoofPC itself. A
    /// server belongs to its command. Asks Windows, so not for the UI thread.
    pub fn usage(&self) -> Option<Usage> {
        match self.kind {
            Kind::System => Some(job::own_usage()),
            Kind::Browser => Some(job::browser_usage()),
            Kind::Command => {
                let used = self.job.upgrade()?.usage();
                (used != Usage::default()).then_some(used)
            }
            Kind::App | Kind::Server => None,
        }
    }
}
