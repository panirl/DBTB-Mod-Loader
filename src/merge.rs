//! Draft/apply pipeline: plan the merged entry list from enabled mods with
//! blanket + per-file priorities, backup, game-closed check, atomic save.

use crate::cpk::{Cpk, Entry};
use crate::mods::{Mod, State};
use std::collections::BTreeMap;

pub struct Plan {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
    pub added: usize,
    pub replaced: usize,
    pub removed: usize,
}

/// Mirror of ref_cpk.plan_merge (same ordering rules, cross-checked by the
/// shared merged.cpk fixture).
pub fn plan(base: &Cpk, st: &State) -> Plan {
    let resolver = crate::names::Resolver::new();
    let mut order: Vec<&Mod> = st
        .mods
        .iter()
        .filter(|m| m.enabled)
        .collect();
    order.sort_by(|a, b| (a.priority, &a.name).cmp(&(b.priority, &b.name)));

    let mut mods_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in &order {
        mods_files.insert(m.name.clone(), m.files.clone());
    }
    let confs = crate::mods::conflicts(&mods_files);

    let mut winner: BTreeMap<String, String> = BTreeMap::new();
    let mut warnings = Vec::new();
    for m in &order {
        for f in &m.files {
            let w = st.per_file.get(f).cloned().unwrap_or_else(|| m.name.clone());
            if let Some(prev) = winner.get(f) {
                if *prev != w {
                    let tag = if confs.contains_key(f) { "conflict" } else { "override" };
                    warnings.push(format!("{tag} {f}: {prev} overridden by {w}"));
                }
            }
            winner.insert(f.clone(), w);
        }
    }

    // removals: entries owned by mods that are now disabled
    let mut removed = 0usize;
    let mut out: Vec<Entry> = Vec::new();
    for e in &base.entries {
        let key = resolved_key(e, &resolver);
        let src = st.sources.get(&key).cloned().or_else(|| e.source.clone());
        if let Some(src) = src {
            let src_enabled = st.mods.iter().any(|m| m.name == src && m.enabled);
            let still_won = winner.get(&key).map(|w| w == &src).unwrap_or(false);
            let keep_game = st.per_file.get(&key) == Some(&crate::mods::VANILLA_PICK.to_string());
            if !src_enabled && !still_won && !keep_game {
                removed += 1;
                continue;
            }
        }
        match winner.get(&key) {
            Some(w) if w != crate::mods::VANILLA_PICK => {
                continue; // replaced by a mod (counted below)
            }
            // VANILLA_PICK (or absent): the game's original file stays
            _ => out.push(e.clone()),
        }
    }

    // additions/replacements from mods, in priority order
    let mut added = 0usize;
    let mut replaced = 0usize;
    let mut vanilla_warned: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut cpk_cache: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for m in &order {
        let entries = cpk_cache
            .entry(m.name.clone())
            .or_insert_with(|| match Cpk::load(&m.cpk_path) {
                Ok(c) => c.entries,
                Err(e) => {
                    warnings.push(format!("mod {} unreadable: {e}", m.name));
                    Vec::new()
                }
            });
        for raw_entry in entries.iter() {
            let raw_key = raw_entry.key();
            let (resolved, _st) = resolver.resolve(&raw_key, raw_entry.ident);
            let rkey = if raw_entry.dir.is_empty() {
                resolved.clone()
            } else {
                let (d, n) = split_key(&resolved);
                format!("{}/{}", d, n)
            };
            match winner.get(&rkey) {
                Some(w) if *w == m.name => {}
                Some(w) if w == crate::mods::VANILLA_PICK => {
                    if vanilla_warned.insert(rkey.clone()) {
                        warnings.push(format!(
                            "per-file choice: {rkey} keeps the game's original file"
                        ));
                    }
                    continue;
                }
                _ => continue, // lost priority
            }
            let mut e = raw_entry.clone();
            // offsets/claims from the mod's own CPK are meaningless inside
            // data42 — the canonical build re-places these entries
            e.file_offset_orig = None;
            e.file_size_orig = None;
            if !raw_entry.dir.is_empty() {
                let (d, n) = split_key(&resolved);
                e.dir = d;
                e.name = n;
            }
            if !base
                .entries
                .iter()
                .any(|b| resolved_key(b, &resolver) == rkey)
                && !out.iter().any(|o| resolved_key(o, &resolver) == rkey)
            {
                added += 1;
            } else {
                replaced += 1;
            }
            e.source = Some(m.name.clone());
            out.retain(|o| resolved_key(o, &resolver) != rkey);
            out.push(e);
        }
    }
    Plan { entries: out, warnings, added, replaced, removed }
}

/// The canonical key of a CPK entry: its RESOLVED name (DB hit for hashed
/// names, passthrough for plain paths) — the same form `mod_files()` keys
/// mods by, so vanilla entries and mod files always compare equal.
fn resolved_key(e: &crate::cpk::Entry, resolver: &crate::names::Resolver) -> String {
    let (k, _) = resolver.resolve(&e.key(), e.ident);
    k
}

