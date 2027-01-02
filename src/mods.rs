//! Mod model, manager state (hand-rolled JSON — no deps), import from
//! folder or zip, conflict diffing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Mod {
    pub name: String,
    pub manifest: BTreeMap<String, String>,
    pub cpk_path: PathBuf,
    pub enabled: bool,
    pub priority: u64, // blanket priority; higher wins
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub game_dir: PathBuf,
    pub vanilla_size: u64,
    pub backed_up: bool,
    pub encrypt_content: bool,
    pub mods: Vec<Mod>,
    pub per_file: BTreeMap<String, String>, // file -> winning mod
    pub sources: BTreeMap<String, String>,  // file -> mod that installed it
}

impl State {
    pub fn manager_dir(&self) -> PathBuf {
        self.game_dir.join("modmanager")
    }
    pub fn data42(&self) -> PathBuf {
        self.game_dir.join("cpk").join("data42.cpk")
    }
    pub fn backup_path(&self) -> PathBuf {
        self.manager_dir().join("backups").join("data42.backup.cpk")
    }
    pub fn state_path(&self) -> PathBuf {
        self.manager_dir().join("state.json")
    }
    pub fn mod_dir(&self, name: &str) -> PathBuf {
        self.manager_dir().join("mods").join(safe_name(name))
    }
}

/// Special per-file winner meaning "ignore every mod for this file and keep
/// the game's original". Not a valid mod name (safe_name maps it the same,
/// but imports reject it explicitly).
pub const VANILLA_PICK: &str = "__game__";

pub fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// mod.txt: one key=value per line, '#' comments. Any unknown keys are kept.
pub fn parse_manifest(txt: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for line in txt.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            m.insert(
                k.trim().to_lowercase(),
                manifest_unescape(v.trim()),
            );
        }
    }
    m
}

/// Files inside a mod cpk as resolved keys (DirName/FileName joined).
/// Adds (or replaces) one file in a mod by GAME PATH. The stored name comes
/// from the confirmed algorithm — `UPPER(HEX(SHA-256("IC4" + path)))` — so
/// brand-new files (textures, models, sounds the game never shipped) land
/// exactly where the game looks for them, and the highest-numbered archive
/// rule makes data42.cpk win over everything below it.
pub fn add_game_file(
    st: &mut State,
    mod_name: &str,
    game_path: &str,
    bytes: Vec<u8>,
) -> Result<(), String> {
    use crate::cpk::{Cpk, Entry};
    use crate::names::hash_path;
    let m = st
        .mods
        .iter_mut()
        .find(|m| m.name == mod_name)
        .ok_or_else(|| format!("no mod named {mod_name}"))?;
    let name = hash_path(game_path);
    let path = m.cpk_path.clone();
    let mut c = Cpk::load(&path)?;
    if let Some(e) = c.entries.iter_mut().find(|e| e.name == name) {
        e.payload = bytes.clone();
        e.extract = bytes.len() as u64;
        e.compressed = false;
        e.unreadable = false;
        e.file_size_orig = Some(bytes.len() as u64);
    } else {
        c.entries.push(Entry {
            dir: String::new(),
            name: name.clone(),
            payload: bytes.clone(),
            extract: bytes.len() as u64,
            ident: 0,
            source: Some(m.name.clone()),
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: Some(bytes.len() as u64),
        });
    }
    let blob = c.build();
    crate::cpk::Cpk::write_atomic(&path, &blob)?;
    // the merge keys files by their RESOLVED name — a brand-new file's hash
    // is not in the DB, so it stays the raw hash, exactly what mod_files()
    // produces for it
    if !m.files.contains(&name) {
        m.files.push(name);
        m.files.sort();
    }
    save_state(st)
}

pub fn mod_files(cpk: &crate::cpk::Cpk, res: &crate::names::Resolver) -> Vec<String> {
    let mut out = Vec::new();
    for e in &cpk.entries {
        let raw = e.key();
        let (key, _) = res.resolve(&raw, e.ident);
        out.push(key);
    }
    out.sort();
    out.dedup();
    out
}

/// Files touched by more than one mod.
pub fn conflicts(mods_files: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (m, files) in mods_files {
        for f in files {
            seen.entry(f.clone()).or_default().push(m.clone());
        }
    }
    seen.retain(|_, v| v.len() > 1);
    seen
}

