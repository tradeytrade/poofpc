//! Session folders: creation, locking and deletion. This is the only module that deletes a session.
//!
//! ```text
//! %LOCALAPPDATA%\PoofPC\sessions\<uuid>\
//!     lock             held open and locked while the session is running
//!     poofpc-session   marker: "PoofPC created this folder"
//!     files\           what the user sees as C:\
//!     browser\         everything the web browser stores
//! ```

use crate::links;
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
const BROWSER: &str = "browser";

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
    Io(#[allow(dead_code)] io::Error),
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
        fs::create_dir(dir.join(BROWSER))?;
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

    /// Where the browser keeps its data. The user's own files never go here.
    pub fn browser(&self) -> PathBuf {
        self.dir.join(BROWSER)
    }

    /// Releases the lock and deletes the session.
    pub fn close(self) -> Result<(), Refusal> {
        drop(self.lock);
        delete_session(&self.root, &self.dir)
    }
}

/// Fails unless `path` is an actual folder rather than a link to one.
pub fn real_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if is_reparse_point(&meta) || !meta.is_dir() {
        return Err(io::Error::other("the PoofPC data folder is a link"));
    }
    Ok(())
}

/// Neither `sessions` nor the `PoofPC` folder above it may be a link.
fn real_root(root: &Path) -> io::Result<()> {
    real_dir(root.parent().unwrap_or(root))?;
    real_dir(root)
}

