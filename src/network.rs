//! `curl`, `ping` and `nslookup`, without starting a program. Nothing here shows the addresses, names
//! or settings of the real PC and its network.

use crate::fsops::FsError;
use std::net::{IpAddr, Ipv4Addr};
use std::net::{Ipv6Addr, ToSocketAddrs};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
};
use windows_sys::Win32::Networking::WinHttp::*;

/// How often waiting work looks whether it was cancelled.
const CHECK: Duration = Duration::from_millis(30);

/// The name of the pretend PC.
pub const PC_NAME: &str = "poofpc";

#[derive(Debug)]
pub enum NetError {
    /// Not a plain http or https address.
    Url,
    /// Not a name that could exist on the internet.
    Host,
    /// It belongs to a private network, whose addresses are not shown.
    Private,
    NotFound,
    NoConnection,
    Timeout,
    Secure,
    TooLarge(u64),
    Cancelled,
    Fs(FsError),
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// With the query, but without the part after `#`.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u32,
    pub length: Option<u64>,
    pub location: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Host {
    /// The pretend PC itself.
    ThisPc(Ipv4Addr),
    Public(Vec<IpAddr>),
}

/// Understands `http://`, `https://` and addresses without either, which count as http.
pub fn parse_url(text: &str) -> Option<Url> {
    const LONGEST: usize = 8192;
    let bad = |c: char| c.is_whitespace() || c.is_control() || c == '\\';
    if text.len() > LONGEST || text.contains(bad) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let (secure, rest) = if lower.starts_with("https://") {
        (true, &text[8..])
    } else if lower.starts_with("http://") {
        (false, &text[7..])
    } else {
        (false, text)
    };
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = match host.rfind(':') {
        Some(at) if !host.ends_with(']') => (&host[..at], host[at + 1..].parse().ok()?),
        _ => (host, if secure { 443 } else { 80 }),
    };
    let plain = |c: char| c.is_alphanumeric() || ".-_".contains(c);
    let valid = match host.strip_prefix('[') {
        Some(ip) => ip.strip_suffix(']')?.parse::<Ipv6Addr>().is_ok(),
        None => !host.is_empty() && host.chars().all(plain),
    };
    if !valid || port == 0 {
        return None;
    }
    let path = path.split('#').next().unwrap_or_default();
    let slash = if path.starts_with('/') { "" } else { "/" };
    Some(Url {
        secure,
        host: host.to_lowercase(),
        port,
        path: format!("{slash}{path}"),
    })
}

enum Part {
    Head(Response),
    Data(Vec<u8>),
    End(Result<(), NetError>),
}

type Each<'a> = &'a mut dyn FnMut(&Response, &[u8], u64) -> Result<(), FsError>;

/// Downloads with GET. `each` gets what the server says about itself, a part of the content and the
/// size so far; the first part is empty.
pub fn get(
    url: &Url,
    follow: bool,
    limit: u64,
    cancel: &AtomicBool,
    each: Each,
) -> Result<Response, NetError> {
    // Windows cannot interrupt a waiting request, so it runs on its own thread. That thread touches
    // no files, and ends by itself when nobody listens any more or after a timeout.
    let (send, parts) = sync_channel(8);
    let url = url.clone();
    std::thread::spawn(move || {
        let result = request(&url, follow, &mut |part| send.send(part).is_ok());
        let _ = send.send(Part::End(result));
    });
    let mut response = Response::default();
    let mut total = 0;
    loop {
        match wait(&parts, cancel)? {
            Part::Head(head) => {
                response = head;
                if response.length.is_some_and(|length| length > limit) {
                    return Err(NetError::TooLarge(limit));
                }
                each(&response, &[], 0).map_err(NetError::Fs)?;
            }
            Part::Data(data) => {
                total += data.len() as u64;
                if total > limit {
                    return Err(NetError::TooLarge(limit));
                }
                each(&response, &data, total).map_err(NetError::Fs)?;
            }
            Part::End(result) => return result.map(|()| response),
        }
    }
}

fn wait<T>(from: &Receiver<T>, cancel: &AtomicBool) -> Result<T, NetError> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(NetError::Cancelled);
        }
        match from.recv_timeout(CHECK) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(NetError::Other(0)),
        }
    }
}

