//! Child processes, contained in a Windows Job Object so none can outlive the app.

use std::collections::HashMap;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::{ChildExt, CommandExt};
use std::process::{Child, Command};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{FILETIME, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetCurrentProcess, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, ResumeThread, TerminateProcess, WaitForSingleObject,
};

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
        let mut ending = ENDING.lock().unwrap();
        ending.retain(|_, process| !has_ended(process));
        let processes = self.others(&ending);
        ending.extend(processes);
        // SAFETY: the job handle is valid.
        unsafe { TerminateJobObject(self.handle.as_raw_handle(), 1) };
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// This process and everything it starts from then on. It must never be dropped: closing a job ends
/// its processes, and this one is in it. Windows closes it when the app ends, even after a crash.
static FAMILY: OnceLock<Job> = OnceLock::new();

/// Processes that `end_family` could not find: those of cancelled jobs, which leave their job a
/// little before they have really ended, and those that never were in the family.
static ENDING: LazyLock<Mutex<HashMap<u32, OwnedHandle>>> = LazyLock::new(Mutex::default);

fn has_ended(process: &OwnedHandle) -> bool {
    // SAFETY: the handle is valid and may be waited on.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

/// Ties every process started from now on to the life of this one, however it is started.
pub fn found_family() -> io::Result<()> {
    if FAMILY.get().is_some() {
        return Ok(());
    }
    let job = Job::new()?;
    // SAFETY: both handles are valid; the current process needs no real handle.
    check(unsafe { AssignProcessToJobObject(job.handle.as_raw_handle(), GetCurrentProcess()) })?;
    // Only one thread calls this. A second job must be leaked, not dropped.
    if let Err(job) = FAMILY.set(job) {
        std::mem::forget(job);
    }
    Ok(())
}

/// Whether the process belongs to the family.
pub fn is_family(id: u32) -> bool {
    FAMILY.get().is_some_and(|family| family.contains(id))
}

/// Makes `end_family` also take care of a process of the browser that is not in the family. The
/// browser itself must have just reported `id`, so that it cannot belong to a stranger.
pub fn expect_end(id: u32) {
    if let Some(process) = open_process(id).filter(is_browser) {
        ENDING.lock().unwrap().insert(id, process);
    }
}

/// Whether all cancelled and expected processes have ended.
pub fn all_ended() -> bool {
    let mut ending = ENDING.lock().unwrap();
    ending.retain(|_, process| !has_ended(process));
    ending.is_empty()
}

fn is_browser(process: &OwnedHandle) -> bool {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle is valid, and the pointer and length describe `path`.
    let found = check(unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
    });
    let path = String::from_utf16_lossy(&path[..length as usize]).to_lowercase();
    found.is_ok() && path.ends_with(r"\msedgewebview2.exe")
}