// ------------------------------------------------------- minimal JSON I/O
pub fn jstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Tiny JSON object parser sufficient for our own state files.
pub fn jparse(s: &str) -> Result<JVal, String> {
    let mut p = P { s: s.as_bytes(), i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    Ok(v)
}

#[derive(Debug, Clone)]
pub enum JVal {
    Obj(BTreeMap<String, JVal>),
    Arr(Vec<JVal>),
    S(String),
    N(f64),
    B(bool),
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}
impl<'a> P<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Result<JVal, String> {
        self.ws();
        match self.s.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                let mut m = BTreeMap::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(JVal::Obj(m));
                }
                loop {
                    self.ws();
                    let k = self.value()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return Err("expected ':'".into());
                    }
                    self.i += 1;
                    let v = self.value()?;
                    if let JVal::S(k) = k {
                        m.insert(k, v);
                    }
                    self.ws();
                    match self.s.get(self.i) {
                        Some(&b',') => self.i += 1,
                        Some(&b'}') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err("expected ',' or '}'".into()),
                    }
                }
                Ok(JVal::Obj(m))
            }
            Some(b'[') => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(JVal::Arr(a));
                }
                loop {
                    let v = self.value()?;
                    a.push(v);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(&b',') => self.i += 1,
                        Some(&b']') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err("expected ',' or ']'".into()),
                    }
                }
                Ok(JVal::Arr(a))
            }
            Some(b'"') => {
                self.i += 1;
                let mut out = String::new();
                while let Some(&c) = self.s.get(self.i) {
                    self.i += 1;
                    match c {
                        b'"' => return Ok(JVal::S(out)),
                        b'\\' => {
                            let e = *self.s.get(self.i).ok_or("bad escape")?;
                            self.i += 1;
                            match e {
                                b'n' => out.push('\n'),
                                b't' => out.push('\t'),
                                b'r' => out.push('\r'),
                                b'"' => out.push('"'),
                                b'\\' => out.push('\\'),
                                b'u' => {
                                    let hx = std::str::from_utf8(
                                        &self.s[self.i..self.i + 4],
                                    )
                                    .map_err(|_| "bad \\u")?;
                                    self.i += 4;
                                    let cp = u32::from_str_radix(hx, 16)
                                        .map_err(|_| "bad \\u")?;
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                }
                                other => out.push(other as char),
                            }
                        }
                        c => {
                            // UTF-8 pass-through
                            let start = self.i - 1;
                            let len = utf8_len(c);
                            self.i = start + len;
                            out.push_str(&String::from_utf8_lossy(
                                &self.s[start..self.i],
                            ));
                        }
                    }
                }
                Err("unterminated string".into())
            }
            Some(c) if c.is_ascii_digit() || *c == b'-' => {
                let start = self.i;
                while self.i < self.s.len()
                    && (self.s[self.i].is_ascii_digit()
                        || matches!(self.s[self.i], b'-' | b'.' | b'e' | b'E' | b'+'))
                {
                    self.i += 1;
                }
                let n = std::str::from_utf8(&self.s[start..self.i])
                    .map_err(|_| "bad number")?
                    .parse::<f64>()
                    .map_err(|_| "bad number")?;
                Ok(JVal::N(n))
            }
            _ => {
                if s_starts(self.s, self.i, b"true") {
                    self.i += 4;
                    Ok(JVal::B(true))
                } else if s_starts(self.s, self.i, b"false") {
                    self.i += 5;
                    Ok(JVal::B(false))
                } else if s_starts(self.s, self.i, b"null") {
                    self.i += 4;
                    Ok(JVal::N(0.0))
                } else {
                    Err("unexpected token".into())
                }
            }
        }
    }
}

fn utf8_len(b: u8) -> usize {
    match b {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}
fn s_starts(s: &[u8], i: usize, pat: &[u8]) -> bool {
    s.len() >= i + pat.len() && &s[i..i + pat.len()] == pat
}

impl JVal {
    pub fn get(&self, k: &str) -> Option<&JVal> {
        match self {
            JVal::Obj(m) => m.get(k),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            JVal::S(s) => s,
            _ => "",
        }
    }
    pub fn as_num(&self) -> f64 {
        match self {
            JVal::N(n) => *n,
            _ => 0.0,
        }
    }
    pub fn as_bool(&self) -> bool {
        matches!(self, JVal::B(true))
    }
    pub fn as_arr(&self) -> &[JVal] {
        match self {
            JVal::Arr(a) => a,
            _ => &[],
        }
    }
}

// ------------------------------------------------------- state persistence
pub fn save_state(st: &State) -> Result<(), String> {
    std::fs::create_dir_all(st.manager_dir()).map_err(|e| e.to_string())?;
    let mut j = String::from("{\n");
    j += &format!("  \"game_dir\": {},\n", jstr(&st.game_dir.to_string_lossy()));
    j += &format!("  \"vanilla_size\": {},\n", st.vanilla_size);
    j += &format!("  \"backed_up\": {},\n", st.backed_up);
    j += &format!("  \"encrypt_content\": {},\n", st.encrypt_content);
    j += "  \"mods\": [\n";
    for (i, m) in st.mods.iter().enumerate() {
        j += "    {\n";
        j += &format!("      \"name\": {},\n", jstr(&m.name));
        j += &format!("      \"cpk\": {},\n", jstr(&m.cpk_path.to_string_lossy()));
        j += &format!("      \"enabled\": {},\n", m.enabled);
        j += &format!("      \"priority\": {},\n", m.priority);
        j += "      \"manifest\": {";
        for (n, (key, v)) in m.manifest.iter().enumerate() {
            if n > 0 {
                j += ", ";
            }
            j += &format!("{}: {}", jstr(key), jstr(v));
        }
        j += "},\n";
        j += "      \"files\": [";
        for (n, f) in m.files.iter().enumerate() {
            if n > 0 {
                j += ", ";
            }
            j += &jstr(f);
        }
        j += "]\n";
        j += "    }";
        if i + 1 < st.mods.len() {
            j += ",";
        }
        j += "\n";
    }
    j += "  ],\n";
    j += "  \"per_file\": {";
    for (n, (k, v)) in st.per_file.iter().enumerate() {
        if n > 0 {
            j += ", ";
        }
        j += &format!("{}: {}", jstr(k), jstr(v));
    }
    j += "},\n";
    j += "  \"sources\": {";
    for (n, (k, v)) in st.sources.iter().enumerate() {
        if n > 0 {
            j += ", ";
        }
        j += &format!("{}: {}", jstr(k), jstr(v));
    }
    j += "}\n}";
    let tmp = st.state_path().with_extension("tmp");
    std::fs::write(&tmp, j).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, st.state_path()).map_err(|e| e.to_string())
}