/// Runs something that Windows cannot interrupt, and stops waiting for it when cancelled.
fn waiting<T: Send + 'static>(
    cancel: &AtomicBool,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, NetError> {
    let (send, result) = sync_channel(1);
    std::thread::spawn(move || send.send(work()));
    wait(&result, cancel)
}

/// Closes a WinHTTP handle at the end.
struct Handle(*mut core::ffi::c_void);

impl Handle {
    fn new(raw: *mut core::ffi::c_void) -> Result<Self, NetError> {
        if raw.is_null() {
            return Err(last_error());
        }
        Ok(Handle(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and nothing else uses it.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn last_error() -> NetError {
    // SAFETY: no arguments.
    match unsafe { GetLastError() } {
        ERROR_WINHTTP_NAME_NOT_RESOLVED => NetError::NotFound,
        ERROR_WINHTTP_CANNOT_CONNECT | ERROR_WINHTTP_CONNECTION_ERROR => NetError::NoConnection,
        ERROR_WINHTTP_TIMEOUT => NetError::Timeout,
        ERROR_WINHTTP_SECURE_FAILURE => NetError::Secure,
        code => NetError::Other(code),
    }
}

fn check(ok: i32) -> Result<(), NetError> {
    if ok == 0 { Err(last_error()) } else { Ok(()) }
}

/// `say` returns whether anybody still listens.
fn request(url: &Url, follow: bool, say: &mut dyn FnMut(Part) -> bool) -> Result<(), NetError> {
    const RESOLVE: i32 = 10_000;
    const CONNECT: i32 = 10_000;
    const TRANSFER: i32 = 30_000;
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let agent = wide(concat!("PoofPC/", env!("CARGO_PKG_VERSION")));
    let (host, get, path) = (wide(&url.host), wide("GET"), wide(&url.path));
    // Neither cookies nor the Windows account are ever sent.
    let mut disabled = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
    if !follow {
        disabled |= WINHTTP_DISABLE_REDIRECTS;
    }
    let secure = if url.secure { WINHTTP_FLAG_SECURE } else { 0 };
    // SAFETY: all texts end with a zero and outlive the calls, every size matches its buffer, and the
    // handles are closed in reverse order.
    unsafe {
        let proxy = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
        let session = Handle::new(WinHttpOpen(agent.as_ptr(), proxy, null(), null(), 0))?;
        check(WinHttpSetTimeouts(
            session.0, RESOLVE, CONNECT, TRANSFER, TRANSFER,
        ))?;
        let connection = Handle::new(WinHttpConnect(session.0, host.as_ptr(), url.port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            get.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            secure,
        ))?;
        check(WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disabled).cast(),
            size_of::<u32>() as u32,
        ))?;
        check(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
        check(WinHttpReceiveResponse(request.0, null_mut()))?;
        let head = Response {
            status: header(&request, WINHTTP_QUERY_STATUS_CODE)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            length: header(&request, WINHTTP_QUERY_CONTENT_LENGTH).and_then(|l| l.parse().ok()),
            location: header(&request, WINHTTP_QUERY_LOCATION),
        };
        if !say(Part::Head(head)) {
            return Ok(());
        }
        loop {
            // Reading more than what has arrived would wait until the buffer is full.
            let mut ready = 0;
            check(WinHttpQueryDataAvailable(request.0, &mut ready))?;
            let mut data = vec![0; ready.clamp(1, 64 << 10) as usize];
            let mut read = 0;
            check(WinHttpReadData(
                request.0,
                data.as_mut_ptr().cast(),
                data.len() as u32,
                &mut read,
            ))?;
            data.truncate(read as usize);
            if read == 0 || !say(Part::Data(data)) {
                return Ok(());
            }
        }
    }
}

fn header(request: &Handle, which: u32) -> Option<String> {
    let mut text = vec![0_u16; 4096];
    let mut bytes = size_of_val(text.as_slice()) as u32;
    // SAFETY: the size is that of the buffer; the name and the index are not needed.
    let found = unsafe {
        WinHttpQueryHeaders(
            request.0,
            which,
            null(),
            text.as_mut_ptr().cast(),
            &mut bytes,
            null_mut(),
        )
    };
    text.truncate(bytes as usize / 2);
    (found != 0).then(|| String::from_utf16_lossy(&text))
}

/// The addresses of a host. `own` is the pretend address of this PC.
pub fn lookup(host: &str, own: Ipv4Addr, cancel: &AtomicBool) -> Result<Host, NetError> {
    const LONGEST: usize = 253;
    let host = host.trim_end_matches('.').to_lowercase();
    if host == "localhost" || host == "127.0.0.1" {
        return Ok(Host::ThisPc(Ipv4Addr::LOCALHOST));
    }
    if host == PC_NAME || host == own.to_string() {
        return Ok(Host::ThisPc(own));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return if is_public(ip) {
            Ok(Host::Public(vec![ip]))
        } else {
            Err(NetError::Private)
        };
    }
    // Windows would answer the other names itself, with real addresses of this PC and its network.
    const LOCAL: &[&str] = &[
        "local",
        "lan",
        "home",
        "internal",
        "localdomain",
        "arpa",
        "corp",
        "localhost",
    ];
    let plain = |c: char| c.is_alphanumeric() || ".-_".contains(c);
    let end = host.rsplit_once('.').map(|(_, end)| end);
    if end.is_none_or(|end| LOCAL.contains(&end))
        || host.len() > LONGEST
        || host.starts_with(['-', '.'])
        || !host.chars().all(plain)
    {
        return Err(NetError::Host);
    }
    // The dot at the end keeps Windows from adding the name of the real network.
    let found = waiting(cancel, move || {
        let found = (format!("{host}."), 0).to_socket_addrs();
        found.map(|all| all.map(|a| a.ip()).collect::<Vec<_>>())
    })?;
    only_public(found.map_err(|_| NetError::NotFound)?)
}

/// A public name can belong to an address of the real network too.
fn only_public(mut found: Vec<IpAddr>) -> Result<Host, NetError> {
    if found.is_empty() {
        return Err(NetError::NotFound);
    }
    found.retain(|ip| is_public(*ip));
    if found.is_empty() {
        return Err(NetError::Private);
    }
    Ok(Host::Public(found))
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            let shared = a == 100 && (64..128).contains(&b);
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || a == 0
                || a >= 240
                || shared)
        }
        // Only 2000::/3 is in use on the internet.
        IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000,
    }
}

