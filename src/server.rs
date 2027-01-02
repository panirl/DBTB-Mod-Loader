//! Local manager UI server: static embedded page + JSON/form API.
//! No framework — std TcpListener, one thread per connection, form-encoded
//! POST bodies, hand-rolled JSON output (kept dependency-free).

use crate::merge;
use crate::mods::{jstr, Mod, State};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

pub fn serve(game_dir: PathBuf, port: u16) -> Result<(), String> {
    let addr = format!("127.0.0.1:{}", port);
    let listener = TcpListener::bind(&addr).map_err(|e| e.to_string())?;
    eprintln!("manager UI: http://{addr}  (Ctrl+C to stop)");
    for stream in listener.incoming() {
        if let Ok(s) = stream {
            let gd = game_dir.clone();
            std::thread::spawn(move || {
                let _ = handle(s, &gd);
            });
        }
    }
    Ok(())
}

fn load_state(game_dir: &PathBuf) -> State {
    let mut st = State { game_dir: game_dir.clone(), ..Default::default() };
    st.vanilla_size = crate::cpk::VANILLA_DATA42_SIZE;
    st.encrypt_content = true;
    let p = st.state_path();
    if p.exists() {
        if let Ok(loaded) = crate::mods::load_state(&p) {
            st = loaded;
        }
    }
    st
}

fn handle(mut s: TcpStream, game_dir: &PathBuf) -> Result<(), String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 65536];
    let mut hdr_end: Option<usize> = None;
    loop {
        let n = s.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("empty request".into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if hdr_end.is_none() {
            hdr_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
        }
        // stop when headers are in and (content-length framed) body complete
        if let Some(h) = hdr_end {
            let head = &buf[..h];
            let cl = String::from_utf8_lossy(head)
                .split("\r\n")
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                })
                .flatten()
                .unwrap_or(0);
            if buf.len() >= h + 4 + cl {
                break;
            }
        } else if buf.len() > 1 << 20 {
            return Err("headers too large".into());
        }
    }
    let h = hdr_end.unwrap();
    let head = String::from_utf8_lossy(&buf[..h]).into_owned();
    let body_bytes = buf[h + 4..].to_vec();
    let line = head.split("\r\n").next().unwrap_or("");
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path_q = parts.next().unwrap_or("/").to_string();
    let (path, query) = match path_q.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (path_q, String::new()),
    };
    let body = String::from_utf8_lossy(&body_bytes).into_owned();

    let st = load_state(game_dir);
    let (code, ctype, body) = match (method.as_str(), path.as_str()) {
        ("GET", "/") => (200, "text/html; charset=utf-8", crate::ui::INDEX.to_string()),
        ("GET", "/api/state") => (200, "application/json", state_json(&st)),
        ("GET", "/api/browse") => match api_browse(&st) {
            Ok(j) => (200, "application/json", j),
            Err(e) => err_json(e),
        },
        ("POST", "/api/import") => match api_import(&st, &body_bytes) {
            Ok(m) => (200, "application/json", format!("{{\"ok\":true,\"mod\":{}}}", jstr(&m))),
            Err(e) => err_json(e),
        },
        ("POST", "/api/set") => match api_set(&st, &body) {
            Ok(m) => (200, "application/json", format!("{{\"ok\":true,\"msg\":{}}}", jstr(&m))),
            Err(e) => err_json(e),
        },
        ("POST", "/api/priority") => match api_priority(&st, &body) {
            Ok(m) => (200, "application/json", format!("{{\"ok\":true,\"msg\":{}}}", jstr(&m))),
            Err(e) => err_json(e),
        },
        ("POST", "/api/save") => match api_save(&st, game_dir) {
            Ok(m) => (200, "application/json", format!("{{\"ok\":true,\"msg\":{}}}", jstr(&m))),
            Err(e) => err_json(e),
        },
        ("POST", "/api/backup") => match merge::backup(&st) {
            Ok(m) => {
                let mut st2 = st;
                st2.backed_up = true;
                let _ = crate::mods::save_state(&st2);
                (200, "application/json", format!("{{\"ok\":true,\"msg\":{}}}", jstr(&m)))
            }
            Err(e) => err_json(e),
        },
        ("POST", "/api/restore") => match merge::restore(&st) {
            Ok(m) => (200, "application/json", format!("{{\"ok\":true,\"msg\":{}}}", jstr(&m))),
            Err(e) => err_json(e),
        },
        ("GET", "/api/entry") => match api_entry(&st, &query) {
            Ok((ct, data)) => {
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n",
                    data.len()
                );
                s.write_all(&data).map_err(|e| e.to_string())?;
                return Ok(());
            }
            Err(e) => err_json(e),
        },
        _ => (404, "application/json", "{\"ok\":false,\"error\":\"no route\"}".into()),
    };
    write!(
        s,
        "HTTP/1.1 {code} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .map_err(|e| e.to_string())
}