pub fn load_state(path: &Path) -> Result<State, String> {
    let txt = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let v = jparse(&txt)?;
    let mut st = State::default();
    st.game_dir = PathBuf::from(v.get("game_dir").map(|s| s.as_str()).unwrap_or(""));
    st.vanilla_size = v.get("vanilla_size").map(|n| n.as_num()).unwrap_or(0.0) as u64;
    st.backed_up = v.get("backed_up").map(|b| b.as_bool()).unwrap_or(false);
    st.encrypt_content = v.get("encrypt_content").map(|b| b.as_bool()).unwrap_or(true);
    for m in v.get("mods").map(|a| a.as_arr()).unwrap_or(&[]) {
        let mut mo = Mod {
            name: m.get("name").map(|s| s.as_str()).unwrap_or("").to_string(),
            cpk_path: PathBuf::from(m.get("cpk").map(|s| s.as_str()).unwrap_or("")),
            enabled: m.get("enabled").map(|b| b.as_bool()).unwrap_or(false),
            priority: m.get("priority").map(|n| n.as_num()).unwrap_or(0.0) as u64,
            ..Default::default()
        };
        if let Some(JVal::Obj(man)) = m.get("manifest") {
            for (k, val) in man {
                mo.manifest.insert(k.clone(), val.as_str().to_string());
            }
        }
        mo.files = m
            .get("files")
            .map(|a| a.as_arr().iter().map(|f| f.as_str().to_string()).collect())
            .unwrap_or_default();
        st.mods.push(mo);
    }
    if let Some(JVal::Obj(pf)) = v.get("per_file") {
        for (k, val) in pf {
            st.per_file.insert(k.clone(), val.as_str().to_string());
        }
    }
    if let Some(JVal::Obj(src)) = v.get("sources") {
        for (k, val) in src {
            st.sources.insert(k.clone(), val.as_str().to_string());
        }
    }
    Ok(st)
}

// ------------------------------------------------- shared import / export

/// Rebuild the mod.txt text from a manifest map. Well-known keys come first
/// in a stable order, everything else alphabetical.
pub fn manifest_txt(manifest: &BTreeMap<String, String>) -> String {
    let known = [
        "name", "version", "author", "credits", "splash", "screenshots", "description", "url",
    ];
    let mut lines = vec!["# mod manifest for the DBTB Mod Loader".to_string()];
    for k in known {
        if let Some(v) = manifest.get(k) {
            lines.push(format!("{k}={}", manifest_escape(v)));
        }
    }
    for (k, v) in manifest {
        if !known.contains(&k.as_str()) {
            lines.push(format!("{k}={}", manifest_escape(v)));
        }
    }
    lines.join("\n") + "\n"
}