/// Sends one echo request. Returns the time and the remaining hops, or nothing without an answer.
pub fn echo(to: Ipv4Addr, cancel: &AtomicBool) -> Result<Option<(Duration, u8)>, NetError> {
    waiting(cancel, move || send_echo(to))?
}

fn send_echo(to: Ipv4Addr) -> Result<Option<(Duration, u8)>, NetError> {
    const TIMEOUT: u32 = 2_000;
    let data = [b'p'; 32];
    // Room for the reply, the data and an error message, aligned like the reply.
    let mut reply = [ICMP_ECHO_REPLY::default(); 4];
    // SAFETY: the pointers and sizes describe `data` and `reply`, and the handle is closed.
    let count = unsafe {
        let handle = IcmpCreateFile();
        if handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err(NetError::Other(GetLastError()));
        }
        let count = IcmpSendEcho(
            handle,
            u32::from_ne_bytes(to.octets()),
            data.as_ptr().cast(),
            data.len() as u16,
            null(),
            reply.as_mut_ptr().cast(),
            size_of_val(&reply) as u32,
            TIMEOUT,
        );
        IcmpCloseHandle(handle);
        count
    };
    let answered = count > 0 && reply[0].Status == 0;
    let time = Duration::from_millis(reply[0].RoundTripTime.into());
    Ok(answered.then_some((time, reply[0].Options.Ttl)))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Instant;

    /// A small web server. Returns its address and the requests it gets. Every answer says that the
    /// connection ends, because it does: a client that reuses it could lose its next request.
    pub fn website() -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (send, requests) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, send) = (stream.unwrap(), send.clone());
                std::thread::spawn(move || {
                    let (mut head, mut byte) = (Vec::new(), [0]);
                    while !head.ends_with(b"\r\n\r\n") && matches!(stream.read(&mut byte), Ok(1)) {
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                    let _ = send.send(head);
                    let mut say = |text: &str| stream.write_all(text.as_bytes()).is_ok();
                    let ok = "HTTP/1.1 200 OK\r\nConnection: close\r\nSet-Cookie: a=b\r\n";
                    match path.as_str() {
                        "/moved" => say(
                            "HTTP/1.1 302 Found\r\nConnection: close\r\nSet-Cookie: a=b\r\nLocation: /small\r\nContent-Length: 0\r\n\r\n",
                        ),
                        "/moved-away" => say(
                            "HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: file:///C:/x\r\nContent-Length: 0\r\n\r\n",
                        ),
                        "/missing" => say(
                            "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 4\r\n\r\ngone",
                        ),
                        "/locked" => say(
                            "HTTP/1.1 401 No\r\nConnection: close\r\nWWW-Authenticate: NTLM\r\nContent-Length: 0\r\n\r\n",
                        ),
                        "/binary" => say(&format!("{ok}Content-Length: 3\r\n\r\na\0b")),
                        // Announces more than the test allows, and sends nothing.
                        "/huge" => say(&format!("{ok}Content-Length: 99999999999\r\n\r\n")),
                        "/endless" => {
                            let mut open = say(&format!("{ok}\r\n"));
                            while open {
                                open = say(&"x".repeat(10_000));
                            }
                            open
                        }
                        "/stuck" => {
                            say(&format!("{ok}Content-Length: 100\r\n\r\npart"));
                            std::thread::sleep(Duration::from_secs(60));
                            false
                        }
                        _ => say(&format!("{ok}Content-Length: 12\r\n\r\nhello\nworld\n")),
                    };
                });
            }
        });
        (address, requests)
    }

    fn fetch(address: &str, follow: bool, limit: u64) -> (Result<Response, NetError>, Vec<u8>) {
        let mut content = Vec::new();
        let never = AtomicBool::new(false);
        let url = parse_url(address).unwrap();
        let result = get(&url, follow, limit, &never, &mut |_, part, total| {
            content.extend_from_slice(part);
            assert_eq!(total, content.len() as u64);
            Ok(())
        });
        (result, content)
    }

    #[test]
    fn only_plain_web_addresses_are_accepted() {
        let url = |secure, host: &str, port, path: &str| {
            let (host, path) = (host.to_owned(), path.to_owned());
            Some(Url {
                secure,
                host,
                port,
                path,
            })
        };
        for (text, want) in [
            ("https://example.com", url(true, "example.com", 443, "/")),
            (
                "HTTP://Example.com/A?b=c#d",
                url(false, "example.com", 80, "/A?b=c"),
            ),
            ("example.com/x", url(false, "example.com", 80, "/x")),
            ("localhost:5173", url(false, "localhost", 5173, "/")),
            ("http://127.0.0.1:80?q", url(false, "127.0.0.1", 80, "/?q")),
            ("http://[::1]:3000/a", url(false, "[::1]", 3000, "/a")),
            ("https://ñandú.es/ñ", url(true, "ñandú.es", 443, "/ñ")),
        ] {
            assert_eq!(parse_url(text), want, "{text}");
        }
        for text in [
            "",
            "http://",
            "https:///x",
            "ftp://example.com",
            "file:///C:/Windows/win.ini",
            "file://localhost/x",
            r"\\server\share",
            r"C:\x",
            "javascript:alert(1)",
            "data:text/plain,x",
            "http://user@example.com",
            "http://user:pass@example.com/",
            "http://a b.com",
            "http://a.com/a b",
            "http://a.com/\r\nHost: b",
            "http://a.com:0/",
            "http://a.com:99999/",
            "http://a.com:x/",
            "http://[::1",
            "http://[x]/",
            "http://a.com\\@b.com/",
            "http://a_b,c.com/",
            &format!("http://a.com/{}", "x".repeat(9000)),
        ] {
            assert_eq!(parse_url(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_page_is_downloaded_without_telling_anything_about_the_pc() {
        let (site, requests) = website();
        let (got, content) = fetch(&format!("{site}/small?a=1"), false, 100);
        assert_eq!(
            got.unwrap(),
            Response {
                status: 200,
                length: Some(12),
                location: None
            }
        );
        assert_eq!(content, b"hello\nworld\n");
        fetch(&format!("{site}/small"), false, 100).0.unwrap();
        for _ in 0..2 {
            let head = requests.recv().unwrap();
            assert!(head.starts_with("GET /small"), "{head}");
            let names: Vec<_> = head
                .lines()
                .skip(1)
                .filter_map(|l| l.split_once(':'))
                .collect();
            for (name, value) in names {
                let known = ["Connection", "User-Agent", "Host", "Accept"];
                assert!(known.contains(&name), "{name}: {value}");
                assert!(
                    name != "User-Agent" || value.trim().starts_with("PoofPC/"),
                    "{value}"
                );
            }
        }
    }

    #[test]
    fn redirects_are_only_followed_on_request_and_never_to_files() {
        let (site, _requests) = website();
        let (got, content) = fetch(&format!("{site}/moved"), false, 100);
        let got = got.unwrap();
        assert_eq!(
            (got.status, got.location.as_deref(), content.len()),
            (302, Some("/small"), 0)
        );
        let (got, content) = fetch(&format!("{site}/moved"), true, 100);
        assert_eq!((got.unwrap().status, content.len()), (200, 12));
        let (got, content) = fetch(&format!("{site}/moved-away"), true, 100);
        assert!(
            !matches!(got, Ok(Response { status: 200, .. })) && content.is_empty(),
            "{got:?}"
        );
    }

    #[test]
    fn windows_credentials_are_never_sent() {
        let (site, requests) = website();
        let (got, _) = fetch(&format!("{site}/locked"), true, 100);
        assert_eq!(got.unwrap().status, 401);
        assert!(!requests.recv().unwrap().contains("Authorization"));
        std::thread::sleep(Duration::from_millis(200));
        assert!(requests.try_recv().is_err(), "it tried again");
    }

    #[test]
    fn downloads_stop_at_the_limit_whether_or_not_the_size_is_announced() {
        let (site, _requests) = website();
        let start = Instant::now();
        let (got, content) = fetch(&format!("{site}/huge"), false, 1000);
        assert!(matches!(got, Err(NetError::TooLarge(1000))), "{got:?}");
        assert!(content.is_empty());
        let (got, content) = fetch(&format!("{site}/endless"), false, 25_000);
        assert!(matches!(got, Err(NetError::TooLarge(25_000))), "{got:?}");
        assert!(content.len() <= 25_000);
        assert!(
            fetch(&format!("{site}/small"), false, 12).0.is_ok(),
            "exactly the limit"
        );
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_stuck_download_can_be_cancelled_at_once() {
        let (site, _requests) = website();
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        let url = parse_url(&format!("{site}/stuck")).unwrap();
        let got = get(&url, false, 1000, &cancel, &mut |_, part, _| {
            if !part.is_empty() {
                cancel.store(true, Ordering::SeqCst);
            }
            Ok(())
        });
        assert!(matches!(got, Err(NetError::Cancelled)), "{got:?}");
        // The part that came is handed over at once, without waiting for more.
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_problem_while_saving_stops_the_download() {
        let (site, _requests) = website();
        let never = AtomicBool::new(false);
        let url = parse_url(&format!("{site}/endless")).unwrap();
        let got = get(&url, false, u64::MAX, &never, &mut |_, _, _| {
            Err(FsError::NotFolder)
        });
        assert!(
            matches!(got, Err(NetError::Fs(FsError::NotFolder))),
            "{got:?}"
        );
    }

    #[test]
    fn a_closed_port_is_reported() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (got, _) = fetch(&format!("http://127.0.0.1:{port}/"), false, 100);
        assert!(matches!(got, Err(NetError::NoConnection)), "{got:?}");
    }

    #[test]
    fn names_and_addresses_of_the_real_network_are_not_looked_up() {
        let own = Ipv4Addr::new(192, 168, 7, 7);
        let never = AtomicBool::new(false);
        let look = |host: &str| lookup(host, own, &never);
        for host in ["localhost", "LOCALHOST", "127.0.0.1"] {
            assert_eq!(
                look(host).unwrap(),
                Host::ThisPc(Ipv4Addr::LOCALHOST),
                "{host}"
            );
        }
        for host in ["poofpc", "PoofPC", "192.168.7.7"] {
            assert_eq!(look(host).unwrap(), Host::ThisPc(own), "{host}");
        }
        let real = std::env::var("COMPUTERNAME").unwrap();
        for host in [
            &real,
            &format!("{real}."),
            &format!("{real}.local"),
            "router",
            "nas.lan",
            "x.home.arpa",
        ] {
            assert!(matches!(look(host), Err(NetError::Host)), "{host}");
        }
        for host in [
            "192.168.1.1",
            "10.0.0.1",
            "172.16.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "127.0.0.2",
            "224.0.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.1",
            "::",
        ] {
            assert!(matches!(look(host), Err(NetError::Private)), "{host}");
        }
        for host in [
            "",
            ".",
            "a b.com",
            "a/b.com",
            "-n",
            "http://a.com",
            &"a.".repeat(200),
        ] {
            assert!(matches!(look(host), Err(NetError::Host)), "{host}");
        }
        let one = |ip: &str| Host::Public(vec![ip.parse().unwrap()]);
        assert_eq!(look("1.1.1.1").unwrap(), one("1.1.1.1"));
        assert_eq!(look("2606:4700::1111").unwrap(), one("2606:4700::1111"));
    }

    #[test]
    fn a_public_name_with_private_addresses_does_not_show_them() {
        let ips = |all: &[&str]| all.iter().map(|ip| ip.parse().unwrap()).collect::<Vec<_>>();
        let private = only_public(ips(&["192.168.1.1", "fe80::1"]));
        assert!(matches!(private, Err(NetError::Private)));
        let mixed = only_public(ips(&["10.0.0.1", "1.1.1.1"]));
        assert_eq!(mixed.unwrap(), Host::Public(ips(&["1.1.1.1"])));
        assert!(matches!(only_public(Vec::new()), Err(NetError::NotFound)));
    }

    #[test]
    fn cookies_are_never_sent_back() {
        let (site, requests) = website();
        fetch(&format!("{site}/moved"), true, 100).0.unwrap();
        fetch(&format!("{site}/small"), true, 100).0.unwrap();
        for path in ["/moved", "/small", "/small"] {
            let head = requests.recv().unwrap();
            assert!(head.contains(path) && !head.contains("Cookie"), "{head}");
        }
    }

    #[test]
    #[ignore = "needs the network"]
    fn network_a_public_name_is_found_and_a_secure_page_is_downloaded() {
        let never = AtomicBool::new(false);
        let found = lookup("github.com", Ipv4Addr::new(192, 168, 7, 7), &never).unwrap();
        assert!(
            matches!(&found, Host::Public(all) if !all.is_empty()),
            "{found:?}"
        );
        let missing = lookup("no-such-name.invalid", Ipv4Addr::LOCALHOST, &never);
        assert!(matches!(missing, Err(NetError::NotFound)), "{missing:?}");
        let (got, content) = fetch("https://github.com/robots.txt", false, 1 << 20);
        assert_eq!(got.unwrap().status, 200);
        assert!(String::from_utf8_lossy(&content).contains("User-agent"));
        // Networks may block pings, so only the call itself is checked.
        echo(Ipv4Addr::new(1, 1, 1, 1), &never).unwrap();
    }
}
