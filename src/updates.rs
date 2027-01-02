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

    /// The asset the in-app updater installs. The portable zip is preferred:
    /// it is swapped in at the running exe's own path (download → the app
    /// closes → swap → the new version starts). The Setup installer is only
    /// the fallback; its script force-closes the running app first, but the
    /// zip path is smoother and never blocked by a file lock.
    pub fn preferred_asset(&self) -> Option<&Asset> {
        self.portable_asset()
            .or_else(|| self.installer_asset())
            .or_else(|| self.assets.iter().find(|a| a.name.to_lowercase().ends_with(".zip")))
            .or_else(|| self.assets.iter().find(|a| a.name.to_lowercase().ends_with(".exe")))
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

/// Push a downloaded zip/exe file as a local release (version from its name).
/// `seen` keeps the same file from appearing twice.
fn push_release_file(out: &mut Vec<LocalRelease>, seen: &mut std::collections::HashSet<PathBuf>, p: &Path) {
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext != "exe" && ext != "zip" {
        return;
    }
    if !seen.insert(p.to_path_buf()) {
        return;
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
        path: p.to_path_buf(),
        kind: kind_from_path(p),
    });
}

/// Scan a folder for previously downloaded releases. Supports:
/// - `releases/<version>/release.json` (portable extraction or installer link)
/// - `releases/<version>/<exe>.exe`
/// - `releases/<file>.exe|zip` directly
/// - `releases/downloads/<tag>/<file>.zip|exe` — release zips kept by the
///   updater (the only artifact an update leaves behind)
pub fn scan_releases(dir: &Path) -> Vec<LocalRelease> {
    let mut out = Vec::new();
    let mut seen: std::collections::HashSet<PathBuf> = Default::default();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            // release.json describing a prepared install
            let mut described = false;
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
                            described = true;
                        }
                    }
                }
            }
            if !described {
                if let Some(exe) = find_exe(&p) {
                    let version = p
                        .file_name()
                        .map(|x| x.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    seen.insert(exe.clone());
                    out.push(LocalRelease {
                        version: version.clone(),
                        name: version,
                        path: exe,
                        kind: ReleaseKind::Portable,
                    });
                }
                // zips kept directly in this folder
                let sub: Vec<std::fs::DirEntry> = std::fs::read_dir(&p)
                    .map(|s| s.flatten().collect())
                    .unwrap_or_default();
                for f in &sub {
                    push_release_file(&mut out, &mut seen, &f.path());
                }
            }
            // one level deeper (releases\downloads\<tag>\) — subfolder files only
            let sub: Vec<std::fs::DirEntry> = std::fs::read_dir(&p)
                .map(|s| s.flatten().collect())
                .unwrap_or_default();
            for f in &sub {
                let p2 = f.path();
                if p2.is_dir() {
                    if let Ok(deep) = std::fs::read_dir(&p2) {
                        for g in deep.flatten() {
                            if g.path().is_file() {
                                push_release_file(&mut out, &mut seen, &g.path());
                            }
                        }
                    }
                }
            }
            continue;
        }
        push_release_file(&mut out, &mut seen, &p);
    }
    out.sort_by(|a, b| cmp_versions(&a.version, &b.version).reverse());
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    InstallerStarted,
    AppLaunched,
}

fn spawn(path: &Path) -> Result<(), String> {
    crate::http::quiet(Command::new(path))
        .spawn()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

// ------------------------------------------------------------ self-update
//
// The exe lives at ONE fixed path for the whole lifetime of an install.
// Every version change — update, downgrade, switch from the Releases
// selector — replaces that exact file in place, so the desktop shortcut,
// the taskbar pin and every menu entry keep pointing at the same path —
// and therefore always open the newest (or selected) version. Nothing
// versioned is created next to the app; the downloaded release stays in
// the releases folder and nothing else of the old version survives.
//
// Portable releases (zip or bare exe) are staged as `<exe>.new` next to
// the running exe; the app exits; a hidden PowerShell swapper renames the
// old exe away (a rename works even while the file is running), moves the
// new one into place and starts it. Installer releases are started whole;
// their install script force-closes the running app first, so it can
// never hit the "file in use" failure on a locked exe.

/// Fixed exe name of the app.
pub const EXE_NAME: &str = "dbtb-mod-loader.exe";

/// Escape a value for use inside a PowerShell single-quoted string.
fn ps_q(s: &str) -> String {
    s.replace('\'', "''")
}

/// The exe currently running, its folder and the staging path for an update.
fn exe_paths() -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or("the exe has no parent folder")?;
    let new = dir.join(format!("{EXE_NAME}.new"));
    Ok((exe, dir, new))
}