fn open_process(id: u32) -> Option<OwnedHandle> {
    let access = PROCESS_SYNCHRONIZE | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
    // SAFETY: a null result is handled; otherwise nothing else owns the handle.
    unsafe {
        let raw = OpenProcess(access, 0, id);
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
}

/// The processes of a session that is being replaced while PoofPC goes on.
#[derive(Default)]
pub struct Leaving(HashMap<u32, OwnedHandle>);

/// Everything in the family except this process, and everything that was cancelled. Call it when the
/// old session has been told to stop and before the next one starts anything.
pub fn leave() -> Leaving {
    let mut leaving = Leaving::default();
    if let Some(family) = FAMILY.get() {
        leaving.0.extend(family.others(&leaving.0));
    }
    leaving.add_cancelled();
    leaving
}

impl Leaving {
    /// Processes that were cancelled a moment later than the rest.
    pub fn add_cancelled(&mut self) {
        // The list keeps its own handles, because the browser of the next session may need them.
        for (id, process) in ENDING.lock().unwrap().iter() {
            if let Ok(process) = process.try_clone() {
                self.0.insert(*id, process);
            }
        }
    }

    /// A process of the old browser, as the browser itself has just reported it.
    pub fn add_browser(&mut self, id: u32) {
        if let Some(process) = open_process(id).filter(is_browser) {
            self.0.insert(id, process);
        }
    }

    pub fn add(&mut self, others: Leaving) {
        self.0.extend(others.0);
    }

    /// Makes `all_ended` and `end_family` wait for these too.
    pub fn expect(&self) {
        let mut ending = ENDING.lock().unwrap();
        for (id, process) in &self.0 {
            if let Ok(process) = process.try_clone() {
                ending.insert(*id, process);
            }
        }
    }

    /// Like `end_family`, but only for these processes.
    pub fn end(mut self, patience: Duration) -> bool {
        wait_for_end(&mut self.0, patience, |_| {})
    }
}

/// Waits until the rest of the family and all cancelled and expected processes have exited, and
/// ends whatever is left after `patience`. Returns whether all of it is gone.
pub fn end_family(patience: Duration) -> bool {
    let mut known = std::mem::take(&mut *ENDING.lock().unwrap());
    wait_for_end(&mut known, patience, |known| {
        if let Some(family) = FAMILY.get() {
            let processes = family.others(known);
            known.extend(processes);
        }
    })
}

fn wait_for_end(
    known: &mut HashMap<u32, OwnedHandle>,
    patience: Duration,
    look_for_more: impl Fn(&mut HashMap<u32, OwnedHandle>),
) -> bool {
    let start = Instant::now();
    loop {
        look_for_more(known);
        known.retain(|_, process| !has_ended(process));
        if known.is_empty() {
            return true;
        }
        if start.elapsed() > patience + Duration::from_secs(5) {
            return false;
        }
        if start.elapsed() > patience {
            for process in known.values() {
                // SAFETY: the handle is valid and allows this. Failure means it is already ending.
                unsafe { TerminateProcess(process.as_raw_handle(), 1) };
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What some processes use together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// The processor time since they started.
    pub cpu: Duration,
    /// Memory that they do not share, in bytes.
    pub memory: u64,
}

fn usage<'a>(processes: impl Iterator<Item = &'a OwnedHandle>) -> Usage {
    let mut sum = Usage::default();
    for process in processes {
        let one = usage_of(process.as_raw_handle());
        sum.cpu += one.cpu;
        sum.memory += one.memory;
    }
    sum
}

fn usage_of(process: std::os::windows::io::RawHandle) -> Usage {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the handle is valid, and all pointers refer to live values of the given size. After a
    // failure they stay zero.
    unsafe {
        GetProcessTimes(process, created, exited, kernel, user);
        K32GetProcessMemoryInfo(process, (&raw mut memory).cast(), size);
    }
    let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Usage {
        cpu: Duration::from_nanos((ticks(kernel) + ticks(user)) * 100),
        memory: memory.PrivateUsage as u64,
    }
}

/// What PoofPC itself uses.
pub fn own_usage() -> Usage {
    // SAFETY: no arguments; this pseudo handle is always valid.
    usage_of(unsafe { GetCurrentProcess() })
}

/// What all processes of the browser use.
pub fn browser_usage() -> Usage {
    let Some(family) = FAMILY.get() else {
        return Usage::default();
    };
    let processes = family.others(&HashMap::new());
    usage(processes.iter().map(|p| &p.1).filter(|p| is_browser(p)))
}

impl Job {
    /// What the processes that are running now use.
    pub fn usage(&self) -> Usage {
        usage(self.others(&HashMap::new()).iter().map(|p| &p.1))
    }

    /// Opens the processes in the job, except this one and those already `known`.
    fn others(&self, known: &HashMap<u32, OwnedHandle>) -> Vec<(u32, OwnedHandle)> {
        #[repr(C)]
        struct List {
            assigned: u32,
            listed: u32,
            ids: [usize; 1024],
        }
        // SAFETY: an all-zero value is valid for this plain struct.
        let mut list: List = unsafe { zeroed() };
        // SAFETY: the pointer and size describe `list`, which has the documented layout. If it were
        // too small, it would hold as many ids as fit.
        unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle(),
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                size_of::<List>() as u32,
                std::ptr::null_mut(),
            )
        };
        let ids = list.ids.iter().take(list.listed as usize);
        ids.map(|id| *id as u32)
            .filter(|id| *id != std::process::id() && !known.contains_key(id))
            .filter_map(|id| Some((id, self.open_member(id)?)))
            .collect()
    }

    pub fn contains(&self, id: u32) -> bool {
        self.open_member(id).is_some()
    }

    /// Nothing if the process has ended, even if its id already belongs to a stranger.
    fn open_member(&self, id: u32) -> Option<OwnedHandle> {
        let process = open_process(id)?;
        let mut member = 0;
        // SAFETY: both handles are valid and `member` outlives the call.
        let asked = check(unsafe {
            IsProcessInJob(
                process.as_raw_handle(),
                self.handle.as_raw_handle(),
                &mut member,
            )
        });
        (asked.is_ok() && member != 0).then_some(process)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    /// The ids of the other processes in the family.
    pub fn family_ids() -> Vec<u32> {
        let others = FAMILY.get().map(|f| f.others(&HashMap::new()));
        others
            .unwrap_or_default()
            .into_iter()
            .map(|o| o.0)
            .collect()
    }

    /// What still runs of the family and of these ids: the processor time and memory of each.
    pub fn running(ids: &[u32]) -> Vec<(u32, Duration, u64)> {
        let mut all = family_ids();
        all.extend(ids.iter().filter(|id| !family_ids().contains(id)));
        let open = |id: u32| Some((id, open_process(id).filter(|p| !has_ended(p))?));
        all.into_iter()
            .filter_map(open)
            .map(|(id, process)| (id, usage_of(process.as_raw_handle())))
            .map(|(id, used)| (id, used.cpu, used.memory >> 20))
            .collect()
    }

    /// The ids of the processes that are expected to end.
    pub fn ending_ids() -> Vec<u32> {
        ENDING.lock().unwrap().keys().copied().collect()
    }

    /// Whether new processes start outside the family, as when Windows Explorer starts them.
    pub fn let_out(out: bool) {
        found_family().unwrap();
        // SAFETY: an all-zero value is valid for this plain C struct.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if out {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        }
        // SAFETY: the job handle is valid, and the pointer and size describe `info`.
        check(unsafe {
            SetInformationJobObject(
                FAMILY.get().unwrap().handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })
        .unwrap();
    }

    /// A handle that only allows waiting for the process.
    pub fn watch(id: u32) -> OwnedHandle {
        // SAFETY: the result is checked and nothing else owns it.
        unsafe {
            let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
            assert!(!raw.is_null(), "process {id} is not running");
            OwnedHandle::from_raw_handle(raw)
        }
    }

    pub fn ends_within(process: &OwnedHandle, time: Duration) -> bool {
        // SAFETY: the handle is valid and may be waited on.
        unsafe { WaitForSingleObject(process.as_raw_handle(), time.as_millis() as u32) == 0 }
    }

    /// Not a test by itself: a process that founds a family with one child, started the plain way.
    #[test]
    fn helper_family() {
        let Some(task) = std::env::var_os("POOFPC_TEST_FAMILY") else {
            return;
        };
        assert!(end_family(Duration::ZERO), "there is no family yet");
        found_family().unwrap();
        found_family().unwrap();
        if task == "leave" {
            let cancelled = Job::new().unwrap();
            let mut stopped = cancelled.spawn(&mut sleeper()).unwrap();
            let mut old = sleeper().spawn().unwrap();
            cancelled.cancel();
            let leaving = leave();
            // This one belongs to the next session.
            let mut new = sleeper().spawn().unwrap();
            assert!(leaving.end(Duration::from_millis(200)));
            assert!(stopped.try_wait().unwrap().is_some());
            assert!(old.try_wait().unwrap().is_some());
            assert!(new.try_wait().unwrap().is_none(), "the new session was hit");
            assert_eq!(family_ids(), [new.id()]);
            assert!(end_family(Duration::ZERO));
            assert!(new.try_wait().unwrap().is_some());
            println!("ENDED");
            return;
        }
        if task == "cancel" {
            for _ in 0..200 {
                let job = Job::new().unwrap();
                let mut child = job.spawn(&mut sleeper()).unwrap();
                job.cancel();
                assert!(end_family(Duration::from_secs(5)));
                assert!(child.try_wait().unwrap().is_some(), "still ending");
            }
            println!("ENDED");
            return;
        }
        let mut child = sleeper().spawn().unwrap();
        assert_eq!(family_ids(), [child.id()]);
        println!("\nCHILD {}", child.id());
        if task == "end" {
            let start = Instant::now();
            assert!(end_family(Duration::from_millis(200)));
            assert!(start.elapsed() >= Duration::from_millis(200), "no patience");
            assert!(child.try_wait().unwrap().is_some());
            assert!(family_ids().is_empty());
            println!("ENDED");
        }
        child.wait().unwrap();
    }

    fn family(task: &str) -> (Child, impl Iterator<Item = String>) {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "job::tests::helper_family", "--nocapture"])
            .env("POOFPC_TEST_FAMILY", task)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        (child, lines.map_while(Result::ok))
    }

    fn child_id(lines: &mut impl Iterator<Item = String>) -> u32 {
        let id = lines.find_map(|l| l.strip_prefix("CHILD ").map(|id| id.parse().unwrap()));
        id.expect("the helper should start a child")
    }

    #[test]
    fn a_killed_process_takes_its_whole_family_with_it() {
        let (mut parent, mut lines) = family("wait");
        let child = watch(child_id(&mut lines));
        assert!(!ends_within(&child, Duration::from_millis(100)));
        parent.kill().unwrap();
        parent.wait().unwrap();
        assert!(ends_within(&child, Duration::from_secs(5)));
    }

    #[test]
    fn ending_the_family_spares_the_process_itself() {
        let (mut parent, mut lines) = family("end");
        child_id(&mut lines);
        assert!(lines.any(|l| l == "ENDED"));
        assert!(parent.wait().unwrap().success());
    }

    #[test]
    fn leaving_ends_the_old_processes_and_spares_the_new_ones() {
        let (mut parent, mut lines) = family("leave");
        assert!(lines.any(|l| l == "ENDED"));
        assert!(parent.wait().unwrap().success());
    }

    #[test]
    fn processes_of_a_cancelled_job_are_waited_for_until_they_have_ended() {
        let (mut parent, mut lines) = family("cancel");
        assert!(lines.any(|l| l == "ENDED"));
        assert!(parent.wait().unwrap().success());
    }

    /// Not a test by itself: a child process that just stays alive.
    #[test]
    fn helper_sleep() {
        if std::env::var_os("POOFPC_TEST_SLEEP").is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    pub fn sleeper() -> Command {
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
    fn usage_counts_the_children_of_a_job() {
        let job = Job::new().unwrap();
        assert_eq!(job.usage(), Usage::default());
        let mut child = job.spawn(&mut sleeper()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let used = job.usage();
        assert!(
            used.memory > 100_000 && used.cpu < Duration::from_secs(60),
            "{used:?}"
        );
        assert!(own_usage().memory > 100_000);
        job.cancel();
        assert!(exits_soon(&mut child));
        assert_eq!(job.usage(), Usage::default());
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
