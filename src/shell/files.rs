//! Commands for files and folders.

use super::{Outcome, Shell, Style, size, split_flags, wrong_use};
use crate::archive::{self, LIMITS};
use crate::fsops::{self, Delete, Entry, FsError, SortBy};
use crate::git::Progress;
use crate::vpath::{self, VPath};
use crate::{clock, help};
use sha2::{Digest, Sha256};
use std::io::Read;

impl Shell<'_> {
    pub(super) fn dir(&mut self, args: &[String]) -> Outcome {
        let (_, paths) = split_flags(args, &["-l", "-a", "-la", "-al"]);
        let wanted = paths.first().map_or("", String::as_str);
        let (title, entries) = if fsops::has_wildcard(wanted) {
            let found = fsops::expand(self.root(), &self.cwd, wanted);
            let found = found.map_err(|e| format!("{wanted}: {e}"))?;
            if found.is_empty() {
                return Err(format!("{wanted}: nothing fits."));
            }
            (wanted.to_owned(), found.into_iter().map(|f| f.1).collect())
        } else {
            let path = self.path(wanted)?;
            let mut entries = self.done(fsops::list(self.root(), &path))?;
            fsops::sort(&mut entries, SortBy::Name, false);
            (path.to_string(), entries)
        };
        self.line(Style::Dim, title);
        for e in &entries {
            self.stop_if_cancelled()?;
            self.print(dir_line(e));
        }
        let folders = entries.iter().filter(|e| e.is_dir).count();
        let bytes: u64 = entries.iter().map(|e| e.size).sum();
        let summary = format!(
            "Files: {}   Folders: {folders}   {}",
            entries.len() - folders,
            size(bytes)
        );
        self.line(Style::Dim, summary);
        Ok(())
    }

    pub(super) fn cd(&mut self, args: &[String]) -> Outcome {
        let Some(target) = args.first() else {
            let here = self.cwd.to_string();
            self.print(here);
            return Ok(());
        };
        let path = self.path(target)?;
        let real = vpath::resolve(self.root(), &path).map_err(|e| e.to_string())?;
        if !real.is_dir() {
            let e = if real.exists() {
                FsError::NotFolder
            } else {
                FsError::NotFound
            };
            return Err(format!("{target}: {e}"));
        }
        self.cwd = path.clone();
        self.tell(super::Event::Folder(path))
    }

    fn each(&self, args: &[String], action: impl Fn(&VPath) -> Result<(), FsError>) -> Outcome {
        for arg in args {
            let path = self.path(arg)?;
            action(&path).map_err(|e| format!("{arg}: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn make_folders(&mut self, args: &[String]) -> Outcome {
        if args.is_empty() {
            return Err(wrong_use("mkdir"));
        }
        self.each(args, |p| fsops::create_folder(self.root(), p))
    }

    pub(super) fn remove_folders(&mut self, args: &[String]) -> Outcome {
        let (flags, paths) = split_flags(args, &["/s", "/q"]);
        if paths.is_empty() {
            return Err(wrong_use("rmdir"));
        }
        let what = if flags.contains(&"/s") {
            Delete::Any
        } else {
            Delete::EmptyFolder
        };
        self.each(&paths, |p| {
            // `/s` is for folders; files are deleted with `del`.
            if what == Delete::Any && fsops::is_file(self.root(), p) {
                return Err(FsError::NotFolder);
            }
            fsops::delete(self.root(), p, what)
        })
    }

    pub(super) fn delete_files(&mut self, args: &[String]) -> Outcome {
        if args.is_empty() {
            return Err(wrong_use("del"));
        }
        // All patterns are read before anything is deleted.
        for path in self.files(args)? {
            self.stop_if_cancelled()?;
            fsops::delete(self.root(), &path, Delete::File).map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn touch(&mut self, args: &[String]) -> Outcome {
        if args.is_empty() {
            return Err(wrong_use("touch"));
        }
        for path in self.files(args)? {
            fsops::touch(self.root(), &path).map_err(|e| format!("{path}: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn copy(&mut self, args: &[String]) -> Outcome {
        self.transfer("copy", args, |s, from, to| {
            fsops::copy(s.root(), from, to, &s.job.cancelled)
        })
    }

    pub(super) fn rename_into(&mut self, args: &[String]) -> Outcome {
        self.transfer("move", args, |s, from, to| {
            fsops::rename(s.root(), from, to)
        })
    }

    fn transfer(
        &mut self,
        name: &str,
        args: &[String],
        action: impl Fn(&Self, &VPath, &VPath) -> Result<(), FsError>,
    ) -> Outcome {
        let [from, to] = args else {
            return Err(wrong_use(name));
        };
        let target = self.path(to)?;
        let into_folder = fsops::is_folder(self.root(), &target);
        if fsops::has_wildcard(from) && !into_folder {
            return Err(format!("{to}: {}", FsError::NotFolder));
        }
        for from in self.files(std::slice::from_ref(from))? {
            self.stop_if_cancelled()?;
            let mut to = target.clone();
            // Into an existing folder, the item keeps its name.
            if let Some(name) = from.name()
                && into_folder
                && !target.same_as(&from)
            {
                to = to.child(name).map_err(|e| e.to_string())?;
            }
            action(self, &from, &to).map_err(|e| format!("{from}: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn rename(&mut self, args: &[String]) -> Outcome {
        let [from, name] = args else {
            return Err(wrong_use("ren"));
        };
        let from = self.path(from)?;
        let folder = from.parent().unwrap_or_default();
        let to = folder.child(name).map_err(|e| e.to_string())?;
        self.done(fsops::rename(self.root(), &from, &to))
    }

    pub(super) fn tree(&mut self, args: &[String]) -> Outcome {
        let path = self.path(args.first().map_or("", String::as_str))?;
        self.done(fsops::list(self.root(), &path))?;
        self.print(path.to_string());
        self.branch(&path, "")
    }

    fn branch(&mut self, folder: &VPath, indent: &str) -> Outcome {
        self.stop_if_cancelled()?;
        let mut entries = self.done(fsops::list(self.root(), folder))?;
        fsops::sort(&mut entries, SortBy::Name, false);
        for (i, e) in entries.iter().enumerate() {
            let last = i + 1 == entries.len();
            let (elbow, bar) = if last {
                ("└── ", "    ")
            } else {
                ("├── ", "│   ")
            };
            self.print(format!("{indent}{elbow}{}", e.name));
            if e.is_dir
                && let Ok(child) = folder.child(&e.name)
            {
                self.branch(&child, &format!("{indent}{bar}"))?;
            }
        }
        Ok(())
    }

    pub(super) fn find_files(&mut self, args: &[String]) -> Outcome {
        const MOST: usize = 10_000;
        let [pattern] = args else {
            return Err(wrong_use("where"));
        };
        let command = help::find(&pattern.to_lowercase());
        if command.is_some() {
            self.print(format!("{pattern}: a command of PoofPC"));
        }
        let (root, folder) = (self.machine.root.clone(), self.cwd.clone());
        let cancel = &self.job.cancelled;
        let mut found = Vec::new();
        let result = fsops::walk(&root, &folder, cancel, &mut |path, entry| {
            if crate::text::fits(pattern, &entry.name) && found.len() < MOST {
                found.push(path.to_string());
            }
            Ok::<_, FsError>(true)
        });
        let count = found.len();
        for path in found {
            self.print(path);
        }
        self.done(result)?;
        if count == MOST {
            self.note(format!("Only the first {MOST} are shown."));
        }
        if count == 0 && command.is_none() {
            return Err(format!("{pattern}: nothing fits."));
        }
        Ok(())
    }

    pub(super) fn attributes(&mut self, args: &[String]) -> Outcome {
        const LETTERS: [(u32, char); 5] = [
            (0x20, 'A'),
            (0x4, 'S'),
            (0x2, 'H'),
            (0x1, 'R'),
            (0x400, 'L'),
        ];
        if args.iter().any(|a| a.starts_with(['+', '-'])) {
            return Err("Attributes can only be viewed.".to_owned());
        }
        let all = ["*".to_owned()];
        let args = if args.is_empty() { &all[..] } else { args };
        for path in self.items(args, true)? {
            self.stop_if_cancelled()?;
            let set = fsops::attributes(self.root(), &path).map_err(|e| format!("{path}: {e}"))?;
            let letters = LETTERS.map(|(bit, letter)| if set & bit != 0 { letter } else { ' ' });
            self.print(format!("{}  {path}", String::from_iter(letters)));
        }
        Ok(())
    }

    pub(super) fn hash(&mut self, args: &[String]) -> Outcome {
        if args.is_empty() {
            return Err(wrong_use("hash"));
        }
        for path in self.files(args)? {
            let hash = self.sha256(&path).map_err(|e| format!("{path}: {e}"))?;
            self.print(format!("{hash}  {}", path.name().unwrap_or_default()));
        }
        Ok(())
    }

    fn sha256(&self, path: &VPath) -> Result<String, FsError> {
        let mut file = fsops::open(self.root(), path)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 1 << 20];
        loop {
            if self.job.is_cancelled() {
                return Err(FsError::Cancelled);
            }
            let count = file.read(&mut buffer)?;
            if count == 0 {
                let hash = hash.finalize();
                return Ok(hash.iter().map(|b| format!("{b:02x}")).collect());
            }
            hash.update(&buffer[..count]);
        }
    }

    pub(super) fn zip(&mut self, args: &[String]) -> Outcome {
        let Some((out, items)) = args.split_first().filter(|(_, items)| !items.is_empty()) else {
            return Err(wrong_use("zip"));
        };
        let out = self.path(out)?;
        let items = self.items(items, true)?;
        let (root, cancel) = (&self.machine.root, &self.job.cancelled);
        let mut report = reporter(&mut *self.emit, "Packing");
        let packed = archive::zip(root, &items, &out, &LIMITS, cancel, &mut report);
        drop(report);
        let packed = packed.map_err(|e| e.to_string())?;
        self.print(format!("Files: {}   {}", packed.files, size(packed.bytes)));
        if packed.left_out > 0 {
            self.note(format!(
                "Links and .git folders left out: {}",
                packed.left_out
            ));
        }
        Ok(())
    }

    pub(super) fn unzip(&mut self, args: &[String]) -> Outcome {
        let (from, to) = match args {
            [from] => (from, None),
            [from, to] => (from, Some(self.path(to)?)),
            _ => return Err(wrong_use("unzip")),
        };
        let from = self.path(from)?;
        let to = match to {
            Some(to) => to,
            None => {
                let name = from.name().unwrap_or_default();
                let stem = name.rfind('.').filter(|&i| i > 0).map(|i| &name[..i]);
                let stem = stem.ok_or("Write the name of the new folder too.")?;
                self.cwd.child(stem).map_err(|e| e.to_string())?
            }
        };
        let (root, cancel) = (&self.machine.root, &self.job.cancelled);
        let mut report = reporter(&mut *self.emit, "Unpacking");
        let unpacked = archive::unzip(root, &from, &to, &LIMITS, cancel, &mut report);
        drop(report);
        let unpacked = unpacked.map_err(|e| e.to_string())?;
        let bytes = size(unpacked.bytes);
        self.print(format!("Files: {}   {bytes}   in {to}", unpacked.files));
        Ok(())
    }
}

/// Turns amounts into progress for the terminal, only when the percentage changes.
pub(super) fn reporter<'a>(
    emit: &'a mut dyn FnMut(super::Event),
    label: &'a str,
) -> impl FnMut(u64, u64) + 'a {
    let mut shown = None;
    move |done, total| {
        let percent = (done * 100).checked_div(total).unwrap_or(100).min(100) as u8;
        if shown.replace(percent) != Some(percent) {
            emit(super::Event::Progress(Progress {
                label: label.to_owned(),
                percent,
            }));
        }
    }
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