fn split_key(key: &str) -> (String, String) {
    match key.rsplit_once('/') {
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => (String::new(), key.to_string()),
    }
}

/// The game holds data42 open while running; on Windows renaming a locked
/// file fails with a sharing violation, which is exactly our check.
pub fn game_locked(data42: &std::path::Path) -> bool {
    if !data42.exists() {
        return false;
    }
    let tmp = data42.with_extension("locktest");
    match std::fs::rename(data42, &tmp) {
        Ok(_) => {
            let _ = std::fs::rename(&tmp, data42);
            false
        }
        Err(_) => true,
    }
}

pub fn backup(st: &State) -> Result<String, String> {
    let src = st.data42();
    if !src.exists() {
        return Err(format!("data42.cpk not found at {}", src.display()));
    }
    let dst = st.backup_path();
    if dst.exists() {
        return Ok(format!("backup already exists: {}", dst.display()));
    }
    std::fs::create_dir_all(dst.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
    Ok(format!("backup written: {}", dst.display()))
}

pub fn restore(st: &State) -> Result<String, String> {
    let src = st.backup_path();
    if !src.exists() {
        return Err("no backup found".into());
    }
    if game_locked(&st.data42()) {
        return Err("game appears to be running (data42.cpk is locked)".into());
    }
    let dst = st.data42();
    let tmp = dst.with_extension("restoretmp");
    std::fs::copy(&src, &tmp).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
    Ok("vanilla data42.cpk restored".into())
}

/// Apply the draft: build the merged CPK with the CRI-canonical layout
/// (identical structure to what CpkMaker/YACpkTool produce — verified
/// structurally against data43.cpk), write atomically, update state sources.
pub fn apply(st: &mut State) -> Result<String, String> {
    let data42 = st.data42();
    if !data42.exists() {
        return Err(format!("data42.cpk not found at {}", data42.display()));
    }
    if game_locked(&data42) {
        return Err("game must be closed before saving changes".into());
    }
    if !st.backed_up {
        backup(st)?;
        st.backed_up = true;
    }
    let raw = std::fs::read(&data42).map_err(|e| e.to_string())?;
    let mut base = Cpk::parse(&raw)?;
    // "keep the game's file" choices: swap the vanilla entry back in from the
    // backup (a previous merge may have replaced it), or drop mod-added files
    let game_picks: Vec<String> = st
        .per_file
        .iter()
        .filter(|(_, w)| w.as_str() == crate::mods::VANILLA_PICK)
        .map(|(k, _)| k.clone())
        .collect();
    if !game_picks.is_empty() && st.backup_path().exists() {
        let vraw = std::fs::read(st.backup_path()).map_err(|e| e.to_string())?;
        let vbase = Cpk::parse(&vraw)?;
        let resolver = crate::names::Resolver::new();
        for k in &game_picks {
            match vbase
                .entries
                .iter()
                .find(|e| &resolved_key(e, &resolver) == k)
            {
                Some(ve) => {
                    base.entries.retain(|e| resolved_key(e, &resolver) != *k);
                    base.entries.push(ve.clone());
                }
                None => {
                    // not a vanilla file: ignoring all mods means removing it
                    base.entries.retain(|e| resolved_key(e, &resolver) != *k);
                }
            }
        }
    }
    let plan = plan(&base, st);
    // keep-game picks force a rebuild even when nothing else changed: the
    // swapped-in vanilla content must actually reach the file
    let changed = plan.added + plan.replaced + plan.removed > 0 || !game_picks.is_empty();
    if !changed {
        let mut msg = format!(
            "no mod changes to apply — data42 left untouched ({} entries)",
            base.entries.len()
        );
        if !plan.warnings.is_empty() {
            msg += &format!("\nwarnings:\n  {}", plan.warnings.join("\n  "));
        }
        return Ok(msg);
    }

    // canonical rebuild: every entry is written with its true size; a
    // truncated vanilla entry contributes its readable bytes (the game never
    // could read the missing tail anyway)
    let mut merged = Cpk::default_like(&base);
    for e in plan.entries.iter() {
        let mut e = e.clone();
        if e.unreadable {
            e.unreadable = false;
            e.extract = e.payload.len() as u64;
        }
        merged.entries.push(e);
    }
    let blob = merged.build();

    let tmp = data42.with_extension("newcpk");
    std::fs::write(&tmp, &blob).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &data42).map_err(|e| e.to_string())?;

    // persist ownership (under resolved keys, like everywhere else)
    let resolver = crate::names::Resolver::new();
    for e in &plan.entries {
        let k = resolved_key(e, &resolver);
        if let Some(src) = &e.source {
            st.sources.insert(k, src.clone());
        } else {
            st.sources.remove(&k);
        }
    }
    let unreadable_fixed = plan.entries.iter().filter(|e| e.unreadable).count();
    let mut msg = format!(
        "saved (CRI-canonical rebuild): {} entries ({} added, {} replaced, {} removed), data42 is now {} bytes",
        plan.entries.len(),
        plan.added,
        plan.replaced,
        plan.removed,
        blob.len()
    );
    if unreadable_fixed > 0 {
        msg += &format!(
            "\nnote: {unreadable_fixed} truncated vanilla entr{} rebuilt with the bytes actually present on disk",
            if unreadable_fixed == 1 { "y" } else { "ies" }
        );
    }
    if !plan.warnings.is_empty() {
        msg += &format!("\nwarnings:\n  {}", plan.warnings.join("\n  "));
    }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utf::Utf;
    use crate::mods::{parse_manifest, Mod};

    fn fx(p: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/"))
            .join(p)
    }

    fn fixture_mods() -> (State, Cpk) {
        let base = Cpk::load(&fx("base.cpk")).unwrap();
        let mut st = State::default();
        let ma = Mod {
            name: "ModA".into(),
            manifest: parse_manifest(&std::fs::read_to_string(fx("modA.txt")).unwrap()),
            cpk_path: fx("modA.cpk"),
            enabled: true,
            files: vec![
                "data/emotes/idle.bac".into(),
                "data/emotes/new.txt".into(),
            ],
            ..Default::default()
        };
        let mb = Mod {
            name: "ModB".into(),
            manifest: Default::default(),
            cpk_path: fx("modB.cpk"),
            enabled: true,
            priority: 5,
            files: vec![
                "data/emotes/idle.bac".into(),
                "data/shaders/char.emb".into(),
            ],
            ..Default::default()
        };
        st.mods = vec![ma, mb];
        (st, base)
    }

    #[test]
    fn plan_and_build_matches_fixture_entries() {
        // The build() output is now the CRI-canonical schema (44-col header,
        // 7-col TOC), which intentionally differs byte-wise from the old
        // merged.cpk fixture — assert structural parity instead: same entry
        // set, same payloads, CRI schema shape.
        let (st, base) = fixture_mods();
        let p = plan(&base, &st);
        let mut merged = Cpk::default_like(&base);
        merged.entries = p.entries;
        let blob = merged.build();
        let c = Cpk::parse(&blob).unwrap();
        let expected = Cpk::load(&fx("merged.cpk")).unwrap();
        assert_eq!(c.entries.len(), expected.entries.len());
        let by_key = |c: &Cpk| -> std::collections::BTreeMap<String, Vec<u8>> {
            c.entries
                .iter()
                .map(|e| (e.key(), e.payload.clone()))
                .collect()
        };
        assert_eq!(by_key(&c), by_key(&expected), "entry set/payloads differ");
        // the proven cpk_patch.py layout: the base's own header schema is
        // preserved (values updated in place), the TOC sits at 0x800 and the
        // content follows the index, 0x800-aligned
        assert_eq!(c.hdr.cols.len(), 8, "the base's own header schema survives");
        let row = &c.hdr.rows[0];
        assert_eq!(Utf::get_i(row, "TocOffset"), 0x800);
        assert_eq!(Utf::get_i(row, "Files"), c.entries.len() as u64);
        let content_off = Utf::get_i(row, "ContentOffset") as usize;
        assert!(content_off >= 0x800, "content after the index");
        assert_eq!(
            Utf::get_i(row, "EnabledPackedSize"),
            Utf::get_i(row, "EnabledDataSize"),
            "2 × Σ FileSize in both sums"
        );
    }

    #[test]
    fn priority_and_overrides() {
        let (st, base) = fixture_mods();
        let p = plan(&base, &st);
        let key_of = |e: &Entry| e.key();
        let idle = p.entries.iter().find(|e| key_of(e) == "data/emotes/idle.bac").unwrap();
        assert_eq!(idle.payload, b"MODB-idle", "blanket priority: ModB wins");
        let shader = p.entries.iter().find(|e| key_of(e) == "data/shaders/char.emb").unwrap();
        assert_eq!(shader.payload, b"MODB-shader");

        let (mut st2, base2) = fixture_mods();
        st2.per_file.insert("data/emotes/idle.bac".into(), "ModA".into());
        let p2 = plan(&base2, &st2);
        let idle2 = p2.entries.iter().find(|e| key_of(e) == "data/emotes/idle.bac").unwrap();
        assert_eq!(idle2.payload, b"MODA-idle", "per-file override beats blanket");

        let (mut st3, base3) = fixture_mods();
        for m in &mut st3.mods {
            m.enabled = false;
        }
        let p3 = plan(&base3, &st3);
        assert_eq!(p3.entries.len(), base3.entries.len());
        assert!(p3.entries.iter().all(|e| !e.name.contains("MOD")));
    }
}
