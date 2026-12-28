//! The compatibility files that let the game load mods: the patched
//! `start_game.exe` launcher (game root) and the `EOSSDK-Win64-Shipping.dll`
//! stub (`bin\`). Both are embedded in the executable so the app can install
//! them with one click and restore the originals afterwards.
//!
//! Before any write to `cpk\data42.cpk` the app checks that both files are
//! installed. Backups live next to the originals as `<file>.bak`.

use std::path::{Path, PathBuf};

pub const START_GAME: &[u8] = include_bytes!("../assets/compat/start_game.exe");
pub const EOSSDK: &[u8] = include_bytes!("../assets/compat/EOSSDK-Win64-Shipping.dll");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatState {
    pub start_installed: bool,
    pub eos_installed: bool,
    pub start_present: bool,
    pub eos_present: bool,
    pub start_backup: bool,
    pub eos_backup: bool,
}

impl CompatState {
    pub fn installed(&self) -> bool {
        self.start_installed && self.eos_installed
    }

    pub fn can_restore(&self) -> bool {
        self.start_backup || self.eos_backup
    }

    pub fn summary(&self) -> &'static str {
        match (self.start_installed, self.eos_installed) {
            (true, true) => "installed",
            (false, false) => "not installed",
            (true, false) => "EOS stub missing",
            (false, true) => "start_game.exe missing",
        }
    }
}

pub fn start_game_path(game_dir: &Path) -> PathBuf {
    game_dir.join("start_game.exe")
}

pub fn eos_path(game_dir: &Path) -> PathBuf {
    game_dir.join("bin").join("EOSSDK-Win64-Shipping.dll")
}

fn backup_path(p: &Path) -> PathBuf {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    p.with_file_name(format!("{name}.bak"))
}

fn same_as_embedded(path: &Path, embedded: &[u8]) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => bytes == embedded,
        Err(_) => false,
    }
}

/// Read the current installation state without changing anything.
pub fn status(game_dir: &Path) -> CompatState {
    let sg = start_game_path(game_dir);
    let eos = eos_path(game_dir);
    CompatState {
        start_installed: same_as_embedded(&sg, START_GAME),
        eos_installed: same_as_embedded(&eos, EOSSDK),
        start_present: sg.exists(),
        eos_present: eos.exists(),
        start_backup: backup_path(&sg).exists(),
        eos_backup: backup_path(&eos).exists(),
    }
}

/// True when both compatibility files are present and match the embedded
/// versions — the gate for every write to data42.cpk.
pub fn installed(game_dir: &Path) -> bool {
    status(game_dir).installed()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

/// Install the embedded compatibility files. Existing originals are copied to
/// `<file>.bak` exactly once, so a later restore always returns the true
/// originals. The game must be closed.
pub fn apply(game_dir: &Path) -> Result<String, String> {
    let data42 = game_dir.join("cpk").join("data42.cpk");
    if crate::merge::game_locked(&data42) {
        return Err("game appears to be running — close it before installing compatibility files".into());
    }
    let mut lines = Vec::new();
    for (path, embedded, label) in [
        (start_game_path(game_dir), START_GAME, "start_game.exe"),
        (eos_path(game_dir), EOSSDK, "bin\\EOSSDK-Win64-Shipping.dll"),
    ] {
        let bak = backup_path(&path);
        if path.exists() && std::fs::read(&path).map(|b| b != embedded).unwrap_or(true) && !bak.exists() {
            std::fs::copy(&path, &bak).map_err(|e| format!("{}: {e}", bak.display()))?;
            lines.push(format!("backed up {label}"));
        }
        if path.exists() && std::fs::read(&path).map(|b| b == embedded).unwrap_or(false) {
            continue;
        }
        write_atomic(&path, embedded)?;
        lines.push(format!("installed {label}"));
    }
    if lines.is_empty() {
        Ok("compatibility files already installed".into())
    } else {
        Ok(format!("compatibility files applied: {}", lines.join(", ")))
    }
}

/// Restore the original files from the `.bak` copies made by [`apply`].
pub fn restore(game_dir: &Path) -> Result<String, String> {
    let data42 = game_dir.join("cpk").join("data42.cpk");
    if crate::merge::game_locked(&data42) {
        return Err("game appears to be running — close it before restoring files".into());
    }
    let mut done = Vec::new();
    for path in [start_game_path(game_dir), eos_path(game_dir)] {
        let bak = backup_path(&path);
        if !bak.exists() {
            continue;
        }
        let bytes = std::fs::read(&bak).map_err(|e| format!("{}: {e}", bak.display()))?;
        write_atomic(&path, &bytes)?;
        let _ = std::fs::remove_file(&bak);
        done.push(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
    }
    if done.is_empty() {
        Err("no compatibility backups found".into())
    } else {
        Ok(format!("restored originals: {}", done.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_game(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dbtb-compat-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("bin")).unwrap();
        d
    }

    #[test]
    fn apply_then_restore_round_trip() {
        let d = temp_game("roundtrip");
        // fake originals
        std::fs::write(d.join("start_game.exe"), b"original-start").unwrap();
        std::fs::write(d.join("bin").join("EOSSDK-Win64-Shipping.dll"), b"original-eos").unwrap();
        let s = status(&d);
        assert!(!s.installed());
        apply(&d).unwrap();
        let s = status(&d);
        assert!(s.installed());
        assert!(s.can_restore());
        restore(&d).unwrap();
        assert_eq!(std::fs::read(d.join("start_game.exe")).unwrap(), b"original-start");
        assert_eq!(
            std::fs::read(d.join("bin").join("EOSSDK-Win64-Shipping.dll")).unwrap(),
            b"original-eos"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn apply_is_idempotent() {
        let d = temp_game("idempotent");
        apply(&d).unwrap();
        apply(&d).unwrap();
        assert!(installed(&d));
        let _ = std::fs::remove_dir_all(&d);
    }
}