/// Values must stay on one mod.txt line: descriptions copied from GameBanana
/// carry line breaks, so they are escaped (`\\n`, `\\r`, `\\\\`) and undone by
/// [`parse_manifest`] — a multi-line description now survives every
/// export → import round trip unchanged.
fn manifest_escape(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn manifest_unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn auto_manifest(stem: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("name".into(), stem.replace('_', " ").trim().to_string());
    m.insert("version".into(), "1.0".into());
    m.insert("author".into(), String::new());
    m.insert("description".into(), String::new());
    m
}

/// Import a mod from a zip file, a bare .cpk/.pak file or a folder. The
/// manifest is optional everywhere: when missing, one is generated from the
/// archive's file stem. Returns a human-readable summary.
pub fn import_path(st: &mut State, path: &std::path::Path) -> Result<String, String> {
    let (name, n, imgs) = import_path_meta(st, path, &[], &[], &[])?;
    Ok(format!(
        "imported '{name}' — {n} files{imgs} (disabled by default)"
    ))
}

// ------------------------------------------------- metadata images

/// Normalize any supported image bytes to PNG so the app always stores the
/// splash as `splash.png` regardless of the source format.
fn as_png(bytes: &[u8]) -> Vec<u8> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return bytes.to_vec();
    }
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let mut out = std::io::Cursor::new(Vec::new());
            if img.write_to(&mut out, image::ImageFormat::Png).is_ok() {
                out.into_inner()
            } else {
                bytes.to_vec()
            }
        }
        Err(_) => bytes.to_vec(),
    }
}

/// Write metadata images (splash + screenshots) into the mod folder and set
/// the matching manifest keys (`splash`, `screenshots`). Returns how many
/// images were stored. Screenshot files are renamed `shot_<n>.<ext>` so
/// names from any source stay unique and safe on disk.
pub fn store_images_into(
    dir: &Path,
    images: Vec<(String, Vec<u8>)>,
    manifest: &mut BTreeMap<String, String>,
) -> usize {
    let mut splash: Option<Vec<u8>> = None;
    let mut shots: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, bytes) in images {
        let lower = name.to_lowercase();
        if lower.starts_with("splash") {
            if splash.is_none() {
                splash = Some(as_png(&bytes));
            }
        } else {
            let ext = if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
                "jpg"
            } else {
                "png"
            };
            shots.push((format!("shot_{}.{ext}", shots.len() + 1), bytes));
        }
    }
    // no explicit splash but screenshots exist: promote the first one so the
    // mod card still shows art
    let first_shot = shots.first().map(|(_, b)| as_png(b));
    let splash_bytes = splash.or(first_shot);
    let mut stored = 0usize;
    if let Some(b) = splash_bytes {
        if std::fs::write(dir.join("splash.png"), &b).is_ok() {
            manifest.insert("splash".into(), "splash.png".into());
            stored += 1;
        }
    }
    if !shots.is_empty() {
        let shot_dir = dir.join("screenshots");
        if std::fs::create_dir_all(&shot_dir).is_ok() {
            let mut names = Vec::new();
            for (fname, b) in &shots {
                if std::fs::write(shot_dir.join(fname), b).is_ok() {
                    names.push(format!("screenshots/{fname}"));
                    stored += 1;
                }
            }
            if !names.is_empty() {
                manifest.insert("screenshots".into(), names.join(";"));
            }
        }
    }
    stored
}

