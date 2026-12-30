//! Restart: a clean session takes the place of the old one, which is erased in the background.
//!
//! Only `Session::close` deletes. Until everything of the old session has ended, its lock is held.

use crate::job::Leaving;
use crate::session::Session;
use crate::tasks::Tasks;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

/// The session in use, and those that are being erased.
pub struct Sessions {
    root: PathBuf,
    current: Mutex<Option<Session>>,
    erasing: Mutex<Vec<JoinHandle<()>>>,
}

/// What still belongs to a session that is being left.
pub struct Remains {
    /// Already cancelled.
    pub tasks: Tasks,
    pub processes: Leaving,
    /// Brings the processes of the old browser once it has been closed. It ends without anything if
    /// there was none.
    pub browser: Receiver<Leaving>,
}

/// How long each part of the old session may take to end by itself.
pub struct Patience {
    pub tasks: Duration,
    pub browser: Duration,
    pub processes: Duration,
}

pub const PATIENCE: Patience = Patience {
    tasks: Duration::from_secs(30),
    browser: Duration::from_secs(30),
    processes: Duration::from_secs(10),
};

impl Sessions {
    pub fn start(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            current: Mutex::new(Some(Session::create(root)?)),
            erasing: Mutex::default(),
        })
    }

    /// The files and the browser data of the current session.
    pub fn folders(&self) -> (PathBuf, PathBuf) {
        let current = self.current.lock().unwrap();
        let folders = current
            .as_ref()
            .map(|s| (s.files().to_owned(), s.browser()));
        folders.unwrap_or_default()
    }

    /// Creates the next session. Nothing happens to the current one yet.
    pub fn prepare(&self) -> io::Result<Session> {
        Session::create(&self.root)
    }

    /// One that cannot create any session.
    #[cfg(test)]
    pub fn broken(file: &Path) -> Self {
        Self {
            root: file.join("sessions"),
            current: Mutex::default(),
            erasing: Mutex::default(),
        }
    }

    /// Uses the next session from now on and erases the old one in the background.
    pub fn switch(&self, next: Session, remains: Remains, patience: Patience) {
        let old = self.current.lock().unwrap().replace(next);
        if let Some(old) = old {
            let worker = std::thread::spawn(move || erase(old, remains, &patience));
            self.erasing.lock().unwrap().push(worker);
        }
    }

    /// PoofPC is closing: waits for the old sessions and erases the current one.
    pub fn finish(&self) {
        let workers = std::mem::take(&mut *self.erasing.lock().unwrap());
        for worker in workers {
            let _ = worker.join();
        }
        // If a file is still locked, the next start finishes the deletion.
        if let Some(session) = self.current.lock().unwrap().take() {
            let _ = session.close();
        }
    }
}

