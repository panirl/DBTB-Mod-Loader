//! App updates from GitHub releases, the local `releases\` folder and
//! desktop shortcuts. (Releases are built and published with the maintainer's
//! separate .bat scripts — nothing of that lives in the app.)

use crate::http;
use crate::mods::{self, JVal};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const REPO: &str = "panirl/DBTB-Mod-Loader";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub body: String,
    pub published: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

impl ReleaseInfo {
    pub fn version(&self) -> String {
        self.tag.trim().trim_start_matches('v').trim_start_matches('V').to_string()
    }

    pub fn installer_asset(&self) -> Option<&Asset> {
        self.assets.iter().find(|a| {
            let l = a.name.to_lowercase();
            l.ends_with(".exe")
                && (l.contains("setup") || l.contains("install") || l.contains("dbtb"))
        })
    }

    pub fn portable_asset(&self) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.name.to_lowercase().contains("portable") && a.name.to_lowercase().ends_with(".zip"))
    }

    pub fn preferred_asset(&self) -> Option<&Asset> {
        self.installer_asset()
            .or_else(|| self.portable_asset())
            .or_else(|| self.assets.iter().find(|a| a.name.to_lowercase().ends_with(".exe")))
            .or_else(|| self.assets.iter().find(|a| a.name.to_lowercase().ends_with(".zip")))
    }
}

/// Split a version tag into numeric components. Handles `v1.2.3`, `1.2`,
/// `1.2.3-beta` and dates inside filenames.
pub fn parse_version(s: &str) -> Vec<u64> {
    let s = s.trim().trim_start_matches('v').trim_start_matches('V');
    let mut parts = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            cur.push(c);
        } else {
            if !cur.is_empty() {
                parts.push(cur.parse().unwrap_or(0));
                cur.clear();
            }
            if c == '.' || c == '-' || c == '+' || c == '_' {
                continue;
            }
            // a letter begins a pre-release label; stop there
            if c.is_ascii_alphabetic() {
                break;
            }
        }
    }
    if !cur.is_empty() {
        parts.push(cur.parse().unwrap_or(0));
    }
    if parts.is_empty() {
        parts.push(0);
    }
    parts
}

pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let va = parse_version(a);
    let vb = parse_version(b);
    let n = va.len().max(vb.len());
    for i in 0..n {
        let x = va.get(i).copied().unwrap_or(0);
        let y = vb.get(i).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    cmp_versions(candidate, current) == Ordering::Greater
}

fn s(v: &JVal, k: &str) -> String {
    v.get(k).map(|x| x.as_str().to_string()).unwrap_or_default()
}

fn n(v: &JVal, k: &str) -> i64 {
    v.get(k).map(|x| x.as_num()).unwrap_or(0.0) as i64
}

fn parse_release(v: &JVal) -> ReleaseInfo {
    let mut assets = Vec::new();
    for a in v.get("assets").map(|x| x.as_arr()).unwrap_or(&[]) {
        assets.push(Asset {
            name: s(a, "name"),
            url: s(a, "browser_download_url"),
            size: n(a, "size").max(0) as u64,
        });
    }
    ReleaseInfo {
        tag: s(v, "tag_name"),
        name: s(v, "name"),
        body: s(v, "body"),
        published: s(v, "published_at"),
        prerelease: v.get("prerelease").map(|p| p.as_bool()).unwrap_or(false),
        assets,
    }
}

/// Latest published release on GitHub.
pub fn latest_release() -> Result<ReleaseInfo, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = http::get(&url, "application/vnd.github+json", 20)?;
    let text = String::from_utf8_lossy(&body).into_owned();
    let v = mods::jparse(&text)?;
    if !s(&v, "message").is_empty() {
        return Err(format!("GitHub: {}", s(&v, "message")));
    }
    if s(&v, "tag_name").is_empty() {
        return Err("no releases published yet".into());
    }
    Ok(parse_release(&v))
}

pub fn releases() -> Result<Vec<ReleaseInfo>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let body = http::get(&url, "application/vnd.github+json", 20)?;
    let text = String::from_utf8_lossy(&body).into_owned();
    let v = mods::jparse(&text)?;
    let mut out = Vec::new();
    for r in v.as_arr() {
        out.push(parse_release(r));
    }
    Ok(out)
}

// ------------------------------------------------------------- releases dir