/// Same as [`import_path`] but merges extra manifest keys (used for GameBanana
/// metadata: gb_id, gb_version, gb_url, gb_profile) into the generated mod.txt.
/// `extra` keys always win over the package's own manifest; `fill` keys are
/// only applied when the manifest does not have a non-empty value yet (used
/// for the GameBanana author / description / credits so a package that already
/// carries richer info keeps it); `images` are metadata images supplied by the
/// caller (GameBanana previews) and take precedence over images inside the
/// package. Returns (mod name, file count, image note).
pub fn import_path_meta(
    st: &mut State,
    path: &std::path::Path,
    extra: &[(&str, String)],
    fill: &[(&str, String)],
    images: &[(String, Vec<u8>)],
) -> Result<(String, usize, String), String> {
    ensure_manager_dir(st);
    let lower = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let (txt, cpk_bytes, stem, mut pkg_images) = if lower == "zip" {
        let raw = std::fs::read(path).map_err(|e| e.to_string())?;
        let entries = crate::ziprd::read_zip(&raw)?;
        let entries = crate::ziprd::strip_top_folder(entries);
        let p = crate::ziprd::pick_mod_members(&entries)?;
        (p.txt, p.arch, p.stem, p.images)
    } else if lower == "cpk" || lower == "pak" {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mod".into());
        (
            None,
            std::fs::read(path).map_err(|e| e.to_string())?,
            stem,
            Vec::new(),
        )
    } else if path.is_dir() {
        let mut files: Vec<_> = std::fs::read_dir(path)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|f| f.path())
            .collect();
        files.sort();
        let take = |exts: &[&str]| {
            files
                .iter()
                .find(|p| {
                    p.extension()
                        .map(|e| exts.contains(&e.to_string_lossy().to_lowercase().as_str()))
                        .unwrap_or(false)
                })
                .cloned()
        };
        let txt_path = take(&["txt"]);
        let arch_path = take(&["cpk", "pak"]).ok_or(
            "mod folder needs one .cpk or .pak archive (a .pak is treated exactly like a .cpk)",
        )?;
        let stem = arch_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mod".into());
        // metadata images in the folder: splash.* at the top level plus
        // everything under screenshots\
        let mut images: Vec<(String, Vec<u8>)> = Vec::new();
        for f in &files {
            let Some(name) = f.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let lower_f = name.to_lowercase();
            if f.is_file()
                && (lower_f.starts_with("splash")
                    && (lower_f.ends_with(".png") || lower_f.ends_with(".jpg") || lower_f.ends_with(".jpeg")))
            {
                if let Ok(b) = std::fs::read(f) {
                    images.push((name, b));
                }
            } else if f.is_dir() && lower_f == "screenshots" {
                if let Ok(rd) = std::fs::read_dir(f) {
                    let mut shots: Vec<(String, Vec<u8>)> = rd
                        .flatten()
                        .filter_map(|e| {
                            let n = e.file_name().to_string_lossy().into_owned();
                            let l = n.to_lowercase();
                            let img = l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg");
                            if img {
                                std::fs::read(e.path()).ok().map(|b| (n, b))
                            } else {
                                None
                            }
                        })
                        .collect();
                    shots.sort_by(|a, b| a.0.cmp(&b.0));
                    images.append(&mut shots);
                }
            }
        }
        (
            txt_path
                .map(|p| std::fs::read_to_string(p).map_err(|e| e.to_string()))
                .transpose()?,
            std::fs::read(&arch_path).map_err(|e| e.to_string())?,
            stem,
            images,
        )
    } else {
        return Err("import expects a .zip, a .cpk/.pak file or a mod folder".into());
    };
    // caller-supplied metadata images (GameBanana previews) come first so
    // they win over images the package itself carries
    let mut all_images: Vec<(String, Vec<u8>)> = images.to_vec();
    all_images.append(&mut pkg_images);

    let mut manifest = match txt {
        Some(t) if t.lines().any(|l| l.contains('=')) => {
            let mut m = parse_manifest(&t);
            if m.get("name").map(|s| s.trim().is_empty()).unwrap_or(true) {
                m.insert("name".into(), stem.clone());
            }
            m
        }
        _ => auto_manifest(&stem),
    };
    // Caller-supplied keys that always win (GameBanana identifiers and
    // similar), then keys that only fill what the package does not carry.
    for (k, v) in extra {
        manifest.insert((*k).to_string(), v.clone());
    }
    for (k, v) in fill {
        let empty = manifest
            .get(*k)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if empty && !v.trim().is_empty() {
            manifest.insert((*k).to_string(), v.clone());
        }
    }
    let name = manifest
        .get("name")
        .cloned()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| stem.clone());
    if name == VANILLA_PICK {
        return Err("a mod cannot be named '__game__' (reserved for 'keep the game's file')".into());
    }

    let dir = st.mod_dir(&name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let n_images = store_images_into(&dir, all_images, &mut manifest);
    std::fs::write(dir.join("mod.txt"), manifest_txt(&manifest)).map_err(|e| e.to_string())?;
    let cpk_path = dir.join(format!("{}.cpk", safe_name(&stem)));
    std::fs::write(&cpk_path, &cpk_bytes).map_err(|e| e.to_string())?;
    st.mods.retain(|m| m.name != name);
    st.mods.push(Mod {
        name: name.clone(),
        manifest,
        cpk_path,
        enabled: false,
        priority: 0,
        files: Vec::new(),
    });
    sync_files_pub(st)?;
    let n = st
        .mods
        .iter()
        .find(|m| m.name == name)
        .map(|m| m.files.len())
        .unwrap_or(0);
    save_state(st)?;
    let img_note = if n_images > 0 {
        format!(", {n_images} metadata image(s)")
    } else {
        String::new()
    };
    Ok((name, n, img_note))
}

