//! The only thing that survives closing: a few preferences in `%LOCALAPPDATA%\PoofPC\settings.json`.
//! They never contain paths, addresses, history or anything else from a session.

use crate::session::real_dir;
use crate::vpath::is_reparse_point;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

pub const DEFAULT_USER: &str = "guest";
pub const LONGEST_USER: usize = 20;
const FILE: &str = "settings.json";
const TEMPORARY: &str = "settings.json.tmp";

/// The apps of PoofPC. Their names in the file must never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Terminal,
    Files,
    Browser,
    Notepad,
    Clone,
    Tasks,
    Settings,
    About,
}

impl Program {
    pub const ALL: [Program; 8] = [
        Program::Terminal,
        Program::Files,
        Program::Browser,
        Program::Notepad,
        Program::Clone,
        Program::Tasks,
        Program::Settings,
        Program::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Program::Terminal => "Terminal",
            Program::Files => "Files",
            Program::Browser => "Browser",
            Program::Notepad => "Notepad",
            Program::Clone => "Clone a repo",
            Program::Tasks => "Task manager",
            Program::Settings => "Settings",
            Program::About => "About",
        }
    }

    /// The name in `tasklist` and in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Program::Terminal => "terminal",
            Program::Files => "files",
            Program::Browser => "browser",
            Program::Notepad => "notepad",
            Program::Clone => "clone",
            Program::Tasks => "taskmgr",
            Program::Settings => "settings",
            Program::About => "about",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wallpaper {
    Puff,
    Dunes,
    Night,
    Waves,
    Grid,
    Plain,
}

impl Wallpaper {
    pub const ALL: [Wallpaper; 6] = [
        Wallpaper::Puff,
        Wallpaper::Dunes,
        Wallpaper::Night,
        Wallpaper::Waves,
        Wallpaper::Grid,
        Wallpaper::Plain,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Wallpaper::Puff => "Puff",
            Wallpaper::Dunes => "Dunes",
            Wallpaper::Night => "Night",
            Wallpaper::Waves => "Waves",
            Wallpaper::Grid => "Grid",
            Wallpaper::Plain => "Plain",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Mint,
    Sky,
    Lilac,
    Rose,
    Amber,
    Silver,
}

impl Accent {
    pub const ALL: [Accent; 6] = [
        Accent::Mint,
        Accent::Sky,
        Accent::Lilac,
        Accent::Rose,
        Accent::Amber,
        Accent::Silver,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Accent::Mint => "Mint",
            Accent::Sky => "Sky",
            Accent::Lilac => "Lilac",
            Accent::Rose => "Rose",
            Accent::Amber => "Amber",
            Accent::Silver => "Silver",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub user: String,
    /// Which apps have an icon on the desktop, are pinned to the taskbar, and open at the start.
    pub desktop: Vec<Program>,
    pub taskbar: Vec<Program>,
    pub startup: Vec<Program>,
    pub wallpaper: Wallpaper,
    pub accent: Accent,
}

impl Default for Settings {
    fn default() -> Self {
        use Program::*;
        Self {
            user: DEFAULT_USER.to_owned(),
            desktop: vec![Terminal, Files, Browser, Notepad, Clone, Settings],
            taskbar: vec![Terminal, Files, Browser, Clone],
            startup: Vec::new(),
            wallpaper: Wallpaper::Puff,
            accent: Accent::Mint,
        }
    }
}

/// Letters, digits, spaces, `-`, `_` and `.`, but no space or dot at the ends.
pub fn is_valid_user(name: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || " -_.".contains(c);
    let edge = |c: char| c == ' ' || c == '.';
    (1..=LONGEST_USER).contains(&name.chars().count())
        && name.chars().all(plain)
        && !name.starts_with(edge)
        && !name.ends_with(edge)
}

impl Settings {
    /// Everything that is missing or makes no sense gets its default.
    fn from_text(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or_default();
        let default = Self::default();
        let text = |key: &str| value[key].as_str();
        let programs = |key: &str, default: Vec<Program>| {
            let Some(chosen) = value[key].as_array() else {
                return default;
            };
            let is_chosen = |p: &Program| chosen.iter().any(|c| c.as_str() == Some(p.key()));
            Program::ALL.into_iter().filter(is_chosen).collect()
        };
        let same = |a: &str, b: Option<&str>| b.is_some_and(|b| a.eq_ignore_ascii_case(b));
        let mut wallpapers = Wallpaper::ALL.into_iter();
        let mut accents = Accent::ALL.into_iter();
        Self {
            user: text("user")
                .filter(|name| is_valid_user(name))
                .map_or(default.user, str::to_owned),
            desktop: programs("desktop", default.desktop),
            taskbar: programs("taskbar", default.taskbar),
            startup: programs("startup", default.startup),
            wallpaper: wallpapers
                .find(|w| same(w.name(), text("wallpaper")))
                .unwrap_or(default.wallpaper),
            accent: accents
                .find(|a| same(a.name(), text("accent")))
                .unwrap_or(default.accent),
        }
    }

