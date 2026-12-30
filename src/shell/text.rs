//! Commands that show, search and compare text.

use super::{Event, More, Outcome, Shell, Style, TEXT_LIMIT, split_flags, wrong_use};
use crate::fsops::{self, FsError};
use crate::text::{self, Change, Matcher};
use crate::vpath::VPath;
use std::io::{Read, Seek, SeekFrom};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::Duration;

/// Some lines and the file they come from, or none if they come from a pipe.
struct Source {
    name: Option<String>,
    lines: Vec<String>,
}

/// The largest text that is shown whole.
const SHOWN: u64 = 1 << 20;

impl Shell<'_> {
    pub(super) fn show_text(&mut self, args: &[String]) -> Outcome {
        if args.is_empty() {
            return Err(wrong_use("type"));
        }
        let files = self.files(args)?;
        for path in &files {
            self.stop_if_cancelled()?;
            if files.len() > 1 {
                self.line(Style::Dim, path.to_string());
            }
            if self.output.is_some() {
                for line in self.lines_of(path)? {
                    self.print(line);
                }
                continue;
            }
            let text = fsops::read_text(self.root(), path, SHOWN);
            let (text, longer) = text.map_err(|e| format!("{path}: {e}"))?;
            for line in text.lines() {
                self.print(line);
            }
            if longer {
                self.note("Only the first 1 MB is shown.");
            }
        }
        Ok(())
    }

    fn lines_of(&self, path: &VPath) -> Result<Vec<String>, String> {
        let text = fsops::read_text(self.root(), path, TEXT_LIMIT);
        let (text, longer) = text.map_err(|e| format!("{path}: {e}"))?;
        if longer {
            return Err(format!(
                "{path}: The file is too large. The limit is 16 MB."
            ));
        }
        Ok(text.lines().map(str::to_owned).collect())
    }

    /// What a command works with: its files, or the pipe if there are none.
    fn sources(&mut self, name: &str, files: &[String]) -> Result<Vec<Source>, String> {
        if files.is_empty() {
            let lines = self.input.take().ok_or_else(|| wrong_use(name))?;
            return Ok(vec![Source { name: None, lines }]);
        }
        let read = |path: &VPath| {
            Ok(Source {
                name: Some(path.to_string()),
                lines: self.lines_of(path)?,
            })
        };
        self.files(files)?.iter().map(read).collect()
    }

    pub(super) fn more(&mut self, args: &[String]) -> Outcome {
        let sources = self.sources("more", args)?;
        let mut lines = sources.into_iter().flat_map(|s| s.lines).peekable();
        // Without a window there is nobody to press a key.
        let window = self.env.rows.filter(|_| self.output.is_none());
        let page = window.map_or(usize::MAX, |rows| rows.max(2) - 1);
        let mut room = page;
        while let Some(line) = lines.next() {
            self.print(line);
            room -= 1;
            if room > 0 || lines.peek().is_none() {
                continue;
            }
            room = match self.wait_for_key(lines.size_hint().0)? {
                More::Page => page,
                More::Line => 1,
                More::Quit => return Ok(()),
            };
        }
        Ok(())
    }

    fn wait_for_key(&mut self, left: usize) -> Result<More, String> {
        let (send, key) = sync_channel(1);
        (self.emit)(Event::More(left, send));
        loop {
            self.stop_if_cancelled()?;
            match key.recv_timeout(Duration::from_millis(30)) {
                Ok(key) => return Ok(key),
                Err(RecvTimeoutError::Timeout) => {}
                // The window is gone.
                Err(RecvTimeoutError::Disconnected) => return Ok(More::Quit),
            }
        }
    }

    /// `head` and `tail`. Of long files they only read the part they need.
    pub(super) fn part_of_text(&mut self, args: &[String], start: bool) -> Outcome {
        let name = if start { "head" } else { "tail" };
        let (count, files) =
            count_option(args, &["-n", "/n"], 10).ok_or_else(|| wrong_use(name))?;
        let sources = if files.is_empty() {
            self.sources(name, &[])?
        } else {
            let read = |path: &VPath| {
                let lines = self
                    .edge_of(path, start)
                    .map_err(|e| format!("{path}: {e}"))?;
                Ok(Source {
                    name: Some(path.to_string()),
                    lines,
                })
            };
            let files = self.files(&files)?;
            files.iter().map(read).collect::<Result<_, String>>()?
        };
        let many = sources.len() > 1;
        for mut source in sources {
            if let Some(name) = source.name.filter(|_| many) {
                self.line(Style::Dim, name);
            }
            if start {
                source.lines.truncate(count);
            } else {
                let skipped = source.lines.len().saturating_sub(count);
                source.lines.drain(..skipped);
            }
            for line in source.lines {
                self.print(line);
            }
        }
        Ok(())
    }

    /// The lines in the first or last megabyte of a file.
    fn edge_of(&self, path: &VPath, start: bool) -> Result<Vec<String>, FsError> {
        let mut file = fsops::open(self.root(), path)?;
        let size = file.metadata()?.len();
        let cut = size > SHOWN;
        if cut && !start {
            file.seek(SeekFrom::Start(size - SHOWN))?;
        }
        let mut bytes = Vec::new();
        file.take(SHOWN).read_to_end(&mut bytes)?;
        if bytes.contains(&0) {
            return Err(FsError::Binary);
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
        // The line at the cut is not complete, unless it is the only one.
        if cut && lines.len() > 1 {
            if start {
                lines.pop();
            } else {
                lines.remove(0);
            }
        }
        Ok(lines)
    }

    pub(super) fn find_text(&mut self, args: &[String]) -> Outcome {
        let (flags, rest) = split_flags(args, &["/i", "/n", "/v", "/c"]);
        let (text, files) = rest.split_first().ok_or_else(|| wrong_use("find"))?;
        let matcher = Matcher::plain(text, flags.contains(&"/i"));
        let sources = self.sources("find", files)?;
        self.show_matches(sources, &matcher, &flags)
    }

    pub(super) fn find_pattern(&mut self, args: &[String]) -> Outcome {
        const FLAGS: &[&str] = &["-i", "-n", "-v", "-c", "-r", "/i", "/n", "/v", "/c", "/r"];
        // Several letters can share one dash, as in `-in`.
        let args: Vec<String> = args.iter().flat_map(|a| separate(a, "invcr")).collect();
        let (flags, rest) = split_flags(&args, FLAGS);
        let flags: Vec<&str> = flags
            .iter()
            .filter_map(|f| FLAGS[5..].iter().find(|k| k[1..] == f[1..]))
            .copied()
            .collect();
        let (pattern, files) = rest.split_first().ok_or_else(|| wrong_use("findstr"))?;
        let matcher = Matcher::pattern(pattern, flags.contains(&"/i"))
            .ok_or_else(|| format!("{pattern}: not a valid expression."))?;
        if flags.contains(&"/r") {
            return self.search_folder(files, &matcher, &flags);
        }
        let sources = self.sources("findstr", files)?;
        self.show_matches(sources, &matcher, &flags)
    }

    /// Searches every text file below a folder, one after another.
    fn search_folder(&mut self, args: &[String], matcher: &Matcher, flags: &[&str]) -> Outcome {
        let folder = self.path(args.first().map_or("", String::as_str))?;
        let root = self.machine.root.clone();
        let mut files = Vec::new();
        let result = fsops::walk(&root, &folder, &self.job.cancelled, &mut |path, entry| {
            if !entry.is_dir && !entry.is_link {
                files.push(path.clone());
            }
            Ok::<_, FsError>(true)
        });
        self.done(result)?;
        let (mut found, mut skipped) = (false, 0);
        for path in files {
            self.stop_if_cancelled()?;
            if self.output.as_ref().is_some_and(|o| o.full) {
                break;
            }
            let Ok((text, false)) = fsops::read_text(&root, &path, TEXT_LIMIT) else {
                skipped += 1;
                continue;
            };
            let source = Source {
                name: Some(path.to_string()),
                lines: text.lines().map(str::to_owned).collect(),
            };
            found |= self.show_matches_of(source, matcher, flags, true)?;
        }
        if skipped > 0 {
            self.note(format!("Files without readable text: {skipped}"));
        }
        if found { Ok(()) } else { Err(String::new()) }
    }

    fn show_matches(&mut self, sources: Vec<Source>, matcher: &Matcher, flags: &[&str]) -> Outcome {
        let many = sources.len() > 1;
        let mut found = false;
        for source in sources {
            found |= self.show_matches_of(source, matcher, flags, many)?;
        }
        // Nothing to say, but `&&` can tell the difference.
        if found { Ok(()) } else { Err(String::new()) }
    }

    fn show_matches_of(
        &mut self,
        source: Source,
        matcher: &Matcher,
        flags: &[&str],
        named: bool,
    ) -> Result<bool, String> {
        let has = |flag| flags.contains(&flag);
        let name = source.name.filter(|_| named);
        let name = name.map(|n| format!("{n}:")).unwrap_or_default();
        let mut count = 0;
        for (i, line) in source.lines.iter().enumerate() {
            if i % 1000 == 0 {
                self.stop_if_cancelled()?;
            }
            if matcher.matches(line) == has("/v") {
                continue;
            }
            count += 1;
            if has("/c") {
                continue;
            }
            let number = if has("/n") {
                format!("{}:", i + 1)
            } else {
                String::new()
            };
            self.print(format!("{name}{number}{line}"));
        }
        if has("/c") {
            self.print(format!("{name}{count}"));
        }
        Ok(count > 0)
    }

    pub(super) fn sort(&mut self, args: &[String]) -> Outcome {
        const FLAGS: &[&str] = &["/r", "/n", "/u", "-r", "-n", "-u"];
        let args: Vec<String> = args.iter().flat_map(|a| separate(a, "rnu")).collect();
        let (flags, files) = split_flags(&args, FLAGS);
        let has = |letter: &str| flags.iter().any(|f| &f[1..] == letter);
        let order = text::Order {
            reverse: has("r"),
            numeric: has("n"),
            unique: has("u"),
        };
        let sources = self.sources("sort", &files)?;
        let mut lines: Vec<_> = sources.into_iter().flat_map(|s| s.lines).collect();
        text::sort(&mut lines, order);
        for line in lines {
            self.print(line);
        }
        Ok(())
    }

    pub(super) fn count(&mut self, args: &[String]) -> Outcome {
        const FLAGS: &[&str] = &["-l", "-w", "-c"];
        let args: Vec<String> = args.iter().flat_map(|a| separate(a, "lwc")).collect();
        let (mut flags, files) = split_flags(&args, FLAGS);
        if flags.is_empty() {
            flags = FLAGS.to_vec();
        }
        let mut counted = Vec::new();
        if files.is_empty() {
            for source in self.sources("wc", &[])? {
                let words = source.lines.iter().map(|l| l.split_whitespace().count());
                let bytes = source.lines.iter().map(|l| l.len() + 2);
                counted.push((
                    [source.lines.len(), words.sum(), bytes.sum()],
                    String::new(),
                ));
            }
        }
        for path in self.files(&files)? {
            self.stop_if_cancelled()?;
            let text = fsops::read_text(self.root(), &path, TEXT_LIMIT);
            let (text, longer) = text.map_err(|e| format!("{path}: {e}"))?;
            if longer {
                return Err(format!(
                    "{path}: The file is too large. The limit is 16 MB."
                ));
            }
            let numbers = [
                text.lines().count(),
                text.split_whitespace().count(),
                text.len(),
            ];
            counted.push((numbers, path.to_string()));
        }
        for (numbers, name) in counted {
            let mut line = String::new();
            for (flag, number) in FLAGS.iter().zip(numbers) {
                if flags.contains(flag) {
                    line += &format!("{number:>8}");
                }
            }
            self.print(format!("{line}  {name}").trim().to_owned());
        }
        Ok(())
    }

    pub(super) fn compare(&mut self, args: &[String]) -> Outcome {
        let [a, b] = args else {
            return Err(wrong_use("fc"));
        };
        let (a, b) = (self.path(a)?, self.path(b)?);
        let (old, new) = match (self.lines_of(&a), self.lines_of(&b)) {
            (Ok(old), Ok(new)) => (old, new),
            _ => return self.compare_bytes(&a, &b),
        };
        let old: Vec<&str> = old.iter().map(String::as_str).collect();
        let new: Vec<&str> = new.iter().map(String::as_str).collect();
        if old == new {
            self.print("The files have the same text.");
            return Ok(());
        }
        let (mut old_line, mut new_line) = (0, 0);
        let mut after_same = true;
        for change in text::diff(&old, &new) {
            let line = match change {
                Change::Same(_) => {
                    (old_line, new_line) = (old_line + 1, new_line + 1);
                    after_same = true;
                    continue;
                }
                Change::Removed(line) => format!("- {line}"),
                Change::Added(line) => format!("+ {line}"),
            };
            if std::mem::take(&mut after_same) {
                let place = format!("Line {} / {}", old_line + 1, new_line + 1);
                self.line(Style::Dim, place);
            }
            if line.starts_with('-') {
                old_line += 1;
            } else {
                new_line += 1;
            }
            self.print(line);
        }
        Err(String::new())
    }

    /// For files that are not text, or too large.
    fn compare_bytes(&mut self, a: &VPath, b: &VPath) -> Outcome {
        let open = |path: &VPath| {
            let file = fsops::open(self.root(), path).map_err(|e| format!("{path}: {e}"))?;
            Ok::<_, String>(std::io::BufReader::with_capacity(1 << 20, file))
        };
        let (mut a, mut b) = (open(a)?, open(b)?);
        let (mut one, mut two) = (vec![0; 1 << 16], vec![0; 1 << 16]);
        loop {
            self.stop_if_cancelled()?;
            let read = |from: &mut dyn Read, to: &mut [u8]| {
                let mut filled = 0;
                while filled < to.len() {
                    match from.read(&mut to[filled..]) {
                        Ok(0) => break,
                        Ok(count) => filled += count,
                        Err(e) => return Err(crate::messages::io_error(&e)),
                    }
                }
                Ok(filled)
            };
            let (n, m) = (read(&mut a, &mut one)?, read(&mut b, &mut two)?);
            if one[..n] != two[..m] {
                self.print("The files are different.");
                return Err(String::new());
            }
            if n == 0 {
                self.print("The files are identical.");
                return Ok(());
            }
        }
    }
}

/// Splits `-in` into `-i` and `-n` if all its letters are known.
fn separate(arg: &str, known: &str) -> Vec<String> {
    match arg.strip_prefix('-') {
        Some(letters) if letters.len() > 1 && letters.chars().all(|c| known.contains(c)) => {
            letters.chars().map(|c| format!("-{c}")).collect()
        }
        _ => vec![arg.to_owned()],
    }
}

/// Reads options such as `-n 5`, `-n5` or `-5`. Returns the number and the other arguments.
pub(super) fn count_option(
    args: &[String],
    names: &[&str],
    default: usize,
) -> Option<(usize, Vec<String>)> {
    let mut count = default;
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let digits = arg.strip_prefix('-').filter(|d| d.parse::<usize>().is_ok());
        let glued = names.iter().find_map(|n| arg.strip_prefix(n));
        match (digits, glued) {
            (Some(digits), _) => count = digits.parse().ok()?,
            (None, Some("")) => count = args.next()?.parse().ok()?,
            (None, Some(number)) => count = number.parse().ok()?,
            (None, None) => rest.push(arg.clone()),
        }
    }
    Some((count, rest))
}