/// Pull the app exe (a single self-contained file) out of a downloaded
/// portable release zip.
fn exe_from_zip(zip_path: &Path) -> Result<Vec<u8>, String> {
    let raw = std::fs::read(zip_path).map_err(|e| e.to_string())?;
    let entries = crate::ziprd::read_zip(&raw)?;
    let entries = crate::ziprd::strip_top_folder(entries);
    let mut exes: Vec<&crate::ziprd::ZipEntry> = entries
        .iter()
        .filter(|e| {
            let l = e.name.to_lowercase();
            l.ends_with(".exe") && !l.contains("unins") && !l.contains("setup")
        })
        .collect();
    if exes.is_empty() {
        exes = entries
            .iter()
            .filter(|e| e.name.to_lowercase().ends_with(".exe"))
            .collect();
    }
    let exe = exes
        .iter()
        .find(|e| e.name.to_lowercase().contains("dbtb"))
        .or_else(|| exes.first())
        .ok_or("the release zip contains no app exe")?;
    if exe.data.len() < 2 || &exe.data[..2] != b"MZ" {
        return Err("the exe inside the release zip is not a Windows program".into());
    }
    Ok(exe.data.clone())
}

/// Spawn the hidden swapper: it waits for this process to exit, force-closes
/// any lingering copy of the app (a second window would otherwise keep the
/// old exe busy), replaces the exe at its fixed path with the staged new
/// version, removes the old file, refreshes the desktop shortcut (same
/// fixed target — shortcut and taskbar pin stay valid) and starts the new
/// version. This process can exit right after the swapper has been started.
fn spawn_swapper() -> Result<(), String> {
    let (exe, dir, new) = exe_paths()?;
    let pid = std::process::id();
    let exe_s = exe.to_string_lossy().into_owned();
    let dir_s = dir.to_string_lossy().into_owned();
    let old_name = format!("{EXE_NAME}.old");
    let script = format!(
        "$ErrorActionPreference = 'SilentlyContinue'\n\
         $p = {pid}\n\
         for ($i = 0; $i -lt 160; $i++) {{\n\
         \x20 if (-not (Get-Process -Id $p -ErrorAction SilentlyContinue)) {{ break }}\n\
         \x20 Start-Sleep -Milliseconds 250\n\
         }}\n\
         $exe = '{exe}'\n\
         $new = '{new}'\n\
         $old = '{old}'\n\
         taskkill /IM {img} /F 2> $null | Out-Null\n\
         Start-Sleep -Milliseconds 300\n\
         for ($i = 0; $i -lt 40; $i++) {{\n\
         \x20 if (Test-Path -LiteralPath $old) {{ Remove-Item -Force -LiteralPath $old }}\n\
         \x20 if (-not (Test-Path -LiteralPath $old)) {{ break }}\n\
         \x20 Start-Sleep -Milliseconds 250\n\
         }}\n\
         for ($i = 0; $i -lt 40; $i++) {{\n\
         \x20 if (Test-Path -LiteralPath $new) {{\n\
         \x20   if (Test-Path -LiteralPath $exe) {{ Rename-Item -Force -LiteralPath $exe -NewName $old }}\n\
         \x20   Move-Item -Force -LiteralPath $new -Destination $exe\n\
         \x20 }}\n\
         \x20 if ((Test-Path -LiteralPath $exe) -and -not (Test-Path -LiteralPath $new)) {{ break }}\n\
         \x20 Start-Sleep -Milliseconds 500\n\
         }}\n\
         Remove-Item -Force -LiteralPath $old\n\
         Start-Process -FilePath $exe -WorkingDirectory '{dir}'\n\
         $ws = New-Object -ComObject WScript.Shell\n\
         $lnk = $ws.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Desktop')) '{lnk}'))\n\
         $lnk.TargetPath = $exe\n\
         $lnk.WorkingDirectory = '{dir}'\n\
         $lnk.IconLocation = ($exe + ',0')\n\
         $lnk.Save()\n",
        pid = pid,
        exe = ps_q(&exe_s),
        new = ps_q(&new.to_string_lossy()),
        old = ps_q(&old_name),
        dir = ps_q(&dir_s),
        lnk = ps_q(&format!("{SHORTCUT_NAME}.lnk")),
        img = EXE_NAME,
    );
    crate::http::quiet(Command::new("powershell"))
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .spawn()
        .map_err(|e| format!("could not start the update helper: {e}"))?;
    Ok(())
}

/// Stage `bytes` as the next version of the RUNNING exe: write them to
/// `<exe>.new` next to it, start the hidden swapper and tell the caller to
/// exit. Works no matter where the app is run from — the fixed install
/// path, a portable folder, anywhere — because the swap happens at the
/// running exe's own path, which the shortcut and taskbar pin point at.
fn stage_and_swap(bytes: &[u8]) -> Result<InstallAction, String> {
    let (_exe, _dir, new) = exe_paths()?;
    std::fs::write(&new, bytes).map_err(|e| format!("{}: {e}", new.display()))?;
    spawn_swapper()?;
    Ok(InstallAction::AppLaunched)
}

/// Install an update from a downloaded portable zip: pull the app exe out
/// of the zip, stage it next to the running one (`<exe>.new`), start the
/// hidden swapper and tell the caller to exit. The zip itself stays where
/// it is (the releases folder).
pub fn install_portable_update(zip_path: &Path) -> Result<InstallAction, String> {
    let bytes = exe_from_zip(zip_path)?;
    stage_and_swap(&bytes)
}

