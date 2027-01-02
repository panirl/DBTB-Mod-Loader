//! Tiny HTTP client built on the `curl` executable that ships with Windows 10+
//! and every Linux distribution. Avoids pulling a TLS stack into the app while
//! still giving us HTTPS, redirects, timeouts and proper error reporting.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub const USER_AGENT: &str = concat!(
    "DBTB-Mod-Loader/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/panirl/DBTB-Mod-Loader)"
);

/// The Windows process creation flag that keeps a spawned console program
/// (curl.exe, cmd.exe, PowerShell) from opening a visible terminal window.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Mark a spawned process as fully hidden: the app never shows a terminal
/// window, no matter which action runs in the background.
pub fn quiet(mut cmd: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = &mut cmd;
    }
    cmd
}

fn curl() -> Command {
    // Windows has curl.exe since 1803; some Linux distros only ship curl.
    let mut c = Command::new("curl");
    c.arg("-sSL");
    c.arg("--fail");
    c.arg("--retry").arg("2");
    c.arg("--connect-timeout").arg("15");
    c.arg("-A").arg(USER_AGENT);
    quiet(c)
}

/// GET a URL and return the body. `accept` is added as the Accept header.
pub fn get(url: &str, accept: &str, timeout_secs: u64) -> Result<Vec<u8>, String> {
    let out = curl()
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("-H")
        .arg(format!("Accept: {accept}"))
        .arg(url)
        .output()
        .map_err(|e| format!("curl could not be started: {e} (is curl installed?)"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "HTTP {url} failed: {}{}",
            stderr,
            if stdout.is_empty() { String::new() } else { format!(" — {stdout}") }
        ));
    }
    Ok(out.stdout)
}

/// Download a URL to `dest`, creating parent directories. Returns the number
/// of bytes written.
pub fn download(url: &str, dest: &Path, timeout_secs: u64) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let out = curl()
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("-o")
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|e| format!("curl could not be started: {e} (is curl installed?)"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let _ = std::fs::remove_file(dest);
        return Err(format!("download failed: {url} — {stderr}"));
    }
    let n = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    Ok(n)
}

/// Open a URL in the default browser (used for GameBanana/GitHub links).
pub fn open_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        quiet(Command::new("cmd"))
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        quiet(Command::new("xdg-open")).arg(url).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Open a folder in the file manager.
pub fn open_folder(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        quiet(Command::new("explorer")).arg(path).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        quiet(Command::new("xdg-open")).arg(path).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Format a UNIX timestamp as a short UTC date (no external date crate).
pub fn unix_to_date(ts: i64) -> String {
    let days = ts.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Remove HTML tags and decode the handful of entities GameBanana uses.
pub fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            // <br> becomes a newline; every other tag is dropped
            let mut tag = String::new();
            while let Some(c) = chars.next() {
                if c == '>' {
                    break;
                }
                tag.push(c);
            }
            if tag.eq_ignore_ascii_case("br")
                || tag.eq_ignore_ascii_case("br/")
                || tag.eq_ignore_ascii_case("/br")
            {
                out.push('\n');
            }
        } else if c == '&' {
            let mut ent = String::new();
            let mut consumed = 0;
            while let Some(c) = chars.next() {
                consumed += 1;
                if c == ';' {
                    break;
                }
                ent.push(c);
                if consumed > 10 {
                    break;
                }
            }
            match ent.as_str() {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" | "rsquo" => out.push('\''),
                "lsquo" => out.push('\''),
                "ldquo" | "rdquo" => out.push('"'),
                "nbsp" => out.push(' '),
                "hellip" => out.push_str("..."),
                "copy" => out.push_str("(c)"),
                other => {
                    if let Some(num) = other.strip_prefix('#') {
                        if let Ok(cp) = if num.starts_with('x') || num.starts_with('X') {
                            u32::from_str_radix(&num[1..], 16)
                        } else {
                            num.parse::<u32>()
                        } {
                            if let Some(ch) = char::from_u32(cp) {
                                out.push(ch);
                                continue;
                            }
                        }
                    }
                    out.push('&');
                    out.push_str(&ent);
                    if s.contains(&format!("&{ent};")) {
                        out.push(';');
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    // collapse runs of whitespace, keep newlines
    let mut collapsed = String::with_capacity(out.len());
    let mut last_space = false;
    for c in out.chars() {
        if c == '\n' {
            collapsed.push('\n');
            last_space = false;
        } else if c.is_whitespace() {
            if !last_space {
                collapsed.push(' ');
            }
            last_space = true;
        } else {
            collapsed.push(c);
            last_space = false;
        }
    }
    collapsed.trim().to_string()
}

/// Sleep helper used by update downloads (keeps the progress message visible).
pub fn pause(d: Duration) {
    std::thread::sleep(d);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags_and_entities() {
        assert_eq!(strip_html("<b>Hello</b> &amp; welcome<br>to DBTB"), "Hello & welcome\nto DBTB");
        assert_eq!(strip_html("a &lt; b"), "a < b");
    }

    #[test]
    fn formats_unix_date() {
        assert_eq!(unix_to_date(0), "1970-01-01");
        assert_eq!(unix_to_date(1_700_000_000), "2023-11-14");
    }
}
