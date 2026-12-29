//! In-app terminal: runs the manager's own CLI subcommands in a child process
//! and captures the output. The GUI exe has no console window, so the
//! terminal tab is the place where any command-line work happens.

use std::path::Path;
use std::process::Command;

/// Split a command line into words, honouring single/double quotes and
/// backslash-escaped spaces (same rules as the CLI parser).
pub fn split_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Run `dbtb-mod-manager --game <dir> <args>` and capture stdout+stderr.
pub fn run(game_dir: &Path, line: &str) -> Result<String, String> {
    let args = split_args(line);
    if args.is_empty() {
        return Err("type a command (try: help)".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = crate::http::quiet(Command::new(exe))
        .arg("--game")
        .arg(game_dir)
        .args(&args)
        .output()
        .map_err(|e| format!("could not start command: {e}"))?;
    let mut s = String::new();
    if !out.stdout.is_empty() {
        s.push_str(&String::from_utf8_lossy(&out.stdout));
    }
    if !out.stderr.is_empty() {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&String::from_utf8_lossy(&out.stderr));
    }
    if s.is_empty() {
        s = format!("(no output; exit code {})", out.status.code().unwrap_or(-1));
    }
    Ok(s)
}

/// The commands the terminal tab advertises in its tooltip.
pub const COMMANDS: &[&str] = &[
    "list",
    "browse",
    "save",
    "probe",
    "toc",
    "conflicts",
    "import <path>",
    "export <Mod> <dest>",
    "backup",
    "restore",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quotes() {
        assert_eq!(split_args("import \"my mod.zip\""), vec!["import", "my mod.zip"]);
        assert_eq!(split_args("a b\\ c"), vec!["a", "b c"]);
        assert_eq!(split_args(""), Vec::<String>::new());
    }
}