/// Deletes sessions left behind by crashed instances. Sessions in use are not touched.
pub fn clean_leftovers(root: &Path) -> CleanReport {
    let mut report = CleanReport::default();
    if real_root(root).is_err() {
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
        // The lock check must never be skipped: a session that has no marker yet may gain one, and
        // so become deletable, between two looks at it.
        if verify_target(&root, &dir).is_err() {
            report.refused += 1;
        } else if in_use(&dir) {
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
    if real_root(root).is_err() {
        return Err(Refusal::Link);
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
        if ![FILES, BROWSER, LOCK, MARKER]
            .iter()
            .any(|known| name == *known)
        {
            return Err(Refusal::UnexpectedContent);
        }
    }
    Ok(())
}

/// Only `files` and `browser` are deleted recursively, and a problem with one does not keep the
/// other. The marker goes last, so that an interrupted deletion is still recognised and finished by
/// the next start.
fn delete_session(root: &Path, target: &Path) -> Result<(), Refusal> {
    verify_target(root, target)?;
    let [files, browser] = [FILES, BROWSER].map(|name| delete_tree(root, target, name));
    files?;
    browser?;
    with_retries(|| fs::remove_file(target.join(LOCK)))?;
    with_retries(|| fs::remove_file(target.join(MARKER)))?;
    with_retries(|| fs::remove_dir(target))?;
    Ok(())
}

/// Deletes `files` or `browser`. Only if that fails, removes the folder links inside it, never their
/// targets, and tries once more.
fn delete_tree(root: &Path, target: &Path, name: &str) -> Result<(), Refusal> {
    let delete = || with_retries(|| fs::remove_dir_all(target.join(name)));
    let Err(failed) = delete() else {
        return Ok(());
    };
    // Time has passed, so everything that was true before is checked again.
    verify_target(root, target)?;
    if in_use(target) || links::remove(target, &[name]).unwrap_or(0) == 0 {
        return Err(failed.into());
    }
    Ok(delete()?)
}

/// Antivirus and indexers hold files open for moments, so failures are retried for about 3 seconds.
pub fn with_retries(mut remove: impl FnMut() -> io::Result<()>) -> io::Result<()> {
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

    /// The last pause of `with_retries` goes from 1.6 to 3.2 seconds after the start.
    pub const BETWEEN_ATTEMPTS: Duration = Duration::from_millis(2000);

    /// On a busy PC an attempt can still be running, and then its folder cannot be renamed yet.
    pub fn rename_between_attempts(from: &Path, to: &Path) {
        while fs::rename(from, to).is_err() {
            assert!(from.exists(), "it was already deleted");
            std::thread::sleep(Duration::from_millis(5));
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

    /// All hard links to a file share its attributes, so clearing them here would change a file of
    /// the user.
    #[test]
    fn deleting_a_read_only_hard_link_leaves_the_attributes_of_the_outside_file() {
        use std::os::windows::fs::MetadataExt;
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let outside = f.outside.join("canary.txt");
        read_only(&outside);
        let before = fs::metadata(&outside).unwrap().file_attributes();
        fs::create_dir_all(s.files().join("package")).unwrap();
        for link in [
            s.files().join(r"package\linked.txt"),
            s.browser().join("linked.txt"),
        ] {
            fs::hard_link(&outside, link).unwrap();
        }
        s.close().unwrap();
        assert_eq!(fs::read_dir(&f.root).unwrap().count(), 0);
        let after = fs::metadata(&outside).unwrap();
        assert!(after.permissions().readonly());
        assert_eq!(after.file_attributes(), before);
        f.assert_outside_intact();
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

    /// Other instances clean up in a loop while this one creates, uses and closes sessions.
    #[test]
    fn cleaning_never_touches_sessions_being_created_or_deleted_by_others() {
        let f = fixture();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !stop.load(relaxed) {
                        clean_leftovers(&f.root);
                    }
                });
            }
            let result = std::panic::catch_unwind(|| {
                for i in 0..400 {
                    let s = Session::create(&f.root).expect("create while others clean");
                    let mine = s.files().join("mine.txt");
                    fs::write(&mine, "x").expect("write while others clean");
                    std::thread::yield_now();
                    assert!(mine.exists(), "live session {i} lost its files");
                    assert!(s.dir.join(LOCK).exists() && s.dir.join(MARKER).exists());
                    let dir = s.dir.clone();
                    let _ = s.close();
                    clean_leftovers(&f.root);
                    assert!(!dir.join(FILES).exists(), "closed session {i} kept files");
                }
            });
            stop.store(true, relaxed);
            result.unwrap();
        });
    }

    /// Every intermediate state of `Session::create`, frozen while another instance cleans up.
    #[test]
    fn cleaning_leaves_every_stage_of_session_creation_alone() {
        let f = fixture();
        let dir = f.root.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        assert_eq!(clean_leftovers(&f.root).deleted, 0);
        let lock = fs::File::create_new(dir.join(LOCK)).unwrap();
        assert_eq!(clean_leftovers(&f.root).deleted, 0);
        lock.try_lock().unwrap();
        assert_eq!(clean_leftovers(&f.root).deleted, 0);
        fs::write(dir.join(MARKER), "").unwrap();
        assert_eq!(clean_leftovers(&f.root).in_use, 1);
        fs::create_dir(dir.join(FILES)).unwrap();
        assert_eq!(clean_leftovers(&f.root).in_use, 1);
        assert!(dir.join(LOCK).exists() && dir.join(MARKER).exists() && dir.join(FILES).exists());
    }

    /// `create` must lock before it marks: otherwise "marker without lock" could be a live session.
    #[test]
    fn a_marker_is_never_visible_before_the_lock_is_held() {
        let f = fixture();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        let mut seen = 0;
        std::thread::scope(|scope| {
            // Returned, not dropped, so that every lock stays held until the scan below is over.
            let creator = scope.spawn(|| {
                let mut live = Vec::new();
                for _ in 0..500 {
                    live.push(Session::create(&f.root).unwrap());
                }
                stop.store(true, relaxed);
                live
            });
            while !stop.load(relaxed) {
                for entry in fs::read_dir(&f.root).unwrap().flatten() {
                    if entry.path().join(MARKER).exists() {
                        assert!(in_use(&entry.path()), "marked but not locked");
                        seen += 1;
                    }
                }
            }
            drop(creator.join().unwrap());
        });
        assert!(seen > 0);
    }

    #[test]
    fn two_instances_deleting_the_same_leftover_both_finish() {
        let f = fixture();
        for _ in 0..10 {
            let s = Session::create(&f.root).unwrap();
            for d in 0..10 {
                let sub = s.files().join(format!("d{d}"));
                fs::create_dir(&sub).unwrap();
                for n in 0..10 {
                    fs::write(sub.join(format!("{n}.txt")), "x").unwrap();
                }
            }
            let dir = s.dir.clone();
            drop(s);
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| clean_leftovers(&f.root));
                }
            });
            assert!(!dir.exists());
        }
    }

    /// `PoofPC` or `sessions` replaced by a link to a folder that holds a genuine dead session.
    #[test]
    fn nothing_is_deleted_or_created_through_a_linked_app_or_sessions_folder() {
        fn junction(target: &Path, link: &Path) {
            junction::create(target, link).unwrap();
        }
        fn symlink(target: &Path, link: &Path) {
            std::os::windows::fs::symlink_dir(target, link).unwrap();
        }
        let f = fixture();
        let probe = f.outside.join("probe");
        let mut kinds = vec![("junction", junction as fn(&Path, &Path))];
        if symlink_file(&f.outside.join("canary.txt"), &probe) {
            kinds.push(("symlink", symlink));
        }
        let dead = f.leftover();
        fs::write(dir_file(&dead), "alive").unwrap();
        let name = dead.file_name().unwrap();
        for (kind, make_link) in kinds {
            let base = f.root.parent().unwrap().parent().unwrap().join(kind);
            // PoofPC is the link.
            fs::create_dir(&base).unwrap();
            make_link(f.root.parent().unwrap(), &base.join("PoofPC"));
            // sessions is the link.
            fs::create_dir_all(base.join("b").join("PoofPC")).unwrap();
            make_link(&f.root, &base.join("b").join("PoofPC").join("sessions"));
            for root in [
                base.join("PoofPC").join("sessions"),
                base.join("b").join("PoofPC").join("sessions"),
            ] {
                assert_eq!(clean_leftovers(&root), CleanReport::default(), "{kind}");
                assert!(
                    matches!(delete_session(&root, &root.join(name)), Err(Refusal::Link)),
                    "{kind} {root:?}"
                );
                assert!(Session::create(&root).is_err(), "{kind}");
                assert_eq!(fs::read_to_string(dir_file(&dead)).unwrap(), "alive");
                assert_eq!(fs::read_dir(&f.root).unwrap().count(), 1);
            }
        }
    }

    fn dir_file(session: &Path) -> PathBuf {
        session.join(FILES).join("precious.txt")
    }

    /// Something like what the browser engine leaves behind.
    fn browse(session: &Session) -> PathBuf {
        let profile = session.browser().join("EBWebView").join("Default");
        fs::create_dir_all(profile.join("Cache")).unwrap();
        fs::write(profile.join("Cookies"), "secret").unwrap();
        fs::write(profile.join("Cache").join("data_0"), "x").unwrap();
        profile
    }

    #[test]
    fn create_makes_an_empty_browser_folder_next_to_the_files() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        assert!(s.browser().is_dir());
        assert_eq!(s.browser().parent(), s.files().parent());
        assert_eq!(fs::read_dir(s.browser()).unwrap().count(), 0);
    }

    #[test]
    fn close_deletes_the_browser_data() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        browse(&s);
        let dir = s.dir.clone();
        s.close().unwrap();
        assert!(!dir.exists());
        f.assert_outside_intact();
    }

    #[test]
    fn clean_leftovers_deletes_browser_data_and_spares_a_live_browser() {
        let f = fixture();
        let live = Session::create(&f.root).unwrap();
        let cookies = browse(&live).join("Cookies");
        let dead = Session::create(&f.root).unwrap();
        browse(&dead);
        let dead_dir = dead.dir.clone();
        drop(dead);
        let report = clean_leftovers(&f.root);
        assert_eq!((report.deleted, report.in_use), (1, 1));
        assert!(!dead_dir.exists() && cookies.exists());
    }

    /// Sessions from version 0.1.0 have no `browser` folder.
    #[test]
    fn clean_leftovers_deletes_sessions_without_a_browser_folder() {
        let f = fixture();
        let dir = f.leftover();
        fs::remove_dir(dir.join(BROWSER)).unwrap();
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
    }

    #[test]
    fn deletion_does_not_follow_links_inside_the_browser_data() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let profile = browse(&s);
        junction::create(&f.outside, profile.join("junction")).unwrap();
        symlink_file(&f.outside.join("canary.txt"), &profile.join("symlink"));
        let dir = s.dir.clone();
        s.close().unwrap();
        assert!(!dir.exists());
        f.assert_outside_intact();
    }

    #[test]
    fn deletion_does_not_follow_a_browser_folder_replaced_by_a_junction() {
        for by_the_next_start in [false, true] {
            let f = fixture();
            let s = Session::create(&f.root).unwrap();
            let dir = s.dir.clone();
            fs::remove_dir(s.browser()).unwrap();
            junction::create(&f.outside, s.browser()).unwrap();
            if by_the_next_start {
                drop(s);
                assert_eq!(clean_leftovers(&f.root).deleted, 1);
            } else {
                s.close().unwrap();
            }
            assert!(!dir.exists());
            f.assert_outside_intact();
        }
    }

    #[test]
    fn a_locked_browser_file_delays_deletion_and_the_next_clean_finishes_it() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let handle = open_exclusively(&browse(&s).join("Cookies"));
        fs::write(s.files().join("mine.txt"), "x").unwrap();
        let dir = s.dir.clone();
        let start = Instant::now();
        assert!(matches!(s.close(), Err(Refusal::Io(_))));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(dir.join(MARKER).is_file(), "must stay recognisable");
        assert!(
            !dir.join(FILES).exists(),
            "one folder must not keep the other"
        );
        drop(handle);
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
    }

    #[test]
    fn a_locked_user_file_does_not_keep_the_browser_data() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        browse(&s);
        fs::write(s.files().join("busy.txt"), "x").unwrap();
        let _handle = open_exclusively(&s.files().join("busy.txt"));
        let dir = s.dir.clone();
        assert!(matches!(s.close(), Err(Refusal::Io(_))));
        assert!(!dir.join(BROWSER).exists() && dir.join(MARKER).is_file());
    }

    #[test]
    fn a_browser_entry_that_is_not_a_folder_is_never_deleted_with_its_session() {
        let f = fixture();
        let dir = f.leftover();
        fs::remove_dir(dir.join(BROWSER)).unwrap();
        fs::write(dir.join(BROWSER), "unexpected").unwrap();
        assert_eq!(clean_leftovers(&f.root).refused, 1);
        assert!(dir.join(BROWSER).is_file() && dir.join(MARKER).is_file());
    }

    /// Links that nobody may list, which stop `remove_dir_all`, with targets on both sides.
    fn add_closed_links(f: &Fixture, session: &Path) -> links::tests::Outside {
        let outside = links::tests::Outside::create(f.root.parent().unwrap().join("other"));
        let cache = session.join(FILES).join("INetCache");
        fs::create_dir_all(cache.join("IE")).unwrap();
        fs::write(cache.join("IE").join("page.htm"), "x").unwrap();
        links::tests::closed_link(&cache.join("IE"), &cache.join("Content.IE5"));
        links::tests::closed_link(&outside.dir, &cache.join("outside"));
        links::tests::closed_link(session, &cache.join("IE").join("up"));
        let profile = session.join(BROWSER).join("profile");
        fs::create_dir(&profile).unwrap();
        links::tests::closed_link(&outside.dir, &profile.join("jump"));
        assert!(fs::remove_dir_all(session.join(FILES)).is_err());
        outside
    }

    #[test]
    fn links_that_deny_listing_do_not_keep_a_session() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let dir = s.files().parent().unwrap().to_path_buf();
        let outside = add_closed_links(&f, &dir);
        s.close().unwrap();
        assert!(!dir.exists());
        outside.assert_intact();
    }

    #[test]
    fn clean_leftovers_deletes_a_session_with_links_that_deny_listing() {
        let f = fixture();
        let dir = f.leftover();
        let outside = add_closed_links(&f, &dir);
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
        outside.assert_intact();
    }

    #[test]
    fn links_are_only_looked_for_after_a_failure() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        junction::create(&f.outside, s.files().join("jump")).unwrap();
        links::tests::at_each_step(|_| panic!("nothing had failed"));
        s.close().unwrap();
        assert_eq!(fs::read_dir(&f.root).unwrap().count(), 0);
        f.assert_outside_intact();
    }

    /// Both a link and a locked file: what is left keeps its marker, and the next start ends it.
    #[test]
    fn a_failed_second_try_ends_in_bounded_time_and_leaves_the_rest_for_the_next_start() {
        let f = fixture();
        let s = Session::create(&f.root).unwrap();
        let dir = s.files().parent().unwrap().to_path_buf();
        let outside = add_closed_links(&f, &dir);
        fs::write(s.files().join("busy.txt"), "x").unwrap();
        let handle = open_exclusively(&s.files().join("busy.txt"));
        let start = Instant::now();
        assert!(matches!(s.close(), Err(Refusal::Io(_))));
        assert!(start.elapsed() < Duration::from_secs(15));
        assert!(dir.join(MARKER).is_file(), "must stay recognisable");
        drop(handle);
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
        outside.assert_intact();
    }

    /// The first attempts take about 3 seconds. What was true before them may not be any more.
    #[test]
    fn every_check_is_repeated_before_removing_links() {
        type Change = fn(&Path) -> Option<File>;
        let changes: [Change; 4] = [
            |dir| File::create_new(dir.join("unexpected.txt")).ok(),
            |dir| {
                fs::remove_file(dir.join(MARKER)).unwrap();
                None
            },
            |dir| {
                let lock = File::open(dir.join(LOCK)).unwrap();
                lock.try_lock().unwrap();
                Some(lock)
            },
            // `sessions` becomes a link to the place it was moved to.
            |dir| {
                let (root, moved) = (dir.parent().unwrap(), dir.ancestors().nth(3).unwrap());
                let moved = moved.join("moved");
                rename_between_attempts(root, &moved);
                junction::create(&moved, root).unwrap();
                None
            },
        ];
        std::thread::scope(|scope| {
            for change in changes {
                scope.spawn(move || {
                    let f = fixture();
                    let dir = f.leftover();
                    let target = f.outside.join("sub");
                    let links = [FILES, BROWSER].map(|name| dir.join(name).join("closed"));
                    for link in &links {
                        links::tests::closed_link(&target, link);
                    }
                    let _held = std::thread::scope(|scope| {
                        let deletion = scope.spawn(|| delete_session(&f.root, &dir));
                        std::thread::sleep(BETWEEN_ATTEMPTS);
                        let held = change(&dir);
                        assert!(deletion.join().unwrap().is_err());
                        held
                    });
                    assert!(links.iter().all(|link| links::tests::exists(link)));
                    f.assert_outside_intact();
                });
            }
        });
    }

    #[test]
    fn a_files_folder_replaced_by_a_link_that_denies_listing_is_not_followed() {
        let f = fixture();
        let dir = f.leftover();
        let outside = add_closed_links(&f, &dir);
        fs::rename(dir.join(FILES), f.root.parent().unwrap().join("moved")).unwrap();
        links::tests::closed_link(&outside.dir, &dir.join(FILES));
        assert_eq!(clean_leftovers(&f.root).deleted, 0);
        assert!(dir.join(MARKER).is_file());
        outside.assert_intact();
    }

    /// Not a test by itself: cleans up until half of the links are gone, and waits to be killed.
    #[test]
    fn helper_clean_half() {
        if let Some(root) = std::env::var_os("POOFPC_TEST_HALF") {
            let mut links = 0;
            links::tests::at_each_step(move |step| {
                links += usize::from(step == links::Step::Remove);
                if links == 3 {
                    println!("\nHALF");
                    std::thread::sleep(Duration::from_secs(60));
                }
            });
            clean_leftovers(Path::new(&root));
        }
    }

    #[test]
    fn a_cleanup_killed_halfway_is_finished_by_the_next_start() {
        let f = fixture();
        let dir = f.leftover();
        let outside = links::tests::Outside::create(f.root.parent().unwrap().join("other"));
        let links: Vec<_> = (0..5)
            .map(|i| dir.join(FILES).join(format!("{i}")))
            .collect();
        for link in &links {
            links::tests::closed_link(&outside.dir, link);
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "session::tests::helper_clean_half"])
            .arg("--nocapture")
            .env("POOFPC_TEST_HALF", &f.root)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let half = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .any(|l| l == "HALF");
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(half, "the cleanup never got to the links");
        assert!(dir.join(MARKER).is_file(), "must stay recognisable");
        let left = links.iter().filter(|l| links::tests::exists(l)).count();
        assert_eq!(left, 3);
        outside.assert_intact();
        assert_eq!(clean_leftovers(&f.root).deleted, 1);
        assert!(!dir.exists());
        outside.assert_intact();
    }
}
