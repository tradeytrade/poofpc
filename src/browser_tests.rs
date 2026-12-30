//! These tests drive the real WebView2. Each browser runs in its own helper process, as in real use.

use super::*;
use crate::job::{
    self,
    tests::{ends_within, family_ids, watch},
};
use crate::session::{CleanReport, Session, clean_leftovers};
use crate::webview::{handle_messages, runtime};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Windows 11 and CI have WebView2, so there these tests must run.
pub fn has_runtime() -> bool {
    let found = runtime().is_some();
    assert!(
        found || std::env::var_os("CI").is_none(),
        "CI needs WebView2"
    );
    found
}

pub fn hidden_window() -> isize {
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
    let machine = Machine::new(session.files().to_owned(), None);
    let ctx = Context::default();
    let tasks = Tasks::new(ctx.clone());
    let mut browser = Browser::new(Some(hidden_window()), session.browser());
    let mut opened = false;
    let mut announced = false;
    let mut covered = false;
    // How many more browsers start outside the family, and the last one that did.
    let mut escapes = 0;
    let mut outsiders: Vec<u32> = Vec::new();
    let started = Instant::now();
    loop {
        // Otherwise a test that waits for a line that never comes would never end.
        assert!(started.elapsed() < Duration::from_secs(90), "too slow");
        handle_messages();
        std::thread::sleep(Duration::from_millis(15));
        frame(&ctx, &mut browser, &machine, &tasks, covered);
        let mut ending = job::tests::ending_ids();
        ending.sort_unstable();
        if !ending.is_empty() && !outsiders.iter().any(|id| ending.contains(id)) {
            println!("OUTSIDE {}", ending.len());
            outsiders = ending;
            escapes -= 1;
            job::tests::let_out(escapes > 0);
        }
        if let Some(e) = browser.engine.as_ref().filter(|_| !announced) {
            announced = e.is_ready() || e.failure().is_some();
            if e.is_ready() {
                let ids: Vec<_> = family_ids().iter().map(u32::to_string).collect();
                println!("READY {}", ids.join(" "));
            } else if let Some(failure) = e.failure() {
                println!("FAILED {failure:?} {}", family_ids().len());
            }
        }
        let Ok(order) = orders.try_recv() else {
            continue;
        };
        match order.split_once(' ').unwrap_or((&order, "")) {
            ("open", _) => {
                browser.open(&ctx);
                opened = true;
            }
            ("escape", times) => {
                escapes = times.parse().unwrap();
                job::tests::let_out(true);
            }
            ("go", address) => browser.go(address.to_owned()),
            ("clear", _) => browser.clear_data(),
            ("leave", _) => browser.leave(),
            ("hurry", _) => browser.patience = Duration::ZERO,
            ("cover", _) => covered = true,
            ("uncover", _) => covered = false,
            ("cancel", _) => browser.downloads[0].download.cancel(),
            ("state", _) => {
                let downloads = browser.downloads.iter();
                let downloads: Vec<_> = downloads
                    .map(|d| format!("{} {:?} {:?}", d.name, d.progress, d.error))
                    .collect();
                let cover = match browser.cover {
                    Cover::None => "live",
                    Cover::Freezing(_) => "freezing",
                    Cover::Frozen if browser.picture.is_some() => "picture",
                    Cover::Frozen => "blank",
                };
                println!(
                    "STATE {} | {} | {} | {cover} | {}",
                    browser.page.address,
                    browser.page.title,
                    browser.note,
                    downloads.join(", ")
                );
            }
            ("close", when) => {
                if when == "while starting" {
                    browser.open(&ctx);
                    while family_ids().is_empty() && escapes == 0 {
                        handle_messages();
                    }
                    let starting = browser.engine.as_ref().unwrap();
                    assert!(!starting.is_ready() && starting.failure().is_none());
                }
                let mut processes: Vec<_> = family_ids().into_iter().map(watch).collect();
                assert!(opened || when == "while starting" || processes.is_empty());
                tasks.cancel_all();
                browser.close();
                processes.extend(family_ids().into_iter().map(watch));
                let outside = job::tests::ending_ids();
                assert!(!outside.is_empty() || when != "while starting" || escapes == 0);
                processes.extend(outside.iter().copied().map(watch));
                let start = Instant::now();
                let patience = Duration::from_secs(10);
                let report =
                    explain_slow_closing(Path::new(&root).with_file_name("probe"), outside.clone());
                let gone = job::end_family(patience);
                let forced = start.elapsed() >= patience;
                report();
                processes.retain(|p| !ends_within(p, Duration::ZERO));
                println!("GONE {gone}, forced {forced}, running {}", processes.len());
                println!("DELETED {:?}", session.close());
                return;
            }
            _ => panic!("unknown order {order}"),
        }
    }
}

