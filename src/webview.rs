//! The web engine: one WebView2, installed with Windows, that keeps all its data in the session.
//!
//! Everything here runs on the UI thread, which also delivers WebView2's callbacks.

use crate::job;
use crate::vpath::is_reparse_point;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CoTaskMemPWSTR, CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, take_pwstr,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::core::{Interface, PCWSTR, PWSTR, Result};

pub struct Engine(Rc<Shared>);

struct Shared {
    /// Called whenever something has changed.
    wake: Box<dyn Fn()>,
    state: RefCell<State>,
}

enum State {
    Starting,
    Ready(View),
    Failed(Failure),
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The WebView2 runtime is not installed.
    Missing,
    /// Its data would not have stayed inside the session.
    Unsafe,
    Other(String),
}

struct View {
    controller: ICoreWebView2Controller,
    page: ICoreWebView2,
}

impl From<windows::core::Error> for Failure {
    fn from(e: windows::core::Error) -> Self {
        Failure::Other(e.message())
    }
}

/// The version of the installed runtime, if there is one.
pub fn runtime() -> Option<String> {
    let mut version = PWSTR::null();
    // SAFETY: a null folder means "the installed runtime"; `version` outlives the call.
    unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.ok()?;
    Some(take_pwstr(version)).filter(|v| !v.is_empty())
}

impl Engine {
    /// Starts the engine inside the window `parent`, with all its data in the folder `data`.
    pub fn start(parent: isize, data: &Path, wake: impl Fn() + 'static) -> Self {
        let engine = Engine(Rc::new(Shared {
            wake: Box::new(wake),
            state: RefCell::new(State::Starting),
        }));
        if let Err(failure) = engine.0.begin(HWND(parent as *mut _), data) {
            *engine.0.state.borrow_mut() = State::Failed(failure);
        }
        engine
    }

    pub fn failure(&self) -> Option<Failure> {
        match &*self.0.state.borrow() {
            State::Failed(failure) => Some(failure.clone()),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(&*self.0.state.borrow(), State::Ready(_))
    }

    pub fn go(&self, address: &str) {
        if let State::Ready(view) = &*self.0.state.borrow() {
            let address = CoTaskMemPWSTR::from(address);
            // SAFETY: the address outlives the call.
            let _ = unsafe { view.page.Navigate(*address.as_ref().as_pcwstr()) };
        }
    }

    /// Closes the page and asks the engine's processes to exit. `job::end_family` waits for them.
    pub fn close(self) {
        // An engine that is still starting would go on starting processes, so let it finish first.
        let end = Instant::now() + Duration::from_secs(5);
        while matches!(&*self.0.state.borrow(), State::Starting) && Instant::now() < end {
            handle_messages();
            std::thread::sleep(Duration::from_millis(5));
        }
        let state = self.0.state.replace(State::Closed);
        if let State::Ready(view) = state {
            // SAFETY: called on the thread that created the controller.
            let _ = unsafe { view.controller.Close() };
        }
    }
}

impl Shared {
    fn begin(self: &Rc<Self>, parent: HWND, data: &Path) -> std::result::Result<(), Failure> {
        if runtime().is_none() {
            return Err(Failure::Missing);
        }
        let real =
            std::fs::symlink_metadata(data).is_ok_and(|m| m.is_dir() && !is_reparse_point(&m));
        if !real {
            return Err(Failure::Unsafe);
        }
        // These variables can move the engine's data elsewhere or weaken it.
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .to_uppercase()
                .starts_with("WEBVIEW2_")
            {
                // SAFETY: always sound on Windows.
                unsafe { std::env::remove_var(name) };
            }
        }
        job::found_family().map_err(|e| Failure::Other(e.to_string()))?;

        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: nothing else uses the options yet. The folder string outlives the call, and the
        // apartment is the one winit already set up.
        unsafe {
            options.set_exclusive_user_data_folder_access(true);
            // Crash reports stay here instead of going to Microsoft.
            options.set_is_custom_crash_reporting_enabled(true);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let shared = self.clone();
            let expected = data.to_owned();
            let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |result, environment| {
                    let environment =
                        result.and(environment.ok_or_else(windows::core::Error::empty));
                    match environment {
                        Ok(environment) => shared.create_view(parent, &expected, &environment),
                        Err(e) => shared.finish(Err(e.into())),
                    }
                    Ok(())
                },
            ));
            let folder = CoTaskMemPWSTR::from(plain(data).to_string_lossy().as_ref());
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                *folder.as_ref().as_pcwstr(),
                &ICoreWebView2EnvironmentOptions::from(options),
                &created,
            )?;
        }
        Ok(())
    }

    fn create_view(
        self: &Rc<Self>,
        parent: HWND,
        expected: &Path,
        from: &ICoreWebView2Environment,
    ) {
        // A policy of the administrator can still redirect the data. Then there is no browser.
        if data_folder(from).is_none_or(|folder| !same_folder(&folder, expected)) {
            return self.finish(Err(Failure::Unsafe));
        }
        let shared = self.clone();
        let created = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let controller = result.and(controller.ok_or_else(windows::core::Error::empty));
                shared.finish(controller.and_then(View::new).map_err(Failure::from));
                Ok(())
            },
        ));
        // SAFETY: the parent window lives as long as the app.
        if let Err(e) = unsafe { from.CreateCoreWebView2Controller(parent, &created) } {
            self.finish(Err(e.into()));
        }
    }

    fn finish(&self, result: std::result::Result<View, Failure>) {
        let mut state = self.state.borrow_mut();
        match (result, &*state) {
            (Ok(view), State::Starting) => *state = State::Ready(view),
            (Err(failure), State::Starting) => *state = State::Failed(failure),
            // SAFETY: called on the thread that created the controller.
            (Ok(view), _) => _ = unsafe { view.controller.Close() },
            (Err(_), _) => {}
        }
        drop(state);
        (self.wake)();
    }
}