fn err_json(e: String) -> (u16, &'static str, String) {
    (400, "application/json", format!("{{\"ok\":false,\"error\":{}}}", jstr(&e)))
}

fn form_get<'a>(body: &'a str, key: &str) -> Option<String> {
    for pair in body.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(urldecode(v));
        }
    }
    None
}

fn urldecode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hx = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hx, 16).unwrap_or(b'?'));
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ------------------------------------------------------------- API handlers
fn state_json(st: &State) -> String {
    let data42 = st.data42();
    let size = std::fs::metadata(&data42).map(|m| m.len()).unwrap_or(0);
    let mut s = String::from("{\"data42\":");
    s += &format!(
        "{{\"path\":{},\"size\":{},\"vanilla_size\":{},\"locked\":{},\"exists\":{}}},",
        jstr(&data42.to_string_lossy()),
        size,
        st.vanilla_size,
        merge::game_locked(&data42),
        data42.exists()
    );
    s += &format!("\"backed_up\":{},\"encrypt_content\":{},", st.backed_up, st.encrypt_content);
    s += "\"mods\":[";
    for (i, m) in st.mods.iter().enumerate() {
        if i > 0 {
            s += ",";
        }
        s += &format!(
            "{{\"name\":{},\"enabled\":{},\"priority\":{},\"cpk\":{},\"manifest\":{{",
            jstr(&m.name),
            m.enabled,
            m.priority,
            jstr(&m.cpk_path.to_string_lossy())
        );
        for (n, (k, v)) in m.manifest.iter().enumerate() {
            if n > 0 {
                s += ",";
            }
            s += &format!("{}:{}", jstr(k), jstr(v));
        }
        s += "},\"files\":[";
        for (n, f) in m.files.iter().enumerate() {
            if n > 0 {
                s += ",";
            }
            s += &jstr(f);
        }
        s += "]}";
    }
    s += "],";
    // conflicts among enabled mods
    let mut mf = std::collections::BTreeMap::new();
    for m in st.mods.iter().filter(|m| m.enabled) {
        mf.insert(m.name.clone(), m.files.clone());
    }
    let conf = crate::mods::conflicts(&mf);
    s += "\"conflicts\":{";
    for (n, (k, v)) in conf.iter().enumerate() {
        if n > 0 {
            s += ",";
        }
        s += &format!("{}:[{}]", jstr(k), v.iter().map(|m| jstr(m)).collect::<Vec<_>>().join(","));
    }
    s += "},";
    s += "\"per_file\":{";
    for (n, (k, v)) in st.per_file.iter().enumerate() {
        if n > 0 {
            s += ",";
        }
        s += &format!("{}:{}", jstr(k), jstr(v));
    }
    s += "},";
    // draft preview
    let draft = if data42.exists() {
        match crate::cpk::Cpk::load(&data42) {
            Ok(base) => {
                let p = merge::plan(&base, st);
                format!(
                    "{{\"entries\":{},\"added\":{},\"replaced\":{},\"removed\":{},\"warnings\":[{}]}}",
                    p.entries.len(),
                    p.added,
                    p.replaced,
                    p.removed,
                    p.warnings.iter().map(|w| jstr(w)).collect::<Vec<_>>().join(",")
                )
            }
            Err(_) => "{\"entries\":0,\"added\":0,\"replaced\":0,\"removed\":0,\"warnings\":[]}".into(),
        }
    } else {
        "{\"entries\":0,\"added\":0,\"replaced\":0,\"removed\":0,\"warnings\":[]}".into()
    };
    s += &format!("\"draft\":{}}}", draft);
    s
}