    fn to_text(&self) -> String {
        let keys = |programs: &[Program]| programs.iter().map(|p| p.key()).collect::<Vec<_>>();
        let value = json!({
            "user": self.user,
            "desktop": keys(&self.desktop),
            "taskbar": keys(&self.taskbar),
            "startup": keys(&self.startup),
            "wallpaper": self.wallpaper.name(),
            "accent": self.accent.name(),
        });
        format!("{value:#}")
    }
}

/// Reads and writes the file. Without a folder, nothing is kept.
#[derive(Default)]
pub struct Store {
    folder: Option<PathBuf>,
    writer: Option<(Sender<Settings>, JoinHandle<()>)>,
}

impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder: Some(folder),
            writer: None,
        }
    }

    /// A missing, damaged or linked file gives the defaults.
    pub fn load(&self) -> Settings {
        let folder = self.folder.as_deref();
        let text = folder.and_then(|f| read(f).ok()).unwrap_or_default();
        Settings::from_text(&text)
    }

    /// Writes in the background. Only the newest of several quick changes matters.
    pub fn save(&mut self, settings: &Settings) {
        let Some(folder) = &self.folder else { return };
        let (sender, _) = self.writer.get_or_insert_with(|| {
            let folder = folder.clone();
            let (sender, changes) = channel::<Settings>();
            let writer = std::thread::spawn(move || {
                while let Ok(first) = changes.recv() {
                    let newest = changes.try_iter().last().unwrap_or(first);
                    // Another PoofPC or an antivirus may be using the file for a moment.
                    for _ in 0..5 {
                        if write(&folder, &newest.to_text()).is_ok() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            });
            (sender, writer)
        });
        let _ = sender.send(settings.clone());
    }

    /// Waits until everything is written.
    pub fn finish(&mut self) {
        if let Some((sender, writer)) = self.writer.take() {
            drop(sender);
            let _ = writer.join();
        }
    }
}

fn read(folder: &Path) -> io::Result<String> {
    const LARGEST: u64 = 64 << 10;
    real_dir(folder)?;
    let path = folder.join(FILE);
    let meta = fs::symlink_metadata(&path)?;
    if is_reparse_point(&meta) || !meta.is_file() || meta.len() > LARGEST {
        return Err(io::Error::other("not a settings file"));
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(LARGEST)
        .read_to_string(&mut text)?;
    Ok(text)
}

/// Writes a new file and then puts it in place of the old one, so that there is always a whole one.
fn write(folder: &Path, text: &str) -> io::Result<()> {
    real_dir(folder)?;
    let temporary = folder.join(TEMPORARY);
    // One that a crash left behind. If it is a link, only the link goes.
    let _ = fs::remove_file(&temporary);
    let mut file = fs::File::create_new(&temporary)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, folder.join(FILE)));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::symlink_file;

    fn folder() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(tmp.path()).unwrap().join("PoofPC");
        fs::create_dir(&folder).unwrap();
        (tmp, folder)
    }

    fn custom() -> Settings {
        Settings {
            user: "Zoë-Ñ 7".to_owned(),
            desktop: vec![Program::Tasks],
            taskbar: vec![],
            startup: vec![Program::Terminal, Program::Notepad],
            wallpaper: Wallpaper::Waves,
            accent: Accent::Rose,
        }
    }

    #[test]
    fn settings_survive_and_leave_no_other_file() {
        let (_tmp, folder) = folder();
        let mut store = Store::new(folder.clone());
        assert_eq!(store.load(), Settings::default());
        // Reading creates nothing.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        for _ in 0..50 {
            store.save(&Settings::default());
        }
        store.save(&custom());
        store.finish();
        assert_eq!(Store::new(folder.clone()).load(), custom());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        store.save(&Settings::default());
        store.finish();
        assert_eq!(Store::new(folder).load(), Settings::default());
    }

    #[test]
    fn only_the_known_preferences_are_written() {
        let value: Value = serde_json::from_str(&custom().to_text()).unwrap();
        let keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        let known = [
            "accent",
            "desktop",
            "startup",
            "taskbar",
            "user",
            "wallpaper",
        ];
        assert_eq!(keys, known);
    }

    #[test]
    fn damaged_files_give_defaults_without_crashing() {
        let (_tmp, folder) = folder();
        let store = Store::new(folder.clone());
        let nested = "[".repeat(50_000);
        let large = format!("{{\"user\":\"big\",\"x\":\"{}\"}}", "x".repeat(100_000));
        let contents: [&[u8]; 9] = [
            b"",
            b"{",
            b"null",
            b"[]",
            b"\"text\"",
            b"\xff\xfe\x00",
            b"{\"user\": 5, \"desktop\": \"terminal\", \"accent\": [], \"wallpaper\": \"C:\\\\x.png\"}",
            nested.as_bytes(),
            large.as_bytes(),
        ];
        for content in contents {
            fs::write(folder.join(FILE), content).unwrap();
            let start = String::from_utf8_lossy(&content[..content.len().min(60)]);
            assert_eq!(store.load(), Settings::default(), "{start}");
        }
    }

    #[test]
    fn one_wrong_value_does_not_spoil_the_others() {
        let text = r#"{"user": "../x", "desktop": ["tasks", "taskmgr", "taskmgr", 7, "files"],
            "accent": "sky", "wallpaper": "nope", "extra": {"path": "C:\\secret"}}"#;
        let got = Settings::from_text(text);
        let want = Settings {
            desktop: vec![Program::Files, Program::Tasks],
            accent: Accent::Sky,
            ..Settings::default()
        };
        assert_eq!(got, want);
        assert!(!got.to_text().contains("secret"));
    }

    #[test]
    fn links_are_neither_read_nor_written_through() {
        let (tmp, folder) = folder();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join(FILE), custom().to_text()).unwrap();
        let before = fs::read(outside.join(FILE)).unwrap();

        // The PoofPC folder itself is a link.
        let link = tmp.path().join("link");
        junction::create(&outside, &link).unwrap();
        let mut store = Store::new(link);
        assert_eq!(store.load(), Settings::default());
        store.save(&Settings::default());
        store.finish();
        assert_eq!(fs::read(outside.join(FILE)).unwrap(), before);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);

        // The file is a link: it is replaced, and its target stays.
        if symlink_file(&outside.join(FILE), &folder.join(FILE)) {
            symlink_file(&outside.join(FILE), &folder.join(TEMPORARY));
            let mut store = Store::new(folder.clone());
            assert_eq!(store.load(), Settings::default());
            store.save(&Settings::default());
            store.finish();
            assert_eq!(fs::read(outside.join(FILE)).unwrap(), before);
            let meta = fs::symlink_metadata(folder.join(FILE)).unwrap();
            assert!(meta.is_file() && !is_reparse_point(&meta));
        }
    }

    #[test]
    fn a_folder_in_place_of_the_file_changes_nothing() {
        let (_tmp, folder) = folder();
        fs::create_dir(folder.join(FILE)).unwrap();
        fs::write(folder.join(FILE).join("mine.txt"), "mine").unwrap();
        let mut store = Store::new(folder.clone());
        assert_eq!(store.load(), Settings::default());
        store.save(&custom());
        store.finish();
        assert_eq!(
            fs::read(folder.join(FILE).join("mine.txt")).unwrap(),
            b"mine"
        );
        assert!(!folder.join(TEMPORARY).exists());
    }

    #[test]
    fn user_names_are_checked() {
        for good in [
            "guest",
            "A",
            "Zoë Ñandú",
            "a.b-c_d 9",
            "名前",
            &"x".repeat(20),
        ] {
            assert!(is_valid_user(good), "{good}");
        }
        for bad in [
            "",
            " ",
            " a",
            "a ",
            ".a",
            "a.",
            "a\\b",
            "a/b",
            "a:b",
            "%USERNAME%",
            "a\nb",
            "a\tb",
            "<b>",
            "a|b",
            "a>b",
            "a\u{202e}b",
            "a\"b",
            &"x".repeat(21),
        ] {
            assert!(!is_valid_user(bad), "{bad:?}");
        }
    }
}
