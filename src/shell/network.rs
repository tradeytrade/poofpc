//! Network commands. Only `ping`, `nslookup` and `curl` use the real network, and none shows its settings.

use super::files::reporter;
use super::text::count_option;
use super::{Outcome, Shell, Style, size, wrong_use};
use crate::fsops::{self, Delete, FsError};
use crate::network::{self, Host, NetError, Url};
use std::io::Write;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// The most that `curl` shows, and the most that it saves.
const SHOWN: u64 = 1 << 20;
const SAVED: u64 = 200 << 20;

impl Shell<'_> {
    pub(super) fn ipconfig(&mut self) -> Outcome {
        let ip = self.machine.address;
        let [a, b, c, _] = ip.octets();
        for line in [
            "Ethernet adapter PoofPC (simulated)".to_owned(),
            format!("   IPv4 . . . . . . : {ip}"),
            "   Mask . . . . . . : 255.255.255.0".to_owned(),
            format!("   Gateway  . . . . : {a}.{b}.{c}.1"),
        ] {
            self.print(line);
        }
        let note = "These values are invented for this session. \
                    Your real network is not shown or changed.";
        self.line(Style::Dim, note);
        Ok(())
    }

    fn find_host(&self, host: &str) -> Result<Host, String> {
        network::lookup(host, self.machine.address, &self.job.cancelled)
            .map_err(|e| format!("{host}: {e}"))
    }

    pub(super) fn look_up(&mut self, args: &[String]) -> Outcome {
        let [host] = args else {
            return Err(wrong_use("nslookup"));
        };
        let found = match self.find_host(host)? {
            Host::ThisPc(ip) => vec![format!("{ip} (simulated)")],
            Host::Public(all) => all.iter().map(IpAddr::to_string).collect(),
        };
        self.print(format!("Name:     {host}"));
        for address in found {
            self.print(format!("Address:  {address}"));
        }
        Ok(())
    }

    pub(super) fn ping(&mut self, args: &[String]) -> Outcome {
        const MOST: usize = 100;
        const PAUSE: Duration = Duration::from_secs(1);
        let options = count_option(args, &["-n", "/n"], 4);
        let (count, hosts) = options.ok_or_else(|| wrong_use("ping"))?;
        let [host] = hosts.as_slice() else {
            return Err(wrong_use("ping"));
        };
        if !(1..=MOST).contains(&count) {
            return Err(format!("Send between 1 and {MOST} pings."));
        }
        let ip = match self.find_host(host)? {
            Host::ThisPc(ip) => {
                self.print(format!("Pinging {host} [{ip}] (simulated)"));
                for _ in 0..count {
                    self.print(format!("Reply from {ip}: time<1ms (simulated)"));
                }
                return Ok(());
            }
            Host::Public(all) => all
                .into_iter()
                .find_map(|ip| match ip {
                    IpAddr::V4(ip) => Some(ip),
                    IpAddr::V6(_) => None,
                })
                .ok_or_else(|| format!("{host}: only IPv4 addresses can be pinged."))?,
        };
        self.print(format!("Pinging {host} [{ip}] with 32 bytes of data"));
        let (mut times, mut last) = (Vec::new(), None);
        for _ in 0..count {
            while last.is_some_and(|t: Instant| t.elapsed() < PAUSE) {
                self.stop_if_cancelled()?;
                std::thread::sleep(Duration::from_millis(20));
            }
            last = Some(Instant::now());
            let reply = network::echo(ip, &self.job.cancelled).map_err(|e| e.to_string())?;
            match reply {
                Some((time, ttl)) => {
                    let ms = time.as_millis();
                    self.print(format!("Reply from {ip}: time={ms}ms TTL={ttl}"));
                    times.push(ms);
                }
                None => self.print("No answer."),
            }
        }
        let lost = count - times.len();
        self.print(format!(
            "Sent: {count}   Received: {}   Lost: {lost}",
            times.len()
        ));
        let (Some(least), Some(most)) = (times.iter().min(), times.iter().max()) else {
            self.note("Many networks and servers ignore pings.");
            return Err(String::new());
        };
        let average = times.iter().sum::<u128>() / times.len() as u128;
        self.print(format!(
            "Fastest: {least}ms   Slowest: {most}ms   Average: {average}ms"
        ));
        Ok(())
    }

    pub(super) fn curl(&mut self, args: &[String]) -> Outcome {
        let (mut follow, mut file, mut address) = (false, None, None);
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-L" | "--location" => follow = true,
                "-o" | "--output" => file = Some(args.next().ok_or_else(|| wrong_use("curl"))?),
                _ if arg.starts_with('-') => {
                    return Err(format!("{arg}: only -L and -o are available."));
                }
                _ if address.is_none() => address = Some(arg),
                _ => return Err(wrong_use("curl")),
            }
        }
        let address = address.ok_or_else(|| wrong_use("curl"))?;
        let url = network::parse_url(address).ok_or_else(|| NetError::Url.to_string())?;
        let status = match file {
            Some(file) => self.save_page(&url, follow, file)?,
            None => self.show_page(&url, follow)?,
        };
        if status >= 400 {
            self.note(format!("The server answered with error {status}."));
        }
        Ok(())
    }

    fn show_page(&mut self, url: &Url, follow: bool) -> Result<u32, String> {
        let mut content = Vec::new();
        let cancel = &self.job.cancelled;
        let result = network::get(url, follow, SHOWN, cancel, &mut |_, part, _| {
            content.extend_from_slice(part);
            Ok(())
        });
        let response = result.map_err(|e| match e {
            NetError::TooLarge(_) => format!("{e} Save it with -o <file>."),
            e => e.to_string(),
        })?;
        if content.contains(&0) {
            return Err("This is not text. Save it with -o <file>.".to_owned());
        }
        for line in String::from_utf8_lossy(&content).lines() {
            self.print(line);
        }
        if let Some(place) = response.location {
            self.note(format!("The page is at {place}. Add -L to follow it."));
        }
        Ok(response.status)
    }

    fn save_page(&mut self, url: &Url, follow: bool, file: &str) -> Result<u32, String> {
        let path = self.path(file)?;
        let mut out = fsops::create_file(self.root(), &path).map_err(|e| format!("{file}: {e}"))?;
        let mut saved = 0;
        let mut announced = reporter(&mut *self.emit, "Downloading");
        let result = network::get(
            url,
            follow,
            SAVED,
            &self.job.cancelled,
            &mut |head, part, total| {
                out.write_all(part).map_err(FsError::from)?;
                saved = total;
                // Without an announced size there is no percentage to show.
                if let Some(length) = head.length {
                    announced(total, length);
                }
                Ok(())
            },
        );
        drop(announced);
        drop(out);
        match result {
            Ok(response) => {
                self.print(format!("Saved {} in {path}", size(saved)));
                Ok(response.status)
            }
            Err(e) => {
                // It did not exist before, so this is only our own partial file.
                let _ = fsops::delete(self.root(), &path, Delete::File);
                Err(e.to_string())
            }
        }
    }
}