/// Tells on the error output how closing went, and why if it was slow: what still ran and whether it was
/// working, and how long the disk and a short sleep took at worst. Checks nothing.
fn explain_slow_closing(probe: PathBuf, outside: Vec<u32>) -> impl FnOnce() {
    let start = Instant::now();
    let (stop, stopped) = channel::<()>();
    let watcher = std::thread::spawn(move || {
        let mut slowest = [Duration::ZERO; 2];
        let mut left = Vec::new();
        let pause = Duration::from_millis(400);
        let ended = |r| r != Err(std::sync::mpsc::RecvTimeoutError::Timeout);
        loop {
            let before = Instant::now();
            if ended(stopped.recv_timeout(pause)) {
                break;
            }
            slowest[0] = slowest[0].max(before.elapsed().saturating_sub(pause));
            let before = Instant::now();
            let written = fs::File::create(&probe).and_then(|mut f| {
                f.write_all(&[1; 4096])?;
                f.sync_all()
            });
            slowest[1] = slowest[1].max(before.elapsed());
            let _ = written.and_then(|()| fs::remove_file(&probe));
            let seconds = start.elapsed().as_secs();
            if seconds % 3 == 2 && left.last().is_none_or(|(s, _)| *s != seconds) {
                left.push((seconds, job::tests::running(&outside)));
            }
        }
        (slowest, left)
    });
    move || {
        let took = start.elapsed();
        drop(stop);
        let ([sleep, disk], left) = watcher.join().unwrap();
        eprintln!("closing took {took:?}, slowest sleep {sleep:?}, disk {disk:?}, {left:?}");
    }
}

/// One frame of an app that consists of the browser window, and maybe something above it.
fn frame(ctx: &Context, browser: &mut Browser, machine: &Machine, tasks: &Tasks, covered: bool) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        browser.update(ui.ctx(), machine, tasks);
        let window = egui::Window::new("Browser").id(Id::unique("window"));
        let window = window.fixed_rect(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 500.0)));
        let shown = window.show(ui.ctx(), |ui| browser.show(ui)).unwrap();
        if covered {
            let area = egui::Area::new(Id::unique("menu")).order(egui::Order::Foreground);
            let area = area.fixed_pos(egui::pos2(100.0, 100.0));
            area.show(ui.ctx(), |ui| ui.allocate_space(vec2(50.0, 50.0)));
        }
        browser.arrange(ui.ctx(), Some(shown.response.layer_id));
    });
    output.textures_delta.clear();
}

struct Helper {
    process: Child,
    orders: ChildStdin,
    lines: Box<dyn Iterator<Item = String>>,
    session: PathBuf,
}

impl Helper {
    fn new(root: &Path) -> Self {
        let mut process = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "browser::engine_tests::helper_browser",
                "--nocapture",
            ])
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
        let mut browser = Helper {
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

    /// Asks for the state until it is as expected.
    fn wait(&mut self, what: &str, ready: impl Fn(&str) -> bool) -> String {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.order("state");
            let state = self.hear("STATE ");
            if ready(&state) {
                return state;
            }
            assert!(Instant::now() < end, "waiting for {what}, last: {state}");
            std::thread::sleep(Duration::from_millis(20));
        }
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

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Tests with a browser take turns. Each one starts several processes that write a lot to the disk when
/// they start and end, and on a slow disk that many at once do not end in the time they get.
pub fn take_turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The folder of one test, which also holds its turn.
struct Folder(
    tempfile::TempDir,
    #[expect(dead_code)] MutexGuard<'static, ()>,
);

impl Folder {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

fn root() -> (Folder, PathBuf) {
    let tmp = Folder(tempfile::tempdir().unwrap(), take_turn());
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
                let _ = send.send((path.to_owned(), cookies.unwrap_or_default()));
                respond(&mut stream, path);
            });
        }
    });
    (address, requests)
}