pub fn releases_dir() -> PathBuf {
    exe_dir().join("releases")
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseKind {
    Installer,
    Portable,
    Zip,
}

#[derive(Debug, Clone)]
pub struct LocalRelease {
    pub version: String,
    pub name: String,
    pub path: PathBuf,
    pub kind: ReleaseKind,
}

fn kind_from_path(p: &Path) -> ReleaseKind {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
    match ext.as_deref() {
        Some("exe") => ReleaseKind::Installer,
        Some("zip") => ReleaseKind::Zip,
        _ => ReleaseKind::Portable,
    }
}

fn find_exe(dir: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    candidates.sort();
    candidates
        .iter()
        .find(|p| {
            let n = p.file_name().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            n.contains("dbtb") && n.ends_with(".exe")
        })
        .cloned()
        .or_else(|| candidates.iter().find(|p| p.extension().map(|e| e == "exe").unwrap_or(false)).cloned())
}

/// Pull the first `1.2.3`-style version out of a release file name like
/// `DBTB-Mod-Loader-1.2.3-portable`.
fn version_from_stem(stem: &str) -> String {
    let b = stem.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let start = i;
            let mut dots = 0usize;
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                if b[j] == b'.' {
                    if j + 1 < b.len() && b[j + 1].is_ascii_digit() {
                        dots += 1;
                    } else {
                        break;
                    }
                }
                j += 1;
            }
            if dots >= 1 {
                return stem[start..j].to_string();
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    String::new()
}

/// Scan a folder for previously downloaded releases. Supports:
/// - `releases/<version>/release.json` (portable extraction or installer link)
/// - `releases/<version>/<exe>.exe`
/// - `releases/<version>/<portable>.zip`
/// - `releases/<file>.exe|zip` directly
pub fn scan_releases(dir: &Path) -> Vec<LocalRelease> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            let meta = p.join("release.json");
            if meta.exists() {
                if let Ok(txt) = std::fs::read_to_string(&meta) {
                    if let Ok(v) = mods::jparse(&txt) {
                        let version = s(&v, "version");
                        let path = p.join(s(&v, "path"));
                        if !version.is_empty() && path.exists() {
                            let kind = match s(&v, "kind").to_lowercase().as_str() {
                                "installer" => ReleaseKind::Installer,
                                "zip" => ReleaseKind::Zip,
                                "portable" => ReleaseKind::Portable,
                                _ => kind_from_path(&path),
                            };
                            out.push(LocalRelease {
                                version,
                                name: s(&v, "name"),
                                path,
                                kind,
                            });
                            continue;
                        }
                    }
                }
            }
            if let Some(exe) = find_exe(&p) {
                let version = p
                    .file_name()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_default();
                out.push(LocalRelease {
                    version: version.clone(),
                    name: version,
                    path: exe,
                    kind: ReleaseKind::Portable,
                });
            }
            continue;
        }

        let ext = p
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if ext != "exe" && ext != "zip" {
            continue;
        }
        let stem = p
            .file_stem()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        let version = version_from_stem(&stem);
        let version = if version.is_empty() { stem } else { version };
        out.push(LocalRelease {
            version,
            name: p
                .file_name()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: p.clone(),
            kind: kind_from_path(&p),
        });
    }
    out.sort_by(|a, b| cmp_versions(&a.version, &b.version).reverse());
    out
}

fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let raw = std::fs::read(zip_path).map_err(|e| e.to_string())?;
    let entries = crate::ziprd::read_zip(&raw)?;
    let entries = crate::ziprd::strip_top_folder(entries);
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for e in entries {
        if e.name.contains("..") || e.name.starts_with('/') {
            return Err(format!("unsafe path in zip: {}", e.name));
        }
        let out = dest.join(e.name.replace('\\', "/"));
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|er| er.to_string())?;
        }
        std::fs::write(&out, &e.data).map_err(|er| format!("{}: {er}", out.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    InstallerStarted,
    AppLaunched,
}

fn spawn(path: &Path) -> Result<(), String> {
    Command::new(path).spawn().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

/// Launch a locally downloaded release. The caller should exit the app on
/// `AppLaunched` so the new version can take over.
pub fn launch_local(local: &LocalRelease) -> Result<InstallAction, String> {
    match local.kind {
        ReleaseKind::Installer => {
            spawn(&local.path)?;
            Ok(InstallAction::InstallerStarted)
        }
        ReleaseKind::Portable => {
            let exe = if local.path.is_dir() {
                find_exe(&local.path).ok_or_else(|| format!("no exe in {}", local.path.display()))?
            } else {
                local.path.clone()
            };
            spawn(&exe)?;
            Ok(InstallAction::AppLaunched)
        }
        ReleaseKind::Zip => {
            let dest = releases_dir().join(local.version.clone());
            extract_zip(&local.path, &dest)?;
            write_release_json(&dest, &local.version, &local.name, "dbtb-mod-manager.exe", "portable")?;
            let exe = find_exe(&dest).ok_or_else(|| format!("no exe in {}", dest.display()))?;
            spawn(&exe)?;
            Ok(InstallAction::AppLaunched)
        }
    }
}

fn write_release_json(
    dir: &Path,
    version: &str,
    name: &str,
    path: &str,
    kind: &str,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let j = format!(
        "{{\n  \"version\": {},\n  \"name\": {},\n  \"path\": {},\n  \"kind\": {}\n}}\n",
        mods::jstr(version),
        mods::jstr(name),
        mods::jstr(path),
        mods::jstr(kind)
    );
    std::fs::write(dir.join("release.json"), j).map_err(|e| e.to_string())
}

/// Download the preferred asset of a GitHub release and install it. Installer
/// exes are started; portable zips are extracted into `releases/<version>/`
/// and the new app is launched.
pub fn download_and_install(info: &ReleaseInfo) -> Result<InstallAction, String> {
    let asset = info.preferred_asset().ok_or("this release has no installer or portable zip")?;
    let dir = releases_dir();
    let dl = dir.join("downloads").join(&info.tag);
    let dest = dl.join(&asset.name);
    http::download(&asset.url, &dest, 600)?;
    if dest.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() == Some("exe") {
        let rel = dir.join(&info.tag);
        write_release_json(
            &rel,
            &info.version(),
            &info.name,
            &format!("../downloads/{}/{}", info.tag, asset.name),
            "installer",
        )?;
        spawn(&dest)?;
        Ok(InstallAction::InstallerStarted)
    } else {
        let dest_dir = dir.join(&info.version());
        extract_zip(&dest, &dest_dir)?;
        write_release_json(
            &dest_dir,
            &info.version(),
            &info.name,
            "dbtb-mod-manager.exe",
            "portable",
        )?;
        let exe = find_exe(&dest_dir).ok_or_else(|| format!("no exe in {}", dest_dir.display()))?;
        spawn(&exe)?;
        Ok(InstallAction::AppLaunched)
    }
}

// ---------------------------------------------------------- desktop shortcut

/// Create a Desktop shortcut to the current app (Windows only).
pub fn create_desktop_shortcut() -> Result<String, String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $lnk = $ws.CreateShortcut([IO.Path]::Combine([Environment]::GetFolderPath('Desktop'), 'DBTB Mod Loader.lnk')); \
             $lnk.TargetPath = '{}'; $lnk.WorkingDirectory = '{}'; $lnk.IconLocation = '{},0'; $lnk.Save()",
            exe.display(),
            dir,
            exe.display()
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .output()
            .map_err(|e| format!("PowerShell: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "shortcut failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok("Desktop shortcut created".into())
    }
    #[cfg(not(windows))]
    {
        Err("desktop shortcuts are only created on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_from_stem_extracts_from_filenames() {
        assert_eq!(version_from_stem("DBTB-Mod-Loader-1.2.3-portable"), "1.2.3");
        assert_eq!(version_from_stem("DBTB-Mod-Loader-Setup-0.9.1"), "0.9.1");
        assert_eq!(version_from_stem("no version here"), "");
    }

    #[test]
    fn version_compare() {
        assert!(is_newer("v1.2.0", "1.1.9"));
        assert!(!is_newer("1.1.0", "1.1.0"));
        assert!(is_newer("2.0", "1.9.9"));
        assert!(!is_newer("1.0.0-beta", "1.0.0"));
        assert_eq!(parse_version("v1.2.3-beta"), [1, 2, 3]);
    }

    #[test]
    fn scan_releases_finds_files_and_json() {
        let d = std::env::temp_dir().join(format!("dbtb-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("releases")).unwrap();
        // a bare zip file in the folder
        std::fs::write(d.join("releases").join("DBTB-Mod-Loader-1.2.3-portable.zip"), b"zip").unwrap();
        // a portable folder with release.json
        let sub = d.join("releases").join("1.1.0");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("dbtb-mod-loader.exe"), b"exe").unwrap();
        std::fs::write(
            sub.join("release.json"),
            r#"{"version":"1.1.0","name":"x","path":"dbtb-mod-loader.exe","kind":"portable"}"#,
        )
        .unwrap();
        let found = scan_releases(&d.join("releases"));
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].version, "1.2.3"); // sorted newest first
        assert_eq!(found[0].kind, ReleaseKind::Zip);
        assert_eq!(found[1].version, "1.1.0");
        assert_eq!(found[1].kind, ReleaseKind::Portable);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn asset_preference() {
        let r = ReleaseInfo {
            tag: "v1.0.0".into(),
            name: "x".into(),
            body: String::new(),
            published: String::new(),
            prerelease: false,
            assets: vec![
                Asset { name: "DBTB-1.0.0-portable.zip".into(), url: "u".into(), size: 1 },
                Asset { name: "DBTB-Setup-1.0.0.exe".into(), url: "u2".into(), size: 2 },
            ],
        };
        assert_eq!(r.preferred_asset().unwrap().name, "DBTB-Setup-1.0.0.exe");
    }
}
