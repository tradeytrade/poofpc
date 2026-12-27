//! Child processes, contained in a Windows Job Object so none can outlive the app.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::{ChildExt, CommandExt};
use std::process::{Child, Command};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, ResumeThread};

/// One piece of background work: the child processes it starts and its cancel flag.
pub struct Job {
    handle: OwnedHandle,
    pub cancelled: AtomicBool,
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl Job {
    /// Windows kills the processes in the job when its last handle closes, even after a crash.
    pub fn new() -> io::Result<Self> {
        // SAFETY: null attributes and name are documented as valid.
        let raw = unsafe { CreateJobObjectW(null(), null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: an all-zero value is valid for this plain C struct.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the pointer and size describe `info`, which outlives the call.
        check(unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;
        Ok(Self {
            handle,
            cancelled: AtomicBool::new(false),
        })
    }

    /// Starts `cmd` without a console window, inside the job from its first instruction.
    pub fn spawn(&self, cmd: &mut Command) -> io::Result<Child> {
        let mut child = cmd
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        // SAFETY: both handles are valid and owned for the duration of the call.
        let assigned = check(unsafe {
            AssignProcessToJobObject(self.handle.as_raw_handle(), child.as_raw_handle())
        });
        // SAFETY: the thread handle is valid while `child` is alive.
        let resumed = assigned.and_then(|()| {
            match unsafe { ResumeThread(child.main_thread_handle().as_raw_handle()) } {
                u32::MAX => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
        if let Err(e) = resumed {
            let _ = child.kill();
            return Err(e);
        }
        // `cancel` may have run just before the child joined the job.
        if self.is_cancelled() {
            self.cancel();
        }
        Ok(child)
    }

    /// Kills every process in the job. Termination is asynchronous: wait on the `Child` if needed.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // SAFETY: the job handle is valid.
        unsafe { TerminateJobObject(self.handle.as_raw_handle(), 1) };
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    /// Not a test by itself: a child process that just stays alive.
    #[test]
    fn helper_sleep() {
        if std::env::var_os("POOFPC_TEST_SLEEP").is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    fn sleeper() -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "job::tests::helper_sleep"])
            .env("POOFPC_TEST_SLEEP", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    fn exits_soon(child: &mut Child) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        false
    }

    #[test]
    fn spawned_child_actually_runs() {
        let job = Job::new().unwrap();
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "job::tests::helper_sleep"])
            .stdout(Stdio::null());
        let mut child = job.spawn(&mut c).unwrap();
        assert!(exits_soon(&mut child));
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn cancel_ends_running_children() {
        let job = Job::new().unwrap();
        let mut child = job.spawn(&mut sleeper()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(child.try_wait().unwrap().is_none(), "child should be alive");
        job.cancel();
        assert!(exits_soon(&mut child));
    }

    #[test]
    fn a_child_started_after_cancel_is_killed() {
        let job = Job::new().unwrap();
        job.cancel();
        let mut child = job.spawn(&mut sleeper()).unwrap();
        assert!(exits_soon(&mut child));
    }

    #[test]
    fn dropping_the_job_ends_children() {
        let job = Job::new().unwrap();
        let mut child = job.spawn(&mut sleeper()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(child.try_wait().unwrap().is_none(), "child should be alive");
        drop(job);
        assert!(exits_soon(&mut child));
    }
}
