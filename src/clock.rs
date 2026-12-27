//! Local date and time.

use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// "2026-12-27 14:05" in local time, or an empty text for dates Windows cannot represent.
pub fn date_time(time: SystemTime) -> String {
    let Some(t) = local(time) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute
    )
}

fn local(time: SystemTime) -> Option<SYSTEMTIME> {
    const FROM_1601_TO_1970: Duration = Duration::from_secs(11_644_473_600);
    let since_1601 = time.duration_since(UNIX_EPOCH).ok()? + FROM_1601_TO_1970;
    let ticks = u64::try_from(since_1601.as_nanos() / 100).ok()?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: every pointer refers to a live value; a null time zone means the current one.
    let ok = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    ok.then_some(local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_dates_up_to_the_local_offset() {
        // 2024-02-29 12:00 UTC: the date is the same in every zone from -12 to +11.
        let text = date_time(UNIX_EPOCH + Duration::from_secs(1_709_208_000));
        assert!(text.starts_with("2024-02-29 ") || text.starts_with("2024-03-01 "));
        assert_eq!(text.len(), 16);
    }
}