/// Export a mod: save it as a folder or a zip with the manifest metadata, the
/// splash image and every stored screenshot — everything a GameBanana upload
/// or another import needs. `ext` chooses the payload extension (cpk or pak).
pub fn export_mod(
    st: &State,
    name: &str,
    manifest: &BTreeMap<String, String>,
    dest: &std::path::Path,
    as_zip: bool,
    ext: &str,
) -> Result<String, String> {
    let dir = st.mod_dir(name);
    let payload = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|f| f.path())
        .find(|p| {
            p.is_file()
                && p.extension()
                    .map(|e| {
                        let e = e.to_string_lossy().to_lowercase();
                        e == "cpk" || e == "pak"
                    })
                    .unwrap_or(false)
        })
        .ok_or("mod has no .cpk/.pak payload to export")?;
    let payload_bytes = std::fs::read(&payload).map_err(|e| e.to_string())?;
    let splash = std::fs::read(dir.join("splash.png")).ok();
    // every stored screenshot goes along (screenshots\shot_N.png/jpg)
    let mut shots: Vec<(String, Vec<u8>)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir.join("screenshots")) {
        for f in rd.flatten() {
            let p = f.path();
            let l = p
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if p.is_file() && (l == "png" || l == "jpg" || l == "jpeg") {
                if let (Some(fname), Ok(b)) = (
                    p.file_name().map(|n| n.to_string_lossy().into_owned()),
                    std::fs::read(&p),
                ) {
                    shots.push((fname, b));
                }
            }
        }
        shots.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let safe = safe_name(name);
    let ext = ext.to_lowercase();
    let ext = if ext == "pak" { "pak" } else { "cpk" };

    if as_zip {
        let mut zip_path = dest.to_path_buf();
        if zip_path.extension().map(|e| e.to_string_lossy().to_lowercase() != "zip").unwrap_or(true) {
            zip_path.set_extension("zip");
        }
        let mut members: Vec<(String, Vec<u8>)> =
            vec![("mod.txt".into(), manifest_txt(manifest).into_bytes())];
        members.push((format!("{safe}.{ext}"), payload_bytes));
        if let Some(sp) = &splash {
            members.push(("splash.png".into(), sp.clone()));
        }
        for (fname, b) in &shots {
            members.push((format!("screenshots/{fname}"), b.clone()));
        }
        let blob = crate::ziprd::write_zip(&members);
        std::fs::write(&zip_path, &blob).map_err(|e| e.to_string())?;
        Ok(format!(
            "saved mod package: {} (mod.txt + {}.{ext}{}{})",
            zip_path.display(),
            safe,
            if splash.is_some() { " + splash.png" } else { "" },
            if shots.is_empty() {
                String::new()
            } else {
                format!(" + {} screenshot(s)", shots.len())
            }
        ))
    } else {
        std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
        std::fs::write(dest.join("mod.txt"), manifest_txt(manifest)).map_err(|e| e.to_string())?;
        let out_payload = dest.join(format!("{safe}.{ext}"));
        std::fs::write(&out_payload, &payload_bytes).map_err(|e| e.to_string())?;
        if let Some(sp) = &splash {
            std::fs::write(dest.join("splash.png"), sp).map_err(|e| e.to_string())?;
        }
        if !shots.is_empty() {
            let shot_dir = dest.join("screenshots");
            std::fs::create_dir_all(&shot_dir).map_err(|e| e.to_string())?;
            for (fname, b) in &shots {
                std::fs::write(shot_dir.join(fname), b).map_err(|e| e.to_string())?;
            }
        }
        Ok(format!(
            "saved mod folder: {} ({} + mod.txt{}{})",
            dest.display(),
            out_payload.file_name().unwrap_or_default().to_string_lossy(),
            if splash.is_some() { " + splash.png" } else { "" },
            if shots.is_empty() {
                String::new()
            } else {
                format!(" + {} screenshot(s)", shots.len())
            }
        ))
    }
}

fn ensure_manager_dir(st: &State) {
    let _ = std::fs::create_dir_all(st.manager_dir());
}

pub(crate) fn sync_files_pub(st: &mut State) -> Result<(), String> {
    let res = crate::names::Resolver::new();
    let dirs: Vec<PathBuf> = st.mods.iter().map(|m| st.mod_dir(&m.name)).collect();
    for (m, dir) in st.mods.iter_mut().zip(dirs) {
        if !m.cpk_path.exists() {
            if let Some(c) = std::fs::read_dir(&dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .find(|f| {
                    f.path()
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase() == "cpk")
                        .unwrap_or(false)
                })
            {
                m.cpk_path = c.path();
            }
        }
        let c = crate::cpk::Cpk::load(&m.cpk_path)?;
        m.files = mod_files(&c, &res);
    }
    Ok(())
}


// ------------------------------------------------- merge mods into one

