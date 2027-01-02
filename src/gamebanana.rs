//! GameBanana community mods for Dragon Ball: The Breakers.
//!
//! The public apiv11 endpoints are undocumented but stable:
//!   GET /apiv11/Mod/Index?_nPerpage=20&_aFilters[Generic_Game]=26842&_nPage=1
//!   GET /apiv11/Mod/{id}/ProfilePage
//!   GET /apiv11/dl/{fileId}   (download, follows redirects)
//!
//! Images come from `_aPreviewMedia._aImages[0]` (`_sBaseUrl` + `_sFile220`).

use crate::http;
use crate::mods::{self, JVal};
use std::path::Path;

pub const GAME_ID: u64 = 26842;
pub const GAME_URL: &str = "https://gamebanana.com/games/26842";
pub const PER_PAGE: u32 = 20;

#[derive(Debug, Clone)]
pub struct GbMod {
    pub id: u64,
    pub name: String,
    pub version: String,
    pub author: String,
    pub profile: String,
    pub image: Option<String>,
    pub updated: i64,
    pub updated_date: String,
    pub downloads: u64,
}

#[derive(Debug, Clone)]
pub struct GbFile {
    /// the file's id on GameBanana — the most reliable update signal
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub url: String,
    /// upload timestamp (unix seconds; 0 when unknown)
    pub date: i64,
}