/// Install an update from a bare app exe (a portable folder release):
/// stage it next to the running exe and swap, exactly like the zip path.
pub fn install_portable_exe(exe_path: &Path) -> Result<InstallAction, String> {
    let bytes = std::fs::read(exe_path).map_err(|e| e.to_string())?;
    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err("this file is not a Windows program".into());
    }
    stage_and_swap(&bytes)
}

/// Remove leftovers of finished updates and of the old versioned install
/// layout: a staged `<exe>.new` / `<exe>.old` next to the exe and extracted
/// release folders under `releases\` (the release zips are kept). Called once
/// at startup; failures are ignored — cleaning up must never block the app.
pub fn cleanup_stale_update_files() {
    let Ok((exe, dir, new)) = exe_paths() else { return };
    let old = dir.join(format!("{EXE_NAME}.old"));
    let _ = std::fs::remove_file(&new);
    let _ = std::fs::remove_file(&old);
    let exe_dir = exe.parent().map(|p| p.to_path_buf());
    let rd = match std::fs::read_dir(releases_dir()) {
        Ok(rd) => rd,
        Err(_) => return,
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        // never touch the folder the running exe lives in
        if exe_dir.as_ref().map(|d| d == &p).unwrap_or(false) {
            continue;
        }
        let has_app = std::fs::read_dir(&p)
            .map(|rd| {
                rd.flatten().any(|f| {
                    f.path()
                        .extension()
                        .map(|x| x.to_string_lossy().to_lowercase() == "exe")
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if has_app {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// Switch the running app to a locally downloaded release. Portable and
/// zip releases are swapped in at the RUNNING exe's path — the same
/// mechanism an update uses — so the desktop shortcut and taskbar pin
/// open exactly the version that was picked, even after a downgrade.
/// Installer exes are started whole; their install script force-closes
/// the running app, replaces the exe at the install path and starts the
/// new version. The caller should exit the app on `AppLaunched`.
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
            install_portable_exe(&exe)
        }
        ReleaseKind::Zip => install_portable_update(&local.path),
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

/// Download the preferred asset of a GitHub release and install it. The
/// portable zip (preferred) updates the running app in place: the new exe
/// replaces the current one at the same fixed path and the app restarts
/// into the new version. A Setup installer exe is started instead when no
/// zip exists; its script force-closes the running app, installs and
/// relaunches, so old versions (1.5.0 and up) can always update too.
pub fn download_and_install(info: &ReleaseInfo) -> Result<InstallAction, String> {
    let asset = info.preferred_asset().ok_or("this release has no installer or portable zip")?;
    let dir = releases_dir();
    // the downloaded release zip is kept in releases\downloads\<tag>\
    let dl = dir.join("downloads").join(&info.tag);
    let dest = dl.join(&asset.name);
    http::download(&asset.url, &dest, 600)?;
    if dest.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() == Some("exe") {
        write_release_json(
            &dir.join(&info.tag),
            &info.version(),
            &info.name,
            &format!("../downloads/{}/{}", info.tag, asset.name),
            "installer",
        )?;
        spawn(&dest)?;
        Ok(InstallAction::InstallerStarted)
    } else {
        install_portable_update(&dest)
    }
}

// ---------------------------------------------------------- desktop shortcut

/// File name (without extension) of the desktop shortcut. The shortcut
/// targets the exe at its one fixed path, so it survives every update.
pub const SHORTCUT_NAME: &str = "DBTB Mod Loader";

/// Create or refresh the Desktop shortcut so it points at the CURRENT exe
/// path (Windows only). The path never changes across updates, so this runs
/// once per install/update and the shortcut keeps working forever.
pub fn create_desktop_shortcut() -> Result<String, String> {
    #[cfg(windows)]
    {
        let (exe, dir, _new) = exe_paths()?;
        let exe_s = exe.to_string_lossy().into_owned();
        let dir_s = dir.to_string_lossy().into_owned();
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $lnk = $ws.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Desktop')) '{lnk}')); \
             $lnk.TargetPath = '{exe}'; $lnk.WorkingDirectory = '{dir}'; \
             $lnk.IconLocation = ($exe + ',0'); $lnk.Save()",
            lnk = ps_q(&format!("{SHORTCUT_NAME}.lnk")),
            exe = ps_q(&exe_s),
            dir = ps_q(&dir_s),
        );
        let out = crate::http::quiet(Command::new("powershell"))
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .output()
            .map_err(|e| format!("PowerShell: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "shortcut failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(format!(
            "Desktop shortcut created — it points at {} and opens the newest version after every update",
            exe.display()
        ))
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
        // the portable zip is preferred: it swaps the running exe in place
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
        assert_eq!(r.preferred_asset().unwrap().name, "DBTB-1.0.0-portable.zip");
        // the installer is the fallback when a release ships no zip
        let r2 = ReleaseInfo { assets: vec![r.assets[1].clone()], ..r };
        assert_eq!(r2.preferred_asset().unwrap().name, "DBTB-Setup-1.0.0.exe");
    }
}