fn api_import(st: &State, body: &[u8]) -> Result<String, String> {
    // body is raw zip bytes (sent with ?name= in the query-less path; the
    // UI posts the file bytes with a name form field prefix stripped)
    // Accept either raw bytes or a "name=...\n<bytes>" envelope.
    let raw: &[u8] = if body.starts_with(b"name=") {
        let pos = body.windows(2).position(|w| w == b"\n\n").ok_or("bad envelope")?;
        &body[pos + 2..]
    } else {
        body
    };
    let entries = crate::ziprd::read_zip(raw)?;
    let entries = crate::ziprd::strip_top_folder(entries);
    let (txt, cpk, stem) = crate::ziprd::pick_mod_members(&entries)?;
    let manifest = crate::mods::parse_manifest(&txt);
    let name = manifest
        .get("name")
        .cloned()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| stem.clone());
    let dir = st.mod_dir(&name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("mod.txt"), &txt).map_err(|e| e.to_string())?;
    let cpk_path = dir.join(format!("{}.cpk", crate::mods::safe_name(&stem)));
    std::fs::write(&cpk_path, &cpk).map_err(|e| e.to_string())?;
    let mut st2 = st.clone();
    let cpkc = crate::cpk::Cpk::load(&cpk_path)?;
    let res = crate::names::Resolver::new();
    st2.mods.retain(|m| m.name != name);
    st2.mods.push(Mod {
        name: name.clone(),
        manifest,
        cpk_path: cpk_path.clone(),
        enabled: false,
        priority: 0,
        files: crate::mods::mod_files(&cpkc, &res),
    });
    crate::mods::save_state(&st2)?;
    Ok(name)
}

fn api_set(st: &State, body: &str) -> Result<String, String> {
    let mut st2 = st.clone();
    let mut changed = 0;
    for pair in body.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let name = urldecode(k);
        if name.is_empty() {
            continue;
        }
        if let Some(m) = st2.mods.iter_mut().find(|m| m.name == name) {
            m.enabled = v == "on" || v == "1" || v == "true";
            changed += 1;
        }
    }
    if changed == 0 {
        return Err("no matching mod names".into());
    }
    crate::mods::save_state(&st2)?;
    Ok(format!("updated {changed} mod(s)"))
}

fn api_priority(st: &State, body: &str) -> Result<String, String> {
    let mut st2 = st.clone();
    match form_get(body, "mode").as_deref() {
        Some("file") => {
            let file = form_get(body, "file").ok_or("missing file")?;
            let winner = form_get(body, "winner").ok_or("missing winner")?;
            st2.per_file.insert(file, winner);
        }
        Some("blanket") | None => {
            let mod_name = form_get(body, "mod").ok_or("missing mod")?;
            let delta = form_get(body, "delta")
                .and_then(|d| d.parse::<i64>().ok())
                .unwrap_or(1);
            let m = st2
                .mods
                .iter_mut()
                .find(|m| m.name == mod_name)
                .ok_or("no such mod")?;
            m.priority = (m.priority as i64 + delta).max(0) as u64;
        }
        Some(other) => return Err(format!("unknown mode {other}")),
    }
    crate::mods::save_state(&st2)?;
    Ok("priority updated".into())
}

fn api_save(st: &State, game_dir: &PathBuf) -> Result<String, String> {
    // reload state from disk to be safe across concurrent UI edits
    let mut st2 = load_state(game_dir);
    let _ = st;
    let msg = merge::apply(&mut st2)?;
    crate::mods::save_state(&st2)?;
    Ok(msg)
}

fn api_browse(st: &State) -> Result<String, String> {
    let data42 = st.data42();
    let cpk = crate::cpk::Cpk::load(&data42)?;
    let res = crate::names::Resolver::new();
    let mut s = String::from("{\"ok\":true,\"entries\":[");
    for (i, e) in cpk.entries.iter().enumerate() {
        if i > 0 {
            s += ",";
        }
        let raw = e.key();
        let (name, status) = res.resolve(&raw, e.ident);
        s += &format!(
            "{{\"raw\":{},\"name\":{},\"status\":{},\"size\":{}}}",
            jstr(&raw),
            jstr(&name),
            jstr(status),
            e.extract
        );
    }
    s += "]}";
    Ok(s)
}

fn api_entry(st: &State, query: &str) -> Result<(String, Vec<u8>), String> {
    let name = urldecode(query.strip_prefix("name=").unwrap_or(""));
    let data42 = st.data42();
    let cpk = crate::cpk::Cpk::load(&data42)?;
    let e = cpk
        .entries
        .iter()
        .find(|e| e.key() == name)
        .ok_or_else(|| format!("entry {name} not found"))?;
    let mut data = cpk.extract(e);
    let (dec, was) = crate::aesfile::decrypt_maybe(&data);
    if was {
        data = dec;
    }
    let ct = match e.name.rsplit('.').next().unwrap_or("") {
        "txt" | "csv" | "json" | "xml" | "emd" => "text/plain; charset=utf-8",
        "png" => "image/png",
        "dds" => "image/vnd-ms.dds",
        "ogg" => "audio/ogg",
        _ => "application/octet-stream",
    };
    Ok((ct.to_string(), data))
}