fn respond(stream: &mut TcpStream, path: &str) {
    let mut headers = String::from("Content-Type: text/html\r\n");
    let mut body = "hi".to_owned();
    if let Some(who) = path.strip_prefix("/set/") {
        headers += &format!("Set-Cookie: who={who}; Path=/; Max-Age=9999\r\n");
    } else if let Some(name) = path.strip_prefix("/file/") {
        headers += &format!("Content-Disposition: attachment; filename=\"{name}\"\r\n");
    } else if path == "/slow" {
        let head = "HTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename=slow.bin\r\n\
                    Content-Length: 50000000\r\n\r\n";
        let mut alive = stream.write_all(head.as_bytes()).is_ok();
        while alive {
            alive = stream.write_all(&[7; 50_000]).is_ok();
            std::thread::sleep(Duration::from_millis(20));
        }
        return;
    } else if let Some(script) = PAGES.iter().find(|p| p.0 == path) {
        body = format!("<title>{path}</title><script>{}</script>", script.1);
    }
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Pages that try something and report the result as a request.
const PAGES: &[(&str, &str)] = &[
    (
        "/opener",
        "window.open('/popup', '_blank', 'width=300,height=300')",
    ),
    ("/mail", "location = 'mailto:me@example.com'"),
    (
        "/permissions",
        "navigator.geolocation.getCurrentPosition(
            () => fetch('/location/allowed'), e => fetch('/location/' + e.code));
        Notification.requestPermission().then(p => fetch('/notifications/' + p));
        for (const what of ['audio', 'video'])
            navigator.mediaDevices.getUserMedia({[what]: true}).then(
                () => fetch(`/${what}/allowed`), e => fetch(`/${what}/` + e.name));",
    ),
    (
        "/store",
        "localStorage.kept = 'yes'; document.cookie = 'session=1'; fetch('/stored')",
    ),
    (
        "/read",
        "fetch(`/kept/${localStorage.kept}/${document.cookie || 'none'}`)",
    ),
];

/// Waits for a request whose path starts with `path` and returns the rest of it.
fn report(requests: &Receiver<(String, String)>, path: &str) -> String {
    loop {
        let (asked, _) = requests.recv_timeout(Duration::from_secs(20)).expect(path);
        if let Some(rest) = asked.strip_prefix(path) {
            return rest.to_owned();
        }
    }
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
    let mut browser = Helper::new(&root);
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
    Helper::new(&root).close_with("close while starting");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn a_killed_app_takes_the_browser_with_it_and_the_next_start_deletes_the_data() {
    if !has_runtime() {
        return;
    }
    let (_tmp, root) = root();
    let (site, requests) = website();
    let mut browser = Helper::new(&root);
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
    let (mut a, mut b) = (Helper::new(&root), Helper::new(&root));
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
    let mut c = Helper::new(&root);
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
    let mut browser = Helper::new(&root);
    let data = browser.session.join("browser");
    fs::remove_dir(&data).unwrap();
    junction::create(&outside, &data).unwrap();
    browser.order("open");
    assert_eq!(browser.hear("FAILED "), "Unsafe 0");
    browser.close();
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert!(outside.exists());
}

/// WebView2 can let Windows Explorer start the browser. It must not be used then.
#[test]
fn a_browser_outside_the_family_is_replaced() {
    if !has_runtime() {
        return;
    }
    let (_tmp, root) = root();
    let (site, requests) = website();
    let mut browser = Helper::new(&root);
    browser.order("escape 1");
    browser.order("open");
    browser.order(&format!("go {site}/start"));
    assert_ne!(browser.hear("OUTSIDE "), "0");
    assert!(
        !browser.hear("READY ").is_empty(),
        "it should be in the family"
    );
    report(&requests, "/start");
    browser.close();
}

#[test]
fn a_browser_that_always_starts_outside_is_not_used_and_ends() {
    if !has_runtime() {
        return;
    }
    let (_tmp, root) = root();
    let mut browser = Helper::new(&root);
    browser.order("escape 9");
    browser.order("open");
    assert_eq!(browser.hear("FAILED "), "Outside 0");
    browser.close();
}

#[test]
fn closing_while_a_browser_starts_outside_waits_for_it() {
    if !has_runtime() {
        return;
    }
    let (_tmp, root) = root();
    let mut browser = Helper::new(&root);
    browser.order("escape 9");
    browser.close_with("close while starting");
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
    let mut browser = Helper::new(&root);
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
    let mut browser = Helper::new(&root);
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

/// A session, a website and an open browser.
macro_rules! open_browser {
    ($tmp:ident, $root:ident, $site:ident, $requests:ident, $browser:ident) => {
        if !has_runtime() {
            return;
        }
        let ($tmp, $root) = root();
        let ($site, $requests) = website();
        let mut $browser = Helper::new(&$root);
        $browser.open();
    };
}

#[test]
fn only_web_addresses_open() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/start"));
    report(&requests, "/start");
    browser.wait("the page", |s| s.contains("/start |"));
    for address in [
        "file:///C:/Windows/win.ini",
        "edge://version",
        "edge://settings",
        "view-source:https://example.com",
        "data:text/html,hi",
        "mailto:me@example.com",
        "ms-settings:privacy",
        "search-ms:query=x",
    ] {
        browser.order(&format!("go {address}"));
        let state = browser.wait(address, |s| s.contains("Only http and https"));
        assert!(
            state.starts_with(&site) && state.contains("/start |"),
            "{state}"
        );
    }
    // The same from inside a page.
    browser.order(&format!("go {site}/mail"));
    browser.wait("the blocked link", |s| {
        s.contains("/mail |") && s.contains("Only http and https")
    });
    browser.close();
}

#[test]
fn popups_open_in_the_same_view() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/opener"));
    report(&requests, "/popup");
    browser.wait("the popup", |s| s.contains("/popup |"));
    browser.close();
}