fn erase(old: Session, remains: Remains, patience: &Patience) {
    let Remains {
        tasks,
        mut processes,
        browser,
    } = remains;
    let idle = tasks.wait(patience.tasks);
    let closed = match browser.recv_timeout(patience.browser) {
        Ok(more) => {
            processes.add(more);
            true
        }
        Err(RecvTimeoutError::Disconnected) => true,
        Err(RecvTimeoutError::Timeout) => false,
    };
    // Programs that a task started just before it noticed that it was cancelled.
    processes.add_cancelled();
    if processes.end(patience.processes) && idle && closed {
        // What cannot be deleted keeps its marker, so the next start finishes it.
        let _ = old.close();
    } else {
        // Something still works in there. The lock stays until PoofPC ends, so that nobody deletes
        // the session before the next start.
        std::mem::forget(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{Job, tests::sleeper};
    use crate::session::clean_leftovers;
    use eframe::egui;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::mpsc::channel;
    use std::time::Instant;

    const SHORT: Duration = Duration::from_millis(300);

    fn short() -> Patience {
        Patience {
            tasks: SHORT,
            browser: SHORT,
            processes: SHORT,
        }
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        sessions: Sessions,
        old: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let root = base.join("PoofPC").join("sessions");
        let sessions = Sessions::start(&root).unwrap();
        let files = sessions
            .current
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .files()
            .to_owned();
        fs::write(files.join("secret.txt"), "old").unwrap();
        // Preferences live next to `sessions` and have to survive everything.
        fs::write(base.join("PoofPC").join("settings.json"), "{}").unwrap();
        Fixture {
            _tmp: tmp,
            root,
            sessions,
            old: files.parent().unwrap().to_owned(),
        }
    }

    impl Fixture {
        fn switch(&self, tasks: &Tasks, browser: Receiver<Leaving>, patience: Patience) -> PathBuf {
            let next = self.sessions.prepare().unwrap();
            let files = next.files().to_owned();
            tasks.cancel_all();
            let remains = Remains {
                tasks: tasks.clone(),
                processes: Leaving::default(),
                browser,
            };
            self.sessions.switch(next, remains, patience);
            files
        }

        fn wait_for_erasing(&self) {
            let workers = std::mem::take(&mut *self.sessions.erasing.lock().unwrap());
            workers.into_iter().for_each(|w| w.join().unwrap());
        }

        fn count(&self) -> usize {
            fs::read_dir(&self.root).unwrap().count()
        }
    }

    fn no_browser() -> Receiver<Leaving> {
        channel().1
    }

    fn tasks() -> Tasks {
        Tasks::new(egui::Context::default())
    }

    #[test]
    fn the_old_session_is_erased_and_the_new_one_is_empty() {
        let f = fixture();
        let new = f.switch(&tasks(), no_browser(), PATIENCE);
        f.wait_for_erasing();
        assert!(!f.old.exists() && new.is_dir());
        assert_eq!((f.count(), fs::read_dir(&new).unwrap().count()), (1, 0));
        f.sessions.finish();
        assert_eq!(f.count(), 0);
        assert!(f.root.parent().unwrap().join("settings.json").exists());
    }

    #[test]
    fn switching_does_not_wait_for_the_deletion() {
        let f = fixture();
        let (send, browser) = channel();
        let start = Instant::now();
        f.switch(&tasks(), browser, PATIENCE);
        assert!(start.elapsed() < Duration::from_secs(1));
        // The browser still runs, so nothing may be deleted and the lock must be held.
        std::thread::sleep(SHORT);
        assert!(f.old.join(r"files\secret.txt").exists());
        assert_eq!(clean_leftovers(&f.root).in_use, 2);
        send.send(Leaving::default()).unwrap();
        f.wait_for_erasing();
        assert!(!f.old.exists());
    }

    #[test]
    fn programs_of_the_old_session_end_before_it_is_erased() {
        let f = fixture();
        let (tasks, started) = (tasks(), channel());
        let task = tasks.start(move |job: &Job, _: &mut dyn FnMut(())| {
            let mut child = job.spawn(&mut sleeper()).unwrap();
            started.0.send(()).unwrap();
            child.wait().unwrap();
        });
        started.1.recv().unwrap();
        drop(task);
        f.switch(&tasks, no_browser(), PATIENCE);
        f.wait_for_erasing();
        assert!(!f.old.exists());
    }

    #[test]
    fn a_session_in_which_something_still_works_is_left_for_the_next_start() {
        let f = fixture();
        let (tasks, end) = (tasks(), channel::<()>());
        let stubborn = tasks.start(move |_, _: &mut dyn FnMut(())| {
            let _ = end.1.recv();
        });
        drop(stubborn);
        f.switch(&tasks, no_browser(), short());
        f.wait_for_erasing();
        assert!(f.old.join(r"files\secret.txt").exists());
        assert!(f.old.join("poofpc-session").exists());
        // It is still locked, so that nobody deletes it under the feet of that work.
        assert_eq!(clean_leftovers(&f.root).in_use, 2);
        drop(end.0);
    }

    #[test]
    fn a_browser_that_never_answers_keeps_its_session() {
        let f = fixture();
        let (send, browser) = channel();
        f.switch(&tasks(), browser, short());
        f.wait_for_erasing();
        assert!(f.old.join(r"files\secret.txt").exists());
        drop(send);
    }

    #[test]
    fn what_cannot_be_deleted_is_left_for_the_next_cleanup() {
        let f = fixture();
        let secret = f.old.join(r"files\secret.txt");
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&secret)
            .unwrap();
        let new = f.switch(&tasks(), no_browser(), PATIENCE);
        fs::write(new.join("new.txt"), "new").unwrap();
        f.wait_for_erasing();
        assert!(secret.exists() && f.old.join("poofpc-session").exists());
        drop(held);
        let report = clean_leftovers(&f.root);
        assert_eq!((report.deleted, report.in_use, report.refused), (1, 1, 0));
        assert!(!f.old.exists());
        assert_eq!(fs::read(new.join("new.txt")).unwrap(), b"new");
    }

    #[test]
    fn restarting_again_and_again_leaves_one_session() {
        let f = fixture();
        for _ in 0..5 {
            f.switch(&tasks(), no_browser(), PATIENCE);
        }
        f.sessions.finish();
        assert_eq!(f.count(), 0);
    }
}
