//! Commands that open PoofPC's own apps, and the two that start programs of the real PC.

use super::{Event, Outcome, Request, Shell, Style, wrong_use};
use crate::fsops::FsError;
use crate::messages::io_error;
use crate::vpath::{self, VPath};
use crate::{git, network, pnpm};

impl Shell<'_> {
    pub(super) fn notepad(&mut self, args: &[String]) -> Outcome {
        let file = match args {
            [] => None,
            [file] => Some(self.file_to_edit(file)?),
            _ => return Err(wrong_use("notepad")),
        };
        self.tell(Event::Ask(Request::Edit(file)))
    }

    /// It does not have to exist yet.
    fn file_to_edit(&self, name: &str) -> Result<VPath, String> {
        let path = self.path(name)?;
        let real = vpath::resolve(self.root(), &path).map_err(|e| format!("{name}: {e}"))?;
        if real.is_dir() {
            return Err(format!("{name}: {}", FsError::IsFolder));
        }
        Ok(path)
    }

    pub(super) fn start(&mut self, args: &[String]) -> Outcome {
        let [what] = args else {
            return Err(wrong_use("start"));
        };
        let lower = what.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            if network::parse_url(what).is_none() {
                return Err(format!("{what}: this is not a valid web address."));
            }
            return self.tell(Event::Ask(Request::OpenPage(what.clone())));
        }
        let path = self.path(what)?;
        let real = vpath::resolve(self.root(), &path).map_err(|e| format!("{what}: {e}"))?;
        if real.is_dir() {
            self.tell(Event::Ask(Request::OpenFolder(path)))
        } else if real.is_file() {
            self.tell(Event::Ask(Request::Edit(Some(path))))
        } else {
            Err(format!("{what}: {}", FsError::NotFound))
        }
    }

    pub(super) fn git(&mut self, args: &[String]) -> Outcome {
        let request = git::filter(args).map_err(|e| e.to_string())?;
        let Some(exe) = &self.machine.git else {
            return Err(
                "Git is not installed on this PC. Get it at https://git-scm.com".to_owned(),
            );
        };
        let low_disk = "Warning: less than 2 GB of disk space left.".to_owned();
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
                    self.print("Clone finished.");
                }
                Ok(())
            }
            Err(git::RunError::Failed) => Err("Git reported an error.".to_owned()),
            Err(git::RunError::Cancelled) => Err(match request {
                git::Request::Clone(_) => "Cancelled. The partial clone was deleted.".to_owned(),
                git::Request::Other(_) => FsError::Cancelled.to_string(),
            }),
            Err(git::RunError::Fs(e)) => Err(e.to_string()),
            Err(git::RunError::Io(e)) => Err(io_error(&e)),
        }
    }

    pub(super) fn pnpm(&mut self, args: &[String]) -> Outcome {
        let args = pnpm::filter(args).map_err(|e| e.to_string())?;
        let emit = &mut *self.emit;
        let result = pnpm::run(
            &self.machine.root,
            &self.cwd,
            &args,
            self.machine.git.as_deref(),
            self.job,
            &mut |o| {
                emit(match o {
                    pnpm::Output::Line(l) => Event::Line(Style::Normal, l),
                    pnpm::Output::ErrorLine(l) => Event::Line(Style::Dim, l),
                    pnpm::Output::Server(address) => Event::Server(address),
                });
            },
        );
        result.map_err(|e| e.to_string())
    }
}
