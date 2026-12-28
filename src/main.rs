//! DBTB Mod Manager — native Windows app (egui window) + CLI subcommands.
//! Mods are managed and merged into data42.cpk on disk (draft → save) using
//! the real Dimps CPK layout (scrambled @UTF tables, LE section sigs).

// The app has an in-app terminal tab; no console window should flash when the
// user double-clicks the exe. The CLI still works when stdout is redirected.
#![windows_subsystem = "windows"]

use dbtb_mod_manager::{aesfile, cpk, gui, hashlab, merge, mods, names, utf::Utf};
use mods::State;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut game_dir: Option<PathBuf> = None;
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--game" => {
                i += 1;
                game_dir = Some(PathBuf::from(args.get(i).expect("--game needs a path")));
            }
            _ => pos.push(args[i].clone()),
        }
        i += 1;
    }

    // no subcommand → native window
    let cmd = pos.first().cloned().unwrap_or_default();
    if cmd.is_empty() {
        if let Err(e) = gui::run_gui(game_dir) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let game_dir = game_dir.unwrap_or_else(|| PathBuf::from("."));
    let mut st = default_state(&game_dir);
    let p = st.state_path();
    if p.exists() {
        st = mods::load_state(&p).unwrap_or(st);
        st.game_dir = game_dir.clone();
    }
    let cmd_args: Vec<String> = pos.iter().skip(1).cloned().collect();

    let r = match cmd.as_str() {
        "list" => cmd_list(&st),
        "browse" => cmd_browse(&st),
        "extract" => cmd_extract(&st, &cmd_args),
        "import" => cmd_import(&mut st, &cmd_args),
        "set" => cmd_set(&mut st, &cmd_args),
        "conflicts" => cmd_conflicts(&st),
        "prio" => cmd_prio(&mut st, &cmd_args),
        "prio-file" => cmd_prio_file(&mut st, &cmd_args),
        "mergemods" => cmd_mergemods(&mut st, &cmd_args),
        "backup" => merge::backup(&st),
        "restore" => merge::restore(&st),
        "toc" => cmd_toc(&st),
        "probe" => cmd_probe(&st),
        "crack" => cmd_crack(&cmd_args),
        "hashlab" => cmd_hashlab(&cmd_args),
        "rescsv" => cmd_rescsv(&st, &cmd_args),
        "addfile" => cmd_addfile(&mut st, &cmd_args),
        "save" => merge::apply(&mut st)
            .and_then(|msg| mods::save_state(&st).map(|_| msg)),
        c => Err(format!(
            "unknown command '{c}'\ncommands: (no command = open the app) | list | browse | extract <name> <out> | \
             import <zip-or-folder> | set <Mod>=on|off ... | conflicts | prio <Mod> [delta] | prio-file <file> <Mod|game> | mergemods <New> <Mod...> | \
             backup | restore | save | toc | probe | rescsv <path|hash> | addfile <Mod> <game-path> <local-file> | \
             crack <hashed> <known-name> [...] | hashlab <name>\n\
             options: --game <dir> (dir containing cpk\\data42.cpk)"
        )),
    };
    match r {
        Ok(msg) => {
            // ignore broken pipes (head/more) instead of panicking
            let _ = std::io::stdout().write_all(format!("{msg}\n").as_bytes());
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn default_state(game_dir: &PathBuf) -> State {
    State {
        game_dir: game_dir.clone(),
        vanilla_size: cpk::VANILLA_DATA42_SIZE,
        backed_up: false,
        encrypt_content: false,
        ..Default::default()
    }
}

fn cmd_list(st: &State) -> Result<String, String> {
    let mut s = String::new();
    let data42 = st.data42();
    let size = std::fs::metadata(&data42).map(|m| m.len()).unwrap_or(0);
    s += &format!(
        "data42: {} ({} bytes, vanilla={} bytes)\nbackup: {}\n",
        data42.display(),
        size,
        st.vanilla_size,
        if st.backed_up { "yes" } else { "no" }
    );
    if st.mods.is_empty() {
        s += "mods: none (import with: import <mod.zip | mod folder>)\n";
    }
    for m in st.mods.iter().filter(|m| m.enabled) {
        s += &format!("  [x] {} (priority {}, {} files)\n", m.name, m.priority, m.files.len());
    }
    for m in st.mods.iter().filter(|m| !m.enabled) {
        s += &format!("  [ ] {} (priority {}, {} files)\n", m.name, m.priority, m.files.len());
    }
    Ok(s)
}

fn cmd_browse(st: &State) -> Result<String, String> {
    let c = cpk::Cpk::load(&st.data42())?;
    let res = names::Resolver::new();
    let mut out = String::new();
    for e in &c.entries {
        let raw = e.key();
        let (name, status) = res.resolve(&raw, e.ident);
        out += &format!("{name}  [{}] ({} bytes)\n", status, e.extract);
    }
    Ok(out)
}

fn cmd_extract(st: &State, args: &[String]) -> Result<String, String> {
    let name = args.first().ok_or("usage: extract <name> <outfile>")?;
    let out = args.get(1).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(name.rsplit('/').next().unwrap_or("entry.bin"))
    });
    let c = cpk::Cpk::load(&st.data42())?;
    let res = names::Resolver::new();
    let e = c
        .entries
        .iter()
        .find(|e| {
            let raw = e.key();
            let (n, _) = res.resolve(&raw, e.ident);
            n == *name || raw == *name
        })
        .ok_or_else(|| format!("entry '{name}' not found"))?;
    let mut data = c.extract(e)?;
    let (dec, was) = aesfile::decrypt_maybe(&data);
    if was {
        data = dec;
    }
    std::fs::write(&out, &data).map_err(|e| e.to_string())?;
    Ok(format!("wrote {} ({} bytes, decrypted={})", out.display(), data.len(), was))
}

fn cmd_import(st: &mut State, args: &[String]) -> Result<String, String> {
    let path = args.first().ok_or("usage: import <mod.zip | mod.cpk | mod.pak | mod folder>")?;
    let p = PathBuf::from(path.trim().trim_matches('"').trim_matches('\''));
    mods::import_path(st, &p)
}

fn cmd_set(st: &mut State, args: &[String]) -> Result<String, String> {
    if args.is_empty() {
        return Err("usage: set <Mod>=on|off ...".into());
    }
    for a in args {
        let (name, val) = a
            .split_once('=')
            .ok_or_else(|| format!("'{a}' is not Mod=on|off"))?;
        let m = st
            .mods
            .iter_mut()
            .find(|m| m.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("no mod named '{name}'"))?;
        m.enabled = matches!(val.to_lowercase().as_str(), "on" | "1" | "true" | "yes");
        let _ = writeln!(std::io::stdout(), "{} -> {}", m.name, if m.enabled { "enabled" } else { "disabled" });
    }
    mods::save_state(st)?;
    Ok("state saved (use 'save' to write into data42.cpk)".into())
}

fn cmd_conflicts(st: &State) -> Result<String, String> {
    let mut mf = std::collections::BTreeMap::new();
    for m in st.mods.iter().filter(|m| m.enabled) {
        mf.insert(m.name.clone(), m.files.clone());
    }
    let conf = mods::conflicts(&mf);
    if conf.is_empty() {
        return Ok("no conflicts among enabled mods".into());
    }
    let mut s = String::new();
    for (k, v) in &conf {
        let w = st.per_file.get(k).map(|s| s.as_str()).unwrap_or("auto (priority)");
        s += &format!("{}: {}  -> winner: {}\n", k, v.join(" vs "), w);
    }
    Ok(s)
}

fn cmd_mergemods(st: &mut State, args: &[String]) -> Result<String, String> {
    let (name, sources) = match args.split_first() {
        Some((n, rest)) if !rest.is_empty() => (n, rest),
        _ => return Err("usage: mergemods <NewName> <Mod1> <Mod2> [...] (conflicts go to the higher-priority mod)".into()),
    };
    let winners = std::collections::BTreeMap::new();
    mods::merge_mods_into(st, name, sources, &winners, true, None)
}

fn cmd_prio(st: &mut State, args: &[String]) -> Result<String, String> {
    let (name, delta) = match (args.first(), args.get(1)) {
        (Some(n), Some(d)) => (n, d.parse::<i64>().map_err(|_| "delta must be an integer")?),
        (Some(n), None) => (n, 1),
        _ => return Err("usage: prio <Mod> [delta] (positive = higher priority)".into()),
    };
    let m = st
        .mods
        .iter_mut()
        .find(|m| m.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("no mod named '{name}'"))?;
    m.priority = (m.priority as i64 + delta).max(0) as u64;
    let _ = writeln!(std::io::stdout(), "{} priority = {}", m.name, m.priority);
    mods::save_state(st)?;
    Ok("state saved".into())
}

fn cmd_prio_file(st: &mut State, args: &[String]) -> Result<String, String> {
    let (file, winner) = match (args.first(), args.get(1)) {
        (Some(f), Some(w)) => (f, w),
        _ => return Err("usage: prio-file <data/.../file.ext> <Mod> (winner for this file)".into()),
    };
    if winner.eq_ignore_ascii_case("auto") || winner.eq_ignore_ascii_case("clear") {
        st.per_file.remove(file);
        let _ = writeln!(std::io::stdout(), "{} -> auto (blanket priority)", file);
    } else if winner.eq_ignore_ascii_case("game") || winner.eq_ignore_ascii_case("vanilla") {
        st.per_file.insert(file.to_string(), mods::VANILLA_PICK.to_string());
        let _ = writeln!(std::io::stdout(), "{file} -> the game's original file (mods ignored)");
    } else {
        if !st.mods.iter().any(|m| m.name.eq_ignore_ascii_case(winner)) {
            return Err(format!("no mod named '{winner}'"));
        }
        st.per_file.insert(file.to_string(), winner.to_string());
        let _ = writeln!(std::io::stdout(), "{} -> winner {}", file, winner);
    }
    mods::save_state(st)?;
    Ok("state saved".into())
}

fn fmt_val(v: &dbtb_mod_manager::utf::Val) -> String {
    match v {
        dbtb_mod_manager::utf::Val::Str(s) => {
            if s.chars().all(|c| c.is_ascii_hexdigit()) && s.len() >= 32 {
                format!("HEX-NAME \"{s}\"")
            } else {
                format!("\"{s}\"")
            }
        }
        dbtb_mod_manager::utf::Val::Int(i) => format!("{i} ({i:#x})"),
        dbtb_mod_manager::utf::Val::Data(d) => format!(
            "{} bytes: {}",
            d.len(),
            d.iter().take(32).map(|b| format!("{b:02X}")).collect::<String>()
        ),
    }
}

/// Dump every TOC column of every entry (raw values included).
fn cmd_toc(st: &State) -> Result<String, String> {
    let buf = std::fs::read(st.data42()).map_err(|e| e.to_string())?;
    dump_cpk(&buf)
}

fn dump_cpk(buf: &[u8]) -> Result<String, String> {
    if buf.len() < 4 || &buf[..4] != b"CPK " {
        return Err("not a CPK (missing 'CPK ' signature)".into());
    }
    let (hdr, hlen, _mode) = Utf::parse_table(buf, 0x10)?;
    let mut out = String::new();
    out += &format!("header table @0x10 ({} bytes), {} columns:\n", hlen, hdr.cols.len());
    for r in &hdr.rows {
        for (k, v) in r {
            out += &format!("  {k} = {}\n", fmt_val(v));
        }
    }
    let row = hdr.rows.first().cloned().unwrap_or_default();
    let toc_off = Utf::get_i(&row, "TocOffset") as usize;
    let itoc_off = Utf::get_i(&row, "ItocOffset") as usize;
    let content_off = Utf::get_i(&row, "ContentOffset") as usize;
    if toc_off == 0 || toc_off + 0x20 > buf.len() {
        out += "no TOC section\n";
        return Ok(out);
    }
    if &buf[toc_off..toc_off + 4] != b"TOC " {
        out += &format!("TOC sig at {toc_off:#x} is NOT 'TOC ' ({:02X?})\n", &buf[toc_off..toc_off + 4]);
        return Ok(out);
    }
    let (toc, tlen, _mode) = Utf::parse_table(buf, toc_off + 0x10)?;
    out += &format!(
        "TOC table @{:#x} ({} bytes), {} entries:\n",
        toc_off + 0x10,
        tlen,
        toc.rows.len()
    );
    for (i, r) in toc.rows.iter().enumerate() {
        out += &format!("[{i}]\n");
        for (k, v) in r {
            out += &format!("  {k} = {}\n", fmt_val(v));
        }
    }
    if itoc_off != 0 && itoc_off + 0x20 <= buf.len() && &buf[itoc_off..itoc_off + 4] == b"ITOC" {
        let (it, ilen, _mode) = Utf::parse_table(buf, itoc_off + 0x10)?;
        out += &format!(
            "ITOC table @{:#x} ({} bytes), {} rows:\n",
            itoc_off + 0x10,
            ilen,
            it.rows.len()
        );
        for r in &it.rows {
            out += &format!("  ID={} TocIndex={}\n", Utf::get_i(r, "ID"), Utf::get_i(r, "TocIndex"));
        }
    }
    out += &format!("content offset: {content_off:#x}\n");
    Ok(out)
}

/// Diagnostics when something refuses to parse: prints the raw header area
/// and every parse attempt's exact error.
fn cmd_probe(st: &State) -> Result<String, String> {
    let buf = std::fs::read(st.data42()).map_err(|e| e.to_string())?;
    let mut out = String::new();
    out += &format!("file size: {} bytes\n", buf.len());
    out += "first 0x30 bytes:\n";
    for i in 0..0x30.min(buf.len()) / 16 {
        let s = i * 16;
        out += &format!(
            "  {s:04x}: {}\n",
            buf[s..s + 16].iter().map(|b| format!("{b:02X}")).collect::<String>()
        );
    }
    match Utf::parse_table(&buf, 0x10) {
        Ok((hdr, hlen, hmode)) => {
            out += &format!(
                "header @0x10: OK ({} bytes, {} cols, scramble: {:?})\n",
                hlen, hdr.cols.len(), hmode
            );
            let row = hdr.rows.first().cloned().unwrap_or_default();
            for (k, v) in &row {
                out += &format!("  {k} = {}\n", fmt_val(v));
            }
            let toc_off = Utf::get_i(&row, "TocOffset") as usize;
            match Utf::parse_table(&buf, toc_off + 0x10) {
                Ok((toc, tlen, tmode)) => {
                    out += &format!(
                        "TOC @{toc_off:#x}: OK ({} bytes, {} entries, scramble: {:?})\n",
                        tlen, toc.rows.len(), tmode
                    );
                    for (i, r) in toc.rows.iter().take(10).enumerate() {
                        out += &format!(
                            "  [{i}] FileName={} FileSize={} ExtractSize={} FileOffset={} ID={}\n",
                            fmt_val(&Utf::get(r, "FileName")),
                            Utf::get_i(r, "FileSize"),
                            Utf::get_i(r, "ExtractSize"),
                            Utf::get_i(r, "FileOffset"),
                            Utf::get_i(r, "ID"),
                        );
                    }
                }
                Err(e) => out += &format!("TOC @{toc_off:#x}: parse FAILED: {e}\n"),
            }
            out += "parse: SUCCESS — the app can read this CPK\n";
        }
        Err(e) => {
            out += &format!("header @0x10: parse FAILED: {e}\n");
            out += "send this whole probe output back for analysis\n";
        }
    }
    Ok(out)
}

/// Identify the hash scheme from (hashed, known) pairs.
fn cmd_crack(args: &[String]) -> Result<String, String> {
    if args.len() < 2 || args.len() % 2 != 0 {
        return Err("usage: crack <hashed-name-hex> <known-real-name> [more pairs...]".into());
    }
    let mut out = String::new();
    let mut hits = 0;
    for pair in args.chunks(2) {
        let hashed = &pair[0];
        let known = &pair[1];
        match hashlab::crack(hashed, known) {
            Some(h) => {
                hits += 1;
                let short = format!(
                    "{}{}",
                    &hashed[..hashed.len().min(24)],
                    if hashed.len() > 24 { "…" } else { "" }
                );
                out += &format!(
                    "MATCH  {known} -> {short}\n  scheme={} encoding={} kind={} (variant: {})\n",
                    h.scheme, h.encoding, h.kind, h.value
                );
            }
            None => {
                out += &format!("no match for {} (known: {known})\n", &hashed[..hashed.len().min(24)]);
            }
        }
    }
    if hits > 0 {
        out += "\nSend this output back — the scheme gets locked into the resolver.\n";
    } else {
        out += "\nNo candidate scheme matched. Send the pairs (and, if possible, `toc` output) to continue.\n";
    }
    Ok(out)
}

/// Print every candidate hash of one name.
/// `rescsv <path|hash>` — dump an archive entry that is a ResCSV table with
/// its text cells decrypted.
fn cmd_rescsv(st: &State, args: &[String]) -> Result<String, String> {
    let key = args.first().ok_or("usage: rescsv <game-path|hash>")?;
    let stored = if key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
        key.to_ascii_uppercase()
    } else {
        names::hash_path(key)
    };
    let c = cpk::Cpk::load(&st.data42())?;
    let e = c
        .entries
        .iter()
        .find(|e| e.name == stored)
        .ok_or_else(|| format!("{stored} is not in data42.cpk"))?;
    let raw = c.extract(e)?;
    let t = dbtb_mod_manager::rescsv::Table::parse(&raw)?;
    let mut out = format!(
        "{} = {} — {} rows × {} columns\n",
        key,
        stored,
        t.rows.len(),
        t.columns
    );
    for (ri, row) in t.rows.iter().enumerate().take(400) {
        let parts: Vec<String> = row
            .cells
            .iter()
            .map(|c| match c {
                dbtb_mod_manager::rescsv::Cell::Text(s) => format!("{s:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        out += &format!("row {ri}: {}\n", parts.join(" | "));
    }
    Ok(out)
}

/// `addfile <Mod> <game-path> <local-file>` — add (or replace) a file in a
/// mod by GAME PATH; the stored name comes from the confirmed algorithm, so
/// brand-new textures/models land where the game looks for them.
fn cmd_addfile(st: &mut State, args: &[String]) -> Result<String, String> {
    let (mname, gpath, local) = match (args.get(0), args.get(1), args.get(2)) {
        (Some(a), Some(b), Some(c)) => (a, b, c),
        _ => return Err("usage: addfile <Mod> <game-path> <local-file>".into()),
    };
    let bytes = std::fs::read(local).map_err(|e| format!("{}: {e}", local))?;
    mods::add_game_file(st, mname, gpath, bytes)?;
    Ok(format!(
        "added {} to {mname} (stored as {})",
        gpath,
        names::hash_path(gpath)
    ))
}

fn cmd_hashlab(args: &[String]) -> Result<String, String> {
    let name = args.first().ok_or("usage: hashlab <name>")?;
    let mut out = format!(
        "CONFIRMED\tfull32\t{}\n",
        names::hash_path(name)
    );
    for (scheme, enc, line) in hashlab::hash_all(name) {
        out += &format!("{scheme}\t{enc}\t{line}\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_val_flags_hex_names() {
        let v = dbtb_mod_manager::utf::Val::Str("AF416E9764FE0911D43BC1A008294C51E0C06DD2231D9EF64CD3985DAEA27B22".into());
        assert!(fmt_val(&v).contains("HEX-NAME"));
        let v2 = dbtb_mod_manager::utf::Val::Str("data/emotes/idle.bac".into());
        assert!(!fmt_val(&v2).contains("HEX-NAME"));
    }
}