/// Combine several installed mods into one new mod. `winners` maps a file
/// key to the source mod that must provide it (explicit user choice);
/// unspecified conflicts fall back to blanket priority (higher wins, and a
/// mod's files always beat the game's files — that is decided at merge-into-
/// data42 time, not here).
pub fn merge_mods_into(
    st: &mut State,
    name: &str,
    sources: &[String],
    winners: &BTreeMap<String, String>,
    disable_sources: bool,
    inherit: Option<&str>,
) -> Result<String, String> {
    let name_t = name.trim();
    if name_t.is_empty() {
        return Err("merged mod needs a name".into());
    }
    if name_t == VANILLA_PICK {
        return Err("'__game__' is reserved and cannot be a mod name".into());
    }
    if st.mods.iter().any(|m| m.name == name_t) {
        return Err(format!("a mod named '{name_t}' already exists"));
    }
    let mut picked: Vec<Mod> = Vec::new();
    for src in sources {
        match st.mods.iter().find(|m| &m.name == src) {
            Some(m) => {
                if !picked.iter().any(|p| p.name == m.name) {
                    picked.push(m.clone());
                }
            }
            None => return Err(format!("no mod named '{src}'")),
        }
    }
    if picked.is_empty() {
        return Err("pick at least one mod to merge".into());
    }

    // winner per file key: explicit pick if valid, else blanket priority
    // (sorted ascending, so the higher-priority mod overwrites later)
    picked.sort_by(|a, b| (a.priority, &a.name).cmp(&(b.priority, &b.name)));
    let mut cpks: BTreeMap<String, crate::cpk::Cpk> = BTreeMap::new();
    for m in &picked {
        let c = crate::cpk::Cpk::load(&m.cpk_path)
            .map_err(|e| format!("mod {} unreadable: {e}", m.name))?;
        cpks.insert(m.name.clone(), c);
    }

    // Winner per RESOLVED key, derived from the actual archive entries. The
    // files lists hold resolved keys (hash → path), while an entry's raw
    // key is its stored name (usually a 64-hex hash) — matching one against
    // the other silently dropped every file whose hash resolves to a real
    // path. picked is sorted by priority ascending, so later mods
    // overwrite: the higher priority wins a shared key.
    let res = crate::names::Resolver::new();
    let mut provider: BTreeMap<String, String> = BTreeMap::new();
    for m in &picked {
        for e in &cpks[&m.name].entries {
            let (resolved, _) = res.resolve(&e.key(), e.ident);
            provider.insert(resolved, m.name.clone());
        }
    }
    let conflicts_n = crate::mods::conflicts(
        &picked
            .iter()
            .map(|m| (m.name.clone(), m.files.clone()))
            .collect(),
    )
    .len();
    for (k, w) in winners {
        // only accept picks naming one of the picked mods for a key one of
        // them actually provides
        if provider.contains_key(k) && picked.iter().any(|p| &p.name == w) {
            provider.insert(k.clone(), w.clone());
        }
    }

    // union of files: every resolved key appears exactly once, provided by
    // the winning mod (raw names preserved so the merged mod behaves
    // exactly like its sources)
    let mut entries: Vec<crate::cpk::Entry> = Vec::new();
    for m in &picked {
        let c = &cpks[&m.name];
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for e in &c.entries {
            let (resolved, _) = res.resolve(&e.key(), e.ident);
            match provider.get(&resolved) {
                Some(w) if w == &m.name => {}
                Some(_) => continue, // another mod provides this key
                None => {} // the provider covers every entry key; kept for safety
            }
            if !seen.insert(resolved) {
                continue; // the same resolved key twice in one mod: keep the first
            }
            entries.push(crate::cpk::Entry {
                compressed: false,
                dir: e.dir.clone(),
                name: e.name.clone(),
                payload: e.payload.clone(),
                extract: e.extract,
                ident: 0, // reassigned below
                source: None,
                unreadable: false,
                file_offset_orig: None,
                file_size_orig: None,
            });
        }
    }
    if entries.is_empty() {
        return Err("the picked mods provide no files".into());
    }

    let mut return_info: Vec<String> = Vec::new();
    // Character-unit tables: when several picked mods touch one, the merged
    // mod carries the COMBINED table (game entries + every mod's changes)
    // instead of one mod's file — same rule the loader applies at save time.
    let res2 = &res;
    for path in crate::unitdata::UNIT_PATHS {
        // providers in ascending priority (picked is already sorted)
        let mut providers: Vec<(String, Vec<u8>)> = Vec::new();
        let mut stored_name: Option<String> = None;
        for m in &picked {
            let c = &cpks[&m.name];
            for e in &c.entries {
                let (resolved, _) = res2.resolve(&e.key(), e.ident);
                if resolved == path {
                    let bytes = if e.compressed {
                        crate::layla::decompress(&e.payload).map_err(|err| {
                            format!("mod {}: {path} cannot be merged ({err})", m.name)
                        })?
                    } else {
                        e.payload.clone()
                    };
                    providers.push((m.name.clone(), bytes));
                    stored_name = Some(e.name.clone());
                }
            }
        }
        if providers.is_empty() {
            continue;
        }
        // a single provider has nothing to reconcile — keep its file as-is
        if providers.len() < 2 {
            continue;
        }
        // merge base: the game's own table — only a validated copy counts
        // (see merge::pick_vanilla_table); without one, additions-only
        let mut notes = Vec::new();
        let base = crate::merge::pick_vanilla_table(&st.game_dir, path, &providers, &mut notes);
        let (bytes, stats, _dropped) = crate::merge::combine(base, &providers)
            .map_err(|e| format!("{path}: {e}"))?;
        let short = path.rsplit('/').next().unwrap_or(path);
        for n in &notes {
            return_info.push(format!("{short}: {n}"));
        }
        if let Some(name) = stored_name {
            if let Some(e) = entries.iter_mut().find(|e| e.name == name) {
                e.payload = bytes;
                e.extract = e.payload.len() as u64;
                e.compressed = false;
            }
            let desc: Vec<String> = stats
                .iter()
                .filter(|(_, (edits, adds, drops))| *edits > 0 || *adds > 0 || *drops > 0)
                .map(|(label, (edits, adds, drops))| {
                    let mut d = format!("{label}: {edits} updated, {adds} added");
                    if *drops > 0 {
                        d.push_str(&format!(", {drops} duplicate entries dropped"));
                    }
                    d
                })
                .collect();
            return_info
                .push(format!(
                    "{}: merged table from {} mod{} + game data{}",
                    path.rsplit('/').next().unwrap_or(path),
                    providers.len(),
                    if providers.len() == 1 { "" } else { "s" },
                    if desc.is_empty() { String::new() } else { format!(" ({})", desc.join(", ")) }
                ));
        }
    }

    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for (i, e) in entries.iter_mut().enumerate() {
        e.ident = i as u64;
    }

    let mut c = crate::cpk::Cpk::minimal();
    c.entries = entries;
    let blob = c.build_verified().map_err(|e| format!("the merged mod archive does not verify ({e})"))?;

    let dir = st.mod_dir(name_t);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let cpk_path = dir.join(format!("{}.cpk", safe_name(name_t)));
    std::fs::write(&cpk_path, &blob).map_err(|e| e.to_string())?;
    let src_list = picked
        .iter()
        .map(|m| m.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    // Inherit name-independent metadata from one of the source mods: version,
    // author, description and splash art. The display name itself stays the
    // one typed in the dialog (it has to be unique); the fallback keeps the
    // old auto-generated fields.
    let donor = inherit
        .and_then(|src| picked.iter().find(|p| p.name == src));
    let mut manifest = BTreeMap::new();
    manifest.insert("name".into(), name_t.to_string());
    match donor {
        Some(d) => {
            let version = d
                .manifest
                .get("version")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "1.0".into());
            manifest.insert("version".into(), version);
            manifest.insert(
                "author".into(),
                d.manifest.get("author").cloned().unwrap_or_default(),
            );
            if let Some(c) = d.manifest.get("credits").filter(|c| !c.trim().is_empty()) {
                manifest.insert("credits".into(), c.clone());
            }
            let desc = d
                .manifest
                .get("description")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| format!("Merged from: {src_list}"));
            manifest.insert("description".into(), desc);
            let src_splash = st.mod_dir(&d.name).join("splash.png");
            if src_splash.is_file() {
                std::fs::copy(&src_splash, dir.join("splash.png"))
                    .map_err(|e| format!("could not copy the splash art: {e}"))?;
                manifest.insert("splash".into(), "splash.png".into());
            }
            // screenshots travel with the donor mod as well
            let src_shots = st.mod_dir(&d.name).join("screenshots");
            if let Ok(rd) = std::fs::read_dir(&src_shots) {
                let dst_shots = dir.join("screenshots");
                let _ = std::fs::create_dir_all(&dst_shots);
                let mut names = Vec::new();
                for f in rd.flatten() {
                    let p = f.path();
                    let l = p
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    if p.is_file() && (l == "png" || l == "jpg" || l == "jpeg") {
                        if let (Some(fname), Ok(b)) = (
                            p.file_name().map(|n| n.to_string_lossy().into_owned()),
                            std::fs::read(&p),
                        ) {
                            if std::fs::write(dst_shots.join(&fname), &b).is_ok() {
                                names.push(format!("screenshots/{fname}"));
                            }
                        }
                    }
                }
                if !names.is_empty() {
                    manifest.insert("screenshots".into(), names.join(";"));
                }
            }
        }
        None => {
            manifest.insert("version".into(), "1.0".into());
            manifest.insert("author".into(), String::new());
            manifest.insert(
                "description".into(),
                format!("Merged from: {src_list}"),
            );
        }
    }
    std::fs::write(dir.join("mod.txt"), manifest_txt(&manifest)).map_err(|e| e.to_string())?;
    st.mods.retain(|m| m.name != name_t);
    st.mods.push(Mod {
        name: name_t.to_string(),
        manifest,
        cpk_path,
        enabled: false,
        priority: 0,
        files: Vec::new(),
    });
    if disable_sources {
        for m in st.mods.iter_mut() {
            if picked.iter().any(|p| p.name == m.name) {
                m.enabled = false;
            }
        }
    }
    sync_files_pub(st)?;
    save_state(st)?;
    let n = st
        .mods
        .iter()
        .find(|m| m.name == name_t)
        .map(|m| m.files.len())
        .unwrap_or(0);
    let mut msg = format!(
        "created merged mod '{name_t}' from {src_list} — {n} files, {conflicts_n} conflict(s) resolved; source mods {}",
        if disable_sources { "disabled" } else { "left enabled" }
    );
    if !return_info.is_empty() {
        msg.push_str("; ");
        msg.push_str(&return_info.join("; "));
    }
    Ok(msg)
}