#[derive(Debug, Clone)]
pub struct GbDetail {
    pub base: GbMod,
    pub text: String,
    pub files: Vec<GbFile>,
    /// the mod's screenshots, full-size urls (first one = the preview image)
    pub shots: Vec<String>,
    /// names from the mod's credits ("Key Authors")
    pub authors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GbPage {
    pub mods: Vec<GbMod>,
    pub total: u64,
    pub page: u32,
}

fn s(v: &JVal, k: &str) -> String {
    v.get(k).map(|x| x.as_str().to_string()).unwrap_or_default()
}

fn n(v: &JVal, k: &str) -> i64 {
    v.get(k).map(|x| x.as_num()).unwrap_or(0.0) as i64
}

fn image_url(v: &JVal) -> Option<String> {
    let imgs = v.get("_aPreviewMedia")?.get("_aImages")?.as_arr();
    let first = imgs.first()?;
    let base = s(first, "_sBaseUrl");
    if base.is_empty() {
        return None;
    }
    for key in ["_sFile220", "_sFile100", "_sFile"] {
        let f = s(first, key);
        if !f.is_empty() {
            return Some(format!("{base}/{f}"));
        }
    }
    None
}

/// Every preview image of a mod, full size first — used to import the
/// screenshots a mod shows on GameBanana into the installed mod.
fn all_image_urls(v: &JVal) -> Vec<String> {
    let mut out = Vec::new();
    for im in v
        .get("_aPreviewMedia")
        .and_then(|m| m.get("_aImages"))
        .map(|a| a.as_arr())
        .unwrap_or(&[])
    {
        let base = s(im, "_sBaseUrl");
        if base.is_empty() {
            continue;
        }
        for key in ["_sFile", "_sFile530", "_sFile220", "_sFile100"] {
            let f = s(im, key);
            if !f.is_empty() {
                out.push(format!("{base}/{f}"));
                break;
            }
        }
    }
    out
}

/// The names under the mod's credits ("Key Authors" first, then any other
/// credit groups) — this is what GameBanana shows as the people behind a mod.
fn credit_names(v: &JVal) -> Vec<String> {
    let mut out = Vec::new();
    for g in v.get("_aCredits").map(|a| a.as_arr()).unwrap_or(&[]) {
        for a in g.get("_aAuthors").map(|a| a.as_arr()).unwrap_or(&[]) {
            let n = s(a, "_sName");
            if !n.is_empty() && !out.iter().any(|x| x == &n) {
                out.push(n);
            }
        }
    }
    out
}

fn parse_mod(v: &JVal) -> GbMod {
    let updated = n(v, "_tsDateModified");
    let mut version = s(v, "_sVersion");
    if version.is_empty() {
        version = s(v, "_sVersion");
    }
    GbMod {
        id: n(v, "_idRow") as u64,
        name: s(v, "_sName"),
        version,
        author: v.get("_aSubmitter").map(|a| s(a, "_sName")).unwrap_or_default(),
        profile: s(v, "_sProfileUrl"),
        image: image_url(v),
        updated,
        updated_date: if updated > 0 { http::unix_to_date(updated) } else { String::new() },
        downloads: n(v, "_nDownloadCount").max(0) as u64,
    }
}

/// One page of mods for the game.
pub fn list(page: u32) -> Result<GbPage, String> {
    let url = format!(
        "https://gamebanana.com/apiv11/Mod/Index?_nPerpage={PER_PAGE}&_aFilters%5BGeneric_Game%5D={GAME_ID}&_nPage={page}"
    );
    let body = http::get(&url, "application/json", 25)?;
    let text = String::from_utf8_lossy(&body).into_owned();
    let v = mods::jparse(&text)?;
    if !s(&v, "_sErrorCode").is_empty() {
        return Err(format!("GameBanana: {}", s(&v, "_sErrorMessage")));
    }
    let total = n(&v.get("_aMetadata").unwrap_or(&JVal::N(0.0)), "_nRecordCount").max(0) as u64;
    let mut out = Vec::new();
    for r in v.get("_aRecords").map(|a| a.as_arr()).unwrap_or(&[]) {
        out.push(parse_mod(r));
    }
    Ok(GbPage { mods: out, total, page })
}

/// Full profile page for one mod (description, files, version).
pub fn detail(id: u64) -> Result<GbDetail, String> {
    let url = format!("https://gamebanana.com/apiv11/Mod/{id}/ProfilePage");
    let body = http::get(&url, "application/json", 25)?;
    let text = String::from_utf8_lossy(&body).into_owned();
    let v = mods::jparse(&text)?;
    if !s(&v, "_sErrorCode").is_empty() {
        return Err(format!("GameBanana: {}", s(&v, "_sErrorMessage")));
    }
    let mut base = parse_mod(&v);
    base.name = s(&v, "_sName");
    base.profile = s(&v, "_sProfileUrl");
    base.author = v.get("_aSubmitter").map(|a| s(a, "_sName")).unwrap_or_default();
    let mut files = Vec::new();
    for f in v.get("_aFiles").map(|a| a.as_arr()).unwrap_or(&[]) {
        let url = s(f, "_sDownloadUrl");
        if url.is_empty() {
            continue;
        }
        files.push(GbFile {
            id: n(f, "_idRow").max(0) as u64,
            name: s(f, "_sFile"),
            size: n(f, "_nFilesize").max(0) as u64,
            url,
            date: n(f, "_tsDateAdded"),
        });
    }
    if !files.is_empty() {
        base.image = image_url(&v).or_else(|| base.image.clone());
    }
    Ok(GbDetail {
        base,
        text: http::strip_html(&s(&v, "_sText")),
        files,
        shots: all_image_urls(&v),
        authors: credit_names(&v),
    })
}

/// Does this installed mod need the GameBanana update? Compare versions when
/// both are set; otherwise compare the last-modified timestamps.
pub fn has_update(installed_version: &str, installed_updated: &str, remote: &GbMod) -> bool {
    if !installed_version.is_empty() && !remote.version.is_empty() {
        if installed_version != remote.version {
            return true;
        }
    }
    if !remote.updated_date.is_empty() {
        if installed_updated.is_empty() || installed_updated < remote.updated_date.as_str() {
            return true;
        }
    }
    false
}

/// The file an install/update should fetch: the LATEST one on the mod's page
/// (newest upload date, then highest file id — the highest version).
pub fn best_file(detail: &GbDetail) -> Option<&GbFile> {
    detail
        .files
        .iter()
        .max_by_key(|f| (f.date, f.id))
}

/// Detail-based update check for one installed mod: when both sides have a
/// file id, a different (higher) file id IS the update — that also catches
/// mods whose author did not bump the version string. Without file ids the
/// version/date comparison decides.
pub fn detail_has_update(
    installed_version: &str,
    installed_updated: &str,
    installed_file_id: &str,
    detail: &GbDetail,
) -> bool {
    if let (Some(f), Ok(ifid)) = (best_file(detail), installed_file_id.trim().parse::<u64>()) {
        if f.id > 0 {
            return f.id != ifid;
        }
    }
    has_update(installed_version, installed_updated, &detail.base)
}

pub fn supported_archive(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    matches!(ext.as_deref(), Some("zip") | Some("cpk") | Some("pak"))
}

/// How many preview images are pulled from GameBanana per install: the first
/// becomes the splash art, the rest are stored as screenshots.
const MAX_METADATA_IMAGES: usize = 6;

/// Fetch the mod's preview images (splash first). Failures are ignored —
/// a missing image must never fail the install itself.
fn fetch_metadata_images(detail: &GbDetail) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (i, url) in detail.shots.iter().take(MAX_METADATA_IMAGES).enumerate() {
        let name = if i == 0 {
            "splash.png".to_string()
        } else {
            let ext = url
                .rsplit('.')
                .next()
                .map(|e| e.to_lowercase())
                .filter(|e| e == "jpg" || e == "jpeg" || e == "png" || e == "gif" || e == "webp")
                .unwrap_or_else(|| "png".into());
            let ext = if ext == "jpeg" { "jpg" } else { ext.as_str() };
            format!("screenshot{i}.{ext}")
        };
        if let Ok(bytes) = http::get(url, "image/*", 30) {
            if image::load_from_memory(&bytes).is_ok() {
                out.push((name, bytes));
            }
        }
    }
    out
}