impl View {
    fn new(controller: ICoreWebView2Controller) -> Result<Self> {
        // SAFETY: plain getters and setters on the thread that created the controller.
        unsafe {
            let page = controller.CoreWebView2()?;
            let view = View { controller, page };
            view.restrict()?;
            Ok(view)
        }
    }

    /// Turns off everything a throwaway browser must not do. An engine that refuses is not used.
    unsafe fn restrict(&self) -> Result<()> {
        // SAFETY: as in `new`.
        unsafe {
            let settings: ICoreWebView2Settings4 = self.page.Settings()?.cast()?;
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
        }
        Ok(())
    }
}

fn data_folder(environment: &ICoreWebView2Environment) -> Option<PathBuf> {
    let environment: ICoreWebView2Environment7 = environment.cast().ok()?;
    let mut folder = PWSTR::null();
    // SAFETY: `folder` outlives the call, and `take_pwstr` frees what it receives.
    unsafe { environment.UserDataFolder(&mut folder).ok()? };
    Some(PathBuf::from(take_pwstr(folder)))
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// WebView2 does not accept the `\\?\` form.
fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_owned(),
    }
}

/// Delivers waiting window messages, and with them WebView2's callbacks.
fn handle_messages() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };
    // SAFETY: `message` is a plain struct that outlives the calls.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// These tests drive the real WebView2. Each browser runs in its own helper process, as in real use.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::tests::{ends_within, family_ids, watch};
    use crate::session::{CleanReport, Session, clean_leftovers};
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::mpsc::{Receiver, channel};

    /// Windows 11 and CI have WebView2, so there these tests must run.
    fn has_runtime() -> bool {
        let found = runtime().is_some();
        assert!(
            found || std::env::var_os("CI").is_none(),
            "CI needs WebView2"
        );
        found
    }

    fn hidden_window() -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_OVERLAPPEDWINDOW};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut;
        // SAFETY: a standard window class, and no optional arguments.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                800,
                600,
                null(),
                null(),
                null(),
                null(),
            )
        };
        assert!(!window.is_null());
        window as isize
    }

    /// Not a test by itself: a process with a session and a browser, controlled through its input.
    #[test]
    fn helper_browser() {
        let Some(root) = std::env::var_os("POOFPC_TEST_BROWSER") else {
            return;
        };
        let session = Session::create(Path::new(&root)).unwrap();
        println!("\nSESSION {}", session.files().parent().unwrap().display());
        let (send, orders) = channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(std::result::Result::ok) {
                send.send(line).unwrap();
            }
        });
        let mut engine = None;
        let mut announced = false;
        loop {
            handle_messages();
            std::thread::sleep(Duration::from_millis(5));
            if let Some(e) = engine.as_ref().filter(|_| !announced) {
                let e: &Engine = e;
                announced = e.is_ready() || e.failure().is_some();
                if e.is_ready() {
                    println!(
                        "READY {}",
                        family_ids()
                            .iter()
                            .map(u32::to_string)
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                } else if let Some(failure) = e.failure() {
                    println!("FAILED {failure:?} {}", family_ids().len());
                }
            }
            let Ok(order) = orders.try_recv() else {
                continue;
            };
            match order.split_once(' ').unwrap_or((&order, "")) {
                ("open", _) => {
                    engine = Some(Engine::start(hidden_window(), &session.browser(), || {}))
                }
                ("go", address) => engine.as_ref().unwrap().go(address),
                ("close", when) => {
                    if when == "while starting" {
                        let starting = Engine::start(hidden_window(), &session.browser(), || {});
                        while family_ids().is_empty() {
                            handle_messages();
                        }
                        assert!(!starting.is_ready() && starting.failure().is_none());
                        engine = Some(starting);
                    }
                    let mut processes: Vec<_> = family_ids().into_iter().map(watch).collect();
                    if let Some(engine) = engine {
                        engine.close();
                    }
                    processes.extend(family_ids().into_iter().map(watch));
                    let start = Instant::now();
                    let patience = Duration::from_secs(10);
                    let gone = job::end_family(patience);
                    let forced = start.elapsed() >= patience;
                    processes.retain(|p| !ends_within(p, Duration::ZERO));
                    println!("GONE {gone}, forced {forced}, running {}", processes.len());
                    println!("DELETED {:?}", session.close());
                    return;
                }
                _ => panic!("unknown order {order}"),
            }
        }
    }

    struct Browser {
        process: Child,
        orders: ChildStdin,
        lines: Box<dyn Iterator<Item = String>>,
        session: PathBuf,
    }

    impl Browser {
        fn new(root: &Path) -> Self {
            let mut process = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "webview::tests::helper_browser", "--nocapture"])
                .env("POOFPC_TEST_BROWSER", root)
                // An attempt to move the data out of the session.
                .env(
                    "WEBVIEW2_USER_DATA_FOLDER",
                    root.parent().unwrap().join("elsewhere"),
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let orders = process.stdin.take().unwrap();
            let lines = BufReader::new(process.stdout.take().unwrap()).lines();
            let mut browser = Browser {
                process,
                orders,
                lines: Box::new(lines.map_while(std::result::Result::ok)),
                session: PathBuf::new(),
            };
            browser.session = PathBuf::from(browser.hear("SESSION "));
            browser
        }

        fn order(&mut self, order: &str) {
            writeln!(self.orders, "{order}").unwrap();
        }

        fn hear(&mut self, what: &str) -> String {
            let line = self.lines.find_map(|l| {
                let other = ["READY ", "FAILED "].contains(&what)
                    && (l.starts_with("READY ") || l.starts_with("FAILED "));
                let heard = l.strip_prefix(what).map(str::to_owned);
                assert!(heard.is_some() || !other, "expected {what}, got {l}");
                heard
            });
            line.unwrap_or_else(|| panic!("the helper ended before saying {what}"))
        }

        /// Opens the browser and returns its processes.
        fn open(&mut self) -> Vec<std::os::windows::io::OwnedHandle> {
            self.order("open");
            let ids = self.hear("READY ");
            let ids: Vec<u32> = ids.split(' ').map(|id| id.parse().unwrap()).collect();
            ids.into_iter().map(watch).collect()
        }

        fn close(self) {
            self.close_with("close");
        }

        fn close_with(mut self, order: &str) {
            self.order(order);
            let gone = self.hear("GONE ");
            assert_eq!(gone, "true, forced false, running 0");
            assert_eq!(self.hear("DELETED "), "Ok(())");
            assert!(self.process.wait().unwrap().success());
            assert!(!self.session.exists());
        }
    }

    impl Drop for Browser {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    fn root() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path())
            .unwrap()
            .join("PoofPC")
            .join("sessions");
        (tmp, root)
    }

    /// A tiny website. `/set/x` stores the cookie `who=x`; every request reports the cookies it got.
    fn website() -> (String, Receiver<(String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (send, requests) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let send = send.clone();
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0];
                    while !head.ends_with(b"\r\n\r\n") && matches!(stream.read(&mut byte), Ok(1)) {
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    let Some(path) = head.split(' ').nth(1) else {
                        return;
                    };
                    let cookies = head.lines().find_map(|l| {
                        let (name, value) = l.split_once(": ")?;
                        name.eq_ignore_ascii_case("cookie")
                            .then(|| value.to_owned())
                    });
                    let set = path.strip_prefix("/set/").map_or(String::new(), |who| {
                        format!("Set-Cookie: who={who}; Path=/; Max-Age=9999\r\n")
                    });
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\n{set}Connection: close\r\n\r\nhi"
                    );
                    let _ = send.send((path.to_owned(), cookies.unwrap_or_default()));
                });
            }
        });
        (address, requests)
    }

    /// The cookies that arrived with the request for `path`.
    fn cookies(requests: &Receiver<(String, String)>, path: &str) -> String {
        loop {
            let (asked, cookies) = requests.recv_timeout(Duration::from_secs(20)).expect(path);
            if asked == path {
                return cookies;
            }
        }
    }

    #[test]
    fn closing_waits_for_every_browser_process_and_deletes_all_data() {
        if !has_runtime() {
            return;
        }
        let (tmp, root) = root();
        let (site, requests) = website();
        let mut browser = Browser::new(&root);
        let processes = browser.open();
        assert!(!processes.is_empty());
        browser.order(&format!("go {site}/set/a"));
        cookies(&requests, "/set/a");
        let data = browser.session.join("browser");
        assert!(
            fs::read_dir(&data).unwrap().count() > 0,
            "data goes to the session"
        );
        assert!(!root.parent().unwrap().join("elsewhere").exists());
        browser.close();
        for process in &processes {
            assert!(
                ends_within(process, Duration::ZERO),
                "a process outlived the app"
            );
        }
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        drop(tmp);
    }

    #[test]
    fn closing_while_the_browser_starts_leaves_nothing_behind() {
        if !has_runtime() {
            return;
        }
        let (_tmp, root) = root();
        Browser::new(&root).close_with("close while starting");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_killed_app_takes_the_browser_with_it_and_the_next_start_deletes_the_data() {
        if !has_runtime() {
            return;
        }
        let (_tmp, root) = root();
        let (site, requests) = website();
        let mut browser = Browser::new(&root);
        let processes = browser.open();
        browser.order(&format!("go {site}/set/a"));
        cookies(&requests, "/set/a");
        assert_eq!(clean_leftovers(&root).in_use, 1);
        browser.process.kill().unwrap();
        browser.process.wait().unwrap();
        // The next start does not wait for anything either.
        let report = clean_leftovers(&root);
        assert_eq!(
            report,
            CleanReport {
                deleted: 1,
                ..Default::default()
            }
        );
        assert!(!browser.session.exists());
        for process in &processes {
            assert!(
                ends_within(process, Duration::from_secs(2)),
                "a process survived"
            );
        }
    }

    #[test]
    fn two_instances_do_not_share_cookies() {
        if !has_runtime() {
            return;
        }
        let (_tmp, root) = root();
        let (site, requests) = website();
        let (mut a, mut b) = (Browser::new(&root), Browser::new(&root));
        a.open();
        b.open();
        a.order(&format!("go {site}/set/a"));
        cookies(&requests, "/set/a");
        b.order(&format!("go {site}/first"));
        assert_eq!(cookies(&requests, "/first"), "");
        b.order(&format!("go {site}/set/b"));
        cookies(&requests, "/set/b");
        a.order(&format!("go {site}/second"));
        assert_eq!(cookies(&requests, "/second"), "who=a");
        a.close();
        b.order(&format!("go {site}/third"));
        assert_eq!(cookies(&requests, "/third"), "who=b", "b outlives a");
        b.close();
        // A new session starts without any cookies.
        let mut c = Browser::new(&root);
        c.open();
        c.order(&format!("go {site}/fourth"));
        assert_eq!(cookies(&requests, "/fourth"), "");
        c.close();
    }

    #[test]
    fn a_linked_data_folder_is_refused_before_anything_starts() {
        if !has_runtime() {
            return;
        }
        let (tmp, root) = root();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let mut browser = Browser::new(&root);
        let data = browser.session.join("browser");
        fs::remove_dir(&data).unwrap();
        junction::create(&outside, &data).unwrap();
        browser.order("open");
        assert_eq!(browser.hear("FAILED "), "Unsafe 0");
        browser.close();
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert!(outside.exists());
    }

    /// Links that a page could never create, but another program could.
    #[test]
    fn links_inside_live_browser_data_are_not_followed() {
        if !has_runtime() {
            return;
        }
        let (tmp, root) = root();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("canary.txt"), "alive").unwrap();
        let mut browser = Browser::new(&root);
        browser.open();
        junction::create(&outside, browser.session.join("browser").join("link")).unwrap();
        browser.close();
        assert_eq!(
            fs::read_to_string(outside.join("canary.txt")).unwrap(),
            "alive"
        );
    }

    #[test]
    fn a_locked_browser_file_is_deleted_by_the_next_start() {
        if !has_runtime() {
            return;
        }
        use std::os::windows::fs::OpenOptionsExt;
        let (_tmp, root) = root();
        let mut browser = Browser::new(&root);
        browser.open();
        let path = browser.session.join("browser").join("busy");
        let options = &mut fs::OpenOptions::new();
        let busy = options
            .write(true)
            .create(true)
            .share_mode(0)
            .open(path)
            .unwrap();
        browser.order("close");
        assert!(browser.hear("GONE ").starts_with("true"));
        assert!(browser.hear("DELETED ").starts_with("Err(Io"));
        browser.process.wait().unwrap();
        drop(busy);
        assert_eq!(clean_leftovers(&root).deleted, 1);
        assert!(!browser.session.exists());
    }
}