#[test]
fn pages_get_no_camera_microphone_location_or_notifications() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/permissions"));
    let mut answers: Vec<String> = Vec::new();
    while answers.len() < 4 {
        let answer = report(&requests, "/");
        if answer.contains('/') {
            answers.push(answer);
        }
    }
    answers.sort();
    let [audio, location, notifications, video] = answers.as_slice() else {
        unreachable!();
    };
    // A PC without a camera answers `NotFoundError` before anyone is asked.
    let refused = |a: &str| a.ends_with("/NotAllowedError") || a.ends_with("/NotFoundError");
    assert!(refused(audio) && refused(video), "{answers:?}");
    assert_eq!(location, "location/1");
    assert_eq!(notifications, "notifications/denied");
    browser.close();
}

#[test]
fn data_survives_closing_the_window_but_not_clearing_it() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/store"));
    report(&requests, "/stored");
    browser.order("leave");
    browser.wait("the start page", |s| s.starts_with(HOME));
    browser.order(&format!("go {site}/read"));
    assert_eq!(report(&requests, "/kept/"), "yes/session=1");
    browser.order("clear");
    browser.wait("the end of clearing", |s| {
        s.contains("Browsing data cleared.")
    });
    browser.order(&format!("go {site}/read"));
    assert_eq!(report(&requests, "/kept/"), "undefined/none");
    browser.close();
}

#[test]
fn downloads_stay_inside_the_session() {
    open_browser!(tmp, root, site, requests, browser);
    let folder = browser.session.join("files").join("Downloads");
    let names = ["note.txt", "note.txt", "..%5C..%5C..%5Cevil.exe"];
    let mut state = String::new();
    for (i, name) in names.iter().enumerate() {
        browser.order(&format!("go {site}/file/{name}"));
        report(&requests, "/file/");
        state = browser.wait(name, |s| s.matches("Done").count() == i + 1);
    }
    let mut names: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names.len(), 3, "{names:?} {state}");
    assert_eq!(names[1..], ["note (2).txt", "note.txt"]);
    assert!(
        names[0].ends_with("evil.exe") && !names[0].contains('\\'),
        "{names:?}"
    );
    assert_eq!(fs::read_to_string(folder.join("note.txt")).unwrap(), "hi");
    // Nothing next to the session, and nothing but the three folders of the test.
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    browser.close();
}

#[test]
fn a_download_shows_progress_and_can_be_cancelled() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/slow"));
    report(&requests, "/slow");
    browser.wait("progress", |s| {
        s.contains("total: Some(50000000)") && !s.contains("received: 0,")
    });
    browser.order("cancel");
    browser.wait("the end", |s| s.contains("slow.bin Cancelled"));
    let folder = browser.session.join("files").join("Downloads");
    let end = Instant::now() + Duration::from_secs(5);
    while fs::read_dir(&folder).unwrap().count() > 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        fs::read_dir(&folder).unwrap().count(),
        0,
        "a partial file stayed"
    );
    browser.close();
}

#[test]
fn closing_during_a_download_deletes_everything() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/slow"));
    browser.wait("progress", |s| s.contains("total: Some(50000000)"));
    browser.close();
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    drop(requests);
}

#[test]
fn a_linked_downloads_folder_is_refused() {
    open_browser!(tmp, root, site, requests, browser);
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    junction::create(&outside, browser.session.join("files").join("Downloads")).unwrap();
    browser.order(&format!("go {site}/file/note.txt"));
    report(&requests, "/file/");
    browser.wait("the refusal", |s| s.contains("Some("));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    browser.close();
    assert!(outside.is_dir());
}

/// On a slow PC the picture takes longer than the page may stay above a menu.
#[test]
fn a_late_picture_of_a_covered_page_still_arrives() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/start"));
    report(&requests, "/start");
    browser.wait("the page", |s| {
        s.contains("/start |") && s.contains("| live |")
    });
    browser.order("hurry");
    browser.order("cover");
    browser.wait("the picture", |s| s.contains("| picture |"));
    browser.order("uncover");
    browser.wait("the page", |s| s.contains("| live |"));
    browser.close();
}

#[test]
fn a_covered_page_is_replaced_by_its_picture() {
    open_browser!(_tmp, root, site, requests, browser);
    browser.order(&format!("go {site}/start"));
    report(&requests, "/start");
    browser.wait("the page", |s| {
        s.contains("/start |") && s.contains("| live |")
    });
    for _ in 0..3 {
        browser.order("cover");
        browser.wait("the picture", |s| s.contains("| picture |"));
        browser.order("uncover");
        browser.wait("the page", |s| s.contains("| live |"));
    }
    browser.close();
}