pub fn install(
    st: &mut mods::State,
    path: &Path,
    remote: &GbDetail,
) -> Result<String, String> {
    if !supported_archive(path) {
        return Err(format!(
            "unsupported archive type '{}' — extract it and import the .zip or .cpk inside",
            path.extension().map(|e| e.to_string_lossy()).unwrap_or_default()
        ));
    }
    let id = remote.base.id.to_string();
    let old = st
        .mods
        .iter()
        .find(|m| m.manifest.get("gb_id").map(|s| s == &id).unwrap_or(false))
        .cloned();
    // the site's identifiers always travel with the install; the descriptive
    // fields only FILL what the package itself does not carry (a zip exported
    // by the loader keeps its own richer mod.txt). gb_file_id is the exact
    // file this copy was built from — the update check compares against it.
    let file_id = best_file(remote).map(|f| f.id.to_string()).unwrap_or_default();
    let credits = remote.authors.join(", ");
    let images = fetch_metadata_images(remote);
    let (name, count, img_note) = mods::import_path_meta(
        st,
        path,
        &[
            ("gb_id", id.clone()),
            ("gb_version", remote.base.version.clone()),
            ("gb_updated", remote.base.updated_date.clone()),
            ("gb_file_id", file_id),
            ("gb_profile", remote.base.profile.clone()),
            ("gb_name", remote.base.name.clone()),
        ],
        &[
            ("author", remote.base.author.clone()),
            ("description", remote.text.clone()),
            ("url", remote.base.profile.clone()),
            ("credits", credits),
        ],
        &images,
    )?;
    // Replace the previously installed copy of this GameBanana mod (it may
    // have renamed itself) and keep its enabled flag and priority. The old
    // mod folder is deleted when the new copy has a different name, so no
    // stale files are left behind.
    let replaced = old.is_some();
    if let Some(o) = old {
        if o.name != name {
            st.mods.retain(|m| m.name != o.name);
            let old_dir = st.mod_dir(&o.name);
            if old_dir != st.mod_dir(&name) {
                let _ = std::fs::remove_dir_all(old_dir);
            }
        }
        if let Some(m) = st.mods.iter_mut().find(|m| m.name == name) {
            m.enabled = o.enabled;
            m.priority = o.priority;
        }
        mods::save_state(st)?;
    }
    Ok(format!(
        "installed '{name}' from GameBanana — {count} files{img_note}{}",
        if replaced { " (existing mod replaced)" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_detection() {
        let remote = GbMod {
            id: 1,
            name: "x".into(),
            version: "2.0".into(),
            author: String::new(),
            profile: String::new(),
            image: None,
            updated: 100,
            updated_date: "2026-01-01".into(),
            downloads: 0,
        };
        assert!(has_update("1.0", "", &remote));
        assert!(!has_update("2.0", "2026-01-01", &remote));
        assert!(has_update("", "", &remote));
    }

    #[test]
    fn supported_types() {
        assert!(supported_archive(Path::new("a.zip")));
        assert!(supported_archive(Path::new("a.CPK")));
        assert!(!supported_archive(Path::new("a.rar")));
    }
}
