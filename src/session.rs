//! Session folders: creation, locking and deletion. This is the only module that deletes a session.
//!
//! ```text
//! %LOCALAPPDATA%\PoofPC\sessions\<uuid>\
//!     lock             held open and locked while the session is running
//!     poofpc-session   marker: "PoofPC created this folder"
//!     files\           what the user sees as C:\
//! ```

use crate::vpath::is_reparse_point;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const MARKER: &str = "poofpc-session";
const LOCK: &str = "lock";
const FILES: &str = "files";

pub struct Session {
    root: PathBuf,
    dir: PathBuf,
    files: PathBuf,
    lock: File,
}

/// Why a folder was not deleted.
#[derive(Debug)]
pub enum Refusal {
    NotDirectChild,
    BadName,
    Link,
    NoMarker,
    UnexpectedContent,
    Io(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(e: io::Error) -> Self {
        Refusal::Io(e)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CleanReport {
    pub deleted: usize,
    pub in_use: usize,
    pub refused: usize,
}

pub fn sessions_root(local_app_data: Option<OsString>) -> io::Result<PathBuf> {
    let base = PathBuf::from(local_app_data.unwrap_or_default());
    if !base.is_absolute() {
        return Err(io::Error::other("LOCALAPPDATA is not an absolute path"));
    }
    Ok(base.join("PoofPC").join("sessions"))
}

impl Session {
    pub fn create(root: &Path) -> io::Result<Self> {
        if let Some(app) = root.parent() {
            fs::create_dir_all(app)?;
            real_dir(app)?;
        }
        fs::create_dir_all(root)?;
        real_dir(root)?;
        // The canonical form starts with \\?\, so paths may exceed 260 characters.
        let root = fs::canonicalize(root)?;
        let dir = root.join(Uuid::new_v4().to_string());
        fs::create_dir(&dir)?;
        // The marker comes after the lock: a marked session that is not locked is always dead.
        let lock = File::create_new(dir.join(LOCK))?;
        lock.try_lock()?;
        File::create_new(dir.join(MARKER))?;
        let files = dir.join(FILES);
        fs::create_dir(&files)?;
        Ok(Self {
            root,
            dir,
            files,
            lock,
        })
    }

    pub fn files(&self) -> &Path {
        &self.files
    }

    /// Releases the lock and deletes the session.
    pub fn close(self) -> Result<(), Refusal> {
        drop(self.lock);
        delete_session(&self.root, &self.dir)
    }
}

/// Fails unless `path` is an actual folder rather than a link to one.
fn real_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if is_reparse_point(&meta) || !meta.is_dir() {
        return Err(io::Error::other("the PoofPC data folder is a link"));
    }
    Ok(())
}

/// Deletes sessions left behind by crashed instances. Sessions in use are not touched.
pub fn clean_leftovers(root: &Path) -> CleanReport {
    let mut report = CleanReport::default();
    if real_dir(root).is_err() || root.parent().is_some_and(|app| real_dir(app).is_err()) {
        return report;
    }
    let Ok(root) = fs::canonicalize(root) else {
        return report;
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return report;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if verify_target(&root, &dir).is_ok() && in_use(&dir) {
            report.in_use += 1;
        } else if delete_session(&root, &dir).is_ok() {
            report.deleted += 1;
        } else {
            report.refused += 1;
        }
    }
    report
}

/// Unknown errors count as "in use", so that doubt never leads to deletion.
fn in_use(dir: &Path) -> bool {
    match File::open(dir.join(LOCK)) {
        Ok(lock) => !matches!(lock.try_lock(), Ok(())),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// The checks that must all pass before anything is deleted.
fn verify_target(root: &Path, target: &Path) -> Result<(), Refusal> {
    if target.parent() != Some(root) {
        return Err(Refusal::NotDirectChild);
    }
    let name = target.file_name().and_then(|n| n.to_str());
    if !name.is_some_and(|n| Uuid::parse_str(n).is_ok_and(|id| id.to_string() == n)) {
        return Err(Refusal::BadName);
    }
    let meta = fs::symlink_metadata(target)?;
    if is_reparse_point(&meta) || !meta.is_dir() {
        return Err(Refusal::Link);
    }
    match fs::symlink_metadata(target.join(MARKER)) {
        Ok(m) if m.is_file() && !is_reparse_point(&m) => {}
        _ => return Err(Refusal::NoMarker),
    }
    for entry in fs::read_dir(target)? {
        let name = entry?.file_name();
        if ![FILES, LOCK, MARKER].iter().any(|known| name == *known) {
            return Err(Refusal::UnexpectedContent);
        }
    }
    Ok(())
}

/// Only `files` is deleted recursively. The marker goes last, so that an interrupted deletion is
/// still recognised and finished by the next start.
fn delete_session(root: &Path, target: &Path) -> Result<(), Refusal> {
    verify_target(root, target)?;
    let files = target.join(FILES);
    with_retries(|| fs::remove_dir_all(&files))?;
    with_retries(|| fs::remove_file(target.join(LOCK)))?;
    with_retries(|| fs::remove_file(target.join(MARKER)))?;
    with_retries(|| fs::remove_dir(target))?;
    Ok(())
}

/// Antivirus and indexers hold files open for moments, so failures are retried for about 3 seconds.
fn with_retries(mut remove: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut delay = Duration::from_millis(25);
    loop {
        match remove() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if delay > Duration::from_millis(1600) => return Err(e),
            Err(_) => std::thread::sleep(delay),
            Ok(()) => return Ok(()),
        }
        delay *= 2;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::{BufRead, BufReader};
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    /// Creating symlinks needs a privilege most accounts lack. CI has it, so there it must work.
    pub fn symlink_file(target: &Path, link: &Path) -> bool {
        match std::os::windows::fs::symlink_file(target, link) {
            Ok(()) => true,
            Err(e) if std::env::var_os("CI").is_none() => {
                eprintln!("SKIPPED: this account cannot create symlinks ({e})");
                false
            }
            Err(e) => panic!("CI must be able to create symlinks: {e}"),
        }
    }

    /// A temporary `...\PoofPC\sessions` plus a folder outside it holding a canary file.
    struct Fixture {
        _tmp: TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("PoofPC").join("sessions");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(outside.join("sub")).unwrap();
        fs::write(outside.join("canary.txt"), "alive").unwrap();
        fs::write(outside.join("sub").join("canary2.txt"), "alive").unwrap();
        Fixture {
            _tmp: tmp,
            root,
            outside,
        }
    }

    impl Fixture {
        fn assert_outside_intact(&self) {
            assert_eq!(
                fs::read_to_string(self.outside.join("canary.txt")).unwrap(),
                "alive"
            );
            assert_eq!(
                fs::read_to_string(self.outside.join("sub").join("canary2.txt")).unwrap(),
                "alive"
            );
        }

        /// A session whose owner is gone: the folder exists and nobody holds the lock.
        fn leftover(&self) -> PathBuf {
            let s = Session::create(&self.root).unwrap();
            s.files().parent().unwrap().to_path_buf()
        }
    }

    #[test]
    fn sessions_root_is_under_local_app_data() {
        assert_eq!(
            sessions_root(Some(r"X:\Local".into())).unwrap(),
            Path::new(r"X:\Local\PoofPC\sessions")
        );
    }

    #[test]
    fn sessions_root_needs_an_absolute_local_app_data() {
        assert!(sessions_root(None).is_err());
        assert!(sessions_root(Some("".into())).is_err());
        assert!(sessions_root(Some(r"relative\dir".into())).is_err());
    }

    #[test]
    fn create_makes_files_marker_and_held_lock() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let dir = s.files().parent().unwrap();
        assert_eq!(dir.parent(), Some(f.root.as_path()));
        assert!(s.files().is_dir());
        assert!(dir.join(MARKER).is_file());
        let lock = fs::File::open(dir.join(LOCK)).unwrap();
        assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
    }

    #[test]
    fn create_refuses_a_sessions_folder_that_is_a_junction() {
        let f = fixture();
        fs::remove_dir(&f.root).unwrap();
        junction::create(&f.outside, &f.root).unwrap();
        assert!(Session::create(&f.root).is_err());
        f.assert_outside_intact();
        assert_eq!(fs::read_dir(&f.outside).unwrap().count(), 2);
    }

    #[test]
    fn create_refuses_an_app_folder_that_is_a_junction() {
        let f = fixture();
        fs::remove_dir_all(f.root.parent().unwrap()).unwrap();
        junction::create(&f.outside, f.root.parent().unwrap()).unwrap();
        assert!(Session::create(&f.root).is_err());
        assert_eq!(fs::read_dir(&f.outside).unwrap().count(), 2);
    }

    #[test]
    fn close_deletes_the_session_and_only_it() {
        let f = fixture();
        let other = Session::create(&f.root).unwrap();
        fs::write(other.files().join("keep.txt"), "k").unwrap();
        let s = Session::create(&f.root).unwrap();
        fs::create_dir_all(s.files().join(r"a\b")).unwrap();
        fs::write(s.files().join(r"a\b\c.txt"), "x").unwrap();
        let dir = s.files().parent().unwrap().to_path_buf();
        s.close().unwrap();
        assert!(!dir.exists());
        assert!(other.files().join("keep.txt").exists());
        assert!(f.root.exists());
    }

    #[test]
    fn deletion_does_not_follow_a_junction_inside_the_session() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        fs::create_dir(s.files().join("deep")).unwrap();
        junction::create(&f.outside, s.files().join("jump")).unwrap();
        junction::create(&f.outside, s.files().join("deep").join("jump")).unwrap();
        let dir = s.files().parent().unwrap().to_path_buf();
        s.close().unwrap();
        assert!(!dir.exists());
        f.assert_outside_intact();
    }

    #[test]
    fn deletion_does_not_follow_files_replaced_by_a_junction() {
        let f = fixture();
        let dir = f.leftover();
        fs::remove_dir(dir.join(FILES)).unwrap();
        junction::create(&f.outside, dir.join(FILES)).unwrap();
        let _ = delete_session(&f.root, &dir);
        f.assert_outside_intact();
        assert!(!dir.exists());
    }

    #[test]
    fn deletion_does_not_follow_symlinks_inside_the_session() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        if !symlink_file(&f.outside.join("canary.txt"), &s.files().join("f")) {
            return;
        }
        std::os::windows::fs::symlink_dir(&f.outside, s.files().join("d")).unwrap();
        let dir = s.files().parent().unwrap().to_path_buf();
        s.close().unwrap();
        assert!(!dir.exists());
        f.assert_outside_intact();
    }

    #[test]
    fn deletion_leaves_the_other_name_of_a_hard_link() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        fs::hard_link(f.outside.join("canary.txt"), s.files().join("hard.txt")).unwrap();
        s.close().unwrap();
        f.assert_outside_intact();
    }

    #[test]
    fn deletion_handles_read_only_files_and_folders() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let pack = s.files().join(r"repo\.git\objects\pack");
        fs::create_dir_all(&pack).unwrap();
        for p in [pack.join("a.pack"), pack.join("a.idx")] {
            fs::write(&p, "x").unwrap();
            read_only(&p);
        }
        read_only(&pack);
        let dir = s.files().parent().unwrap().to_path_buf();
        s.close().unwrap();
        assert!(!dir.exists());
    }

    fn read_only(p: &Path) {
        let mut perm = fs::metadata(p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(p, perm).unwrap();
    }

    #[test]
    fn deletion_handles_paths_longer_than_260_characters() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let mut p = s.files().to_path_buf();
        for i in 0..12 {
            p.push(format!("{i:02}-{}", "long".repeat(12)));
        }
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("end.txt"), "x").unwrap();
        assert!(p.as_os_str().len() > 600);
        let dir = s.files().parent().unwrap().to_path_buf();
        s.close().unwrap();
        assert!(!dir.exists());
    }

    fn open_exclusively(p: &Path) -> fs::File {
        OpenOptions::new().read(true).share_mode(0).open(p).unwrap()
    }

    #[test]
    fn deletion_retries_while_a_file_is_briefly_locked() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let busy = s.files().join("busy.txt");
        fs::write(&busy, "x").unwrap();
        let handle = open_exclusively(&busy);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(handle);
        });
        let dir = s.files().parent().unwrap().to_path_buf();
        s.close().unwrap();
        release.join().unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn deletion_gives_up_in_bounded_time_and_the_next_clean_finishes_it() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let busy = s.files().join("busy.txt");
        fs::write(&busy, "x").unwrap();
        let handle = open_exclusively(&busy);
        let dir = s.files().parent().unwrap().to_path_buf();
        let start = Instant::now();
        assert!(matches!(s.close(), Err(Refusal::Io(_))));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(dir.join(MARKER).is_file(), "must stay recognisable");
        drop(handle);
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
    }

    #[test]
    fn delete_refuses_anything_but_a_direct_child() {
        let f = fixture();
        let dir = f.leftover();
        let nested = dir.join(FILES).join(dir.file_name().unwrap());
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join(MARKER), "").unwrap();
        let dotted = dir.join("..").join("..").join("..").join("outside");
        for target in [
            nested.as_path(),
            f.root.as_path(),
            f.root.parent().unwrap(),
            f.outside.as_path(),
            dotted.as_path(),
            Path::new(""),
            Path::new(r"C:\"),
        ] {
            assert!(
                matches!(
                    delete_session(&f.root, target),
                    Err(Refusal::NotDirectChild)
                ),
                "{target:?}"
            );
        }
        assert!(nested.exists());
        f.assert_outside_intact();
    }

    #[test]
    fn delete_refuses_names_that_are_not_canonical_uuids() {
        let f = fixture();
        for name in [
            "notes",
            "67e5504410b1426f9247bb680e5fe0c8",
            "{67e55044-10b1-426f-9247-bb680e5fe0c8}",
            "67E55044-10B1-426F-9247-BB680E5FE0C8",
            "67e55044-10b1-426f-9247-bb680e5fe0c8x",
        ] {
            let dir = f.root.join(name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(MARKER), "").unwrap();
            assert!(
                matches!(delete_session(&f.root, &dir), Err(Refusal::BadName)),
                "{name}"
            );
            assert!(dir.join(MARKER).exists());
        }
        assert!(matches!(
            delete_session(&f.root, &f.root.join("..")),
            Err(Refusal::BadName | Refusal::NotDirectChild)
        ));
    }

    #[test]
    fn delete_refuses_a_folder_without_the_marker() {
        let f = fixture();
        let dir = f.root.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("user.txt"), "x").unwrap();
        assert!(matches!(
            delete_session(&f.root, &dir),
            Err(Refusal::NoMarker)
        ));
        fs::create_dir(dir.join(MARKER)).unwrap();
        assert!(matches!(
            delete_session(&f.root, &dir),
            Err(Refusal::NoMarker)
        ));
        assert!(dir.join("user.txt").exists());
    }

    #[test]
    fn delete_refuses_a_session_name_that_is_a_junction() {
        let f = fixture();
        fs::write(f.outside.join(MARKER), "").unwrap();
        let link = f.root.join(uuid::Uuid::new_v4().to_string());
        junction::create(&f.outside, &link).unwrap();
        assert!(matches!(delete_session(&f.root, &link), Err(Refusal::Link)));
        f.assert_outside_intact();
    }

    #[test]
    fn delete_keeps_unexpected_files_next_to_the_session_files() {
        let f = fixture();
        let dir = f.leftover();
        fs::write(dir.join("unexpected.txt"), "x").unwrap();
        assert!(delete_session(&f.root, &dir).is_err());
        assert!(dir.join("unexpected.txt").exists());
        assert!(
            dir.join(MARKER).exists(),
            "refused before touching anything"
        );
    }

    #[test]
    fn clean_leftovers_deletes_dead_sessions_and_skips_the_rest() {
        let f = fixture();
        let live = Session::create(&f.root).unwrap();
        fs::write(live.files().join("mine.txt"), "x").unwrap();
        let dead = [f.leftover(), f.leftover()];
        fs::create_dir(f.root.join("notes")).unwrap();
        fs::write(f.root.join("loose.txt"), "x").unwrap();
        assert_eq!(
            clean_leftovers(&f.root),
            CleanReport {
                deleted: 2,
                in_use: 1,
                refused: 2
            }
        );
        assert!(dead.iter().all(|d| !d.exists()));
        assert!(live.files().join("mine.txt").exists());
        assert!(f.root.join("notes").exists());
        assert!(f.root.join("loose.txt").exists());
    }

    #[test]
    fn clean_leftovers_finishes_a_deletion_that_lost_its_lock_file() {
        let f = fixture();
        let dir = f.leftover();
        fs::remove_file(dir.join(LOCK)).unwrap();
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
    }

    #[test]
    fn clean_leftovers_refuses_a_sessions_folder_that_is_a_junction() {
        let f = fixture();
        let dir = f.leftover();
        let link = f.root.parent().unwrap().join("other");
        junction::create(&f.root, &link).unwrap();
        assert_eq!(clean_leftovers(&link), CleanReport::default());
        assert!(dir.exists());
    }

    #[test]
    fn clean_leftovers_without_a_sessions_folder_does_nothing() {
        let f = fixture();
        assert_eq!(
            clean_leftovers(&f.root.join("missing")),
            CleanReport::default()
        );
    }

    /// Not a test by itself: a separate process that owns a session until it is killed.
    #[test]
    fn helper_own_a_session() {
        if let Some(root) = std::env::var_os("POOFPC_TEST_ROOT") {
            let s = Session::create(Path::new(&root)).unwrap();
            fs::write(s.files().join("work.txt"), "x").unwrap();
            println!("\nREADY {}", s.files().display());
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    fn a_killed_process_leaves_a_session_that_the_next_start_deletes() {
        let f = fixture();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session::tests::helper_own_a_session",
                "--nocapture",
            ])
            .env("POOFPC_TEST_ROOT", &f.root)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let files = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .find_map(|l| l.strip_prefix("READY ").map(PathBuf::from))
            .expect("child should create a session");

        let while_running = clean_leftovers(&f.root);
        let survived = files.join("work.txt").exists();
        child.kill().unwrap();
        child.wait().unwrap();

        assert_eq!((while_running.in_use, while_running.deleted), (1, 0));
        assert!(survived, "a session in use must not be touched");
        assert!(files.join("work.txt").exists(), "kill leaves files behind");
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!files.parent().unwrap().exists());
    }
}
