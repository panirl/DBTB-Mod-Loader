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
///
/// The credits file (`data/Common/UI/Movie/credit.usm`) is protected: it is
/// the one file the vanilla data42.cpk carries, and it stays in the archive
/// no matter which mods are installed, enabled or disabled — mod files are
/// appended next to it, never replace it, and disabling every mod can never
/// delete it.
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
    let mut credits_warned: std::collections::HashSet<String> = std::collections::HashSet::new();
    for m in &order {
        for f in &m.files {
            // the credits file is never claimed by a mod — the game's own
            // copy always stays in place
            if f == crate::cpk::CREDITS_PATH {
                if credits_warned.insert(m.name.clone()) {
                    warnings.push(format!(
                        "mod {} ships a credits file — the game's credits file is always kept",
                        m.name
                    ));
                }
                continue;
            }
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
        // the credits file is always kept — it is the vanilla archive's own
        // file and can never end up owned by a mod
        if crate::cpk::is_credits_entry(e) {
            out.push(e.clone());
            continue;
        }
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
            // the credits file is never taken from a mod: the vanilla entry
            // stays and the mod's copy is dropped with a warning
            if rkey == crate::cpk::CREDITS_PATH {
                if credits_warned.insert(m.name.clone()) {
                    warnings.push(format!(
                        "mod {} ships a credits file — the game's credits file is always kept",
                        m.name
                    ));
                }
                continue;
            }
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

    // Character-unit tables (CharaPartsList / CharaPartsMaterialPresetList /
    // CharaPresetList): when several enabled mods touch the same one, the
    // entries are MERGED into one file instead of the winner taking the whole
    // table — the only way every mod's characters keep their model and
    // textures at the same time.
    merge_unit_tables(&mut out, st, &order, &cpk_cache, &resolver, &mut warnings);

    Plan { entries: out, warnings, added, replaced, removed }
}

/// The unit-table merge pass: for every mergeable path at least one enabled
/// mod provides, build the combined file from the game's own table plus every
/// provider (ascending priority) and patch the winning entry's payload.
fn merge_unit_tables(
    out: &mut Vec<Entry>,
    st: &State,
    order: &[&Mod],
    cpk_cache: &BTreeMap<String, Vec<Entry>>,
    resolver: &crate::names::Resolver,
    warnings: &mut Vec<String>,
) {
    for path in crate::unitdata::UNIT_PATHS {
        // per-file choice "__game__" means: keep the game's own file, no mods
        if st.per_file.get(path).map(|s| s.as_str()) == Some(crate::mods::VANILLA_PICK) {
            continue;
        }
        // collect providers (mod, entry) in ascending priority
        let mut providers: Vec<(&Mod, &Entry)> = Vec::new();
        for m in order {
            if let Some(entries) = cpk_cache.get(&m.name) {
                for e in entries {
                    if resolved_key(e, resolver) == path {
                        providers.push((m, e));
                    }
                }
            }
        }
        if providers.is_empty() {
            continue;
        }
        // decode each provider's table (mod packages may store it compressed)
        let mut decoded: Vec<(String, Vec<u8>)> = Vec::new();
        for (m, e) in &providers {
            let bytes = if e.compressed {
                match crate::layla::decompress(&e.payload) {
                    Ok(b) => b,
                    Err(err) => {
                        warnings.push(format!(
                            "mod {}: {} cannot be merged (decompress failed: {err})",
                            m.name,
                            short_name(path)
                        ));
                        continue;
                    }
                }
            } else {
                e.payload.clone()
            };
            decoded.push((m.name.clone(), bytes));
        }
        if decoded.is_empty() {
            continue;
        }
        // merge base: the game's own table — but only a copy that really is
        // the game's. The game folder may hold other tools' archives with
        // stale experiments under the same hashed names; a stale copy would
        // seed the merge with old data, so every candidate is validated
        // against the mods' own tables first (see pick_vanilla_table).
        // Without a verified copy the merge is additions-only: mods never
        // overwrite each other's entries, so nothing can be erased.
        let mut notes = Vec::new();
        let base = pick_vanilla_table(&st.game_dir, path, &decoded, &mut notes);
        for n in &notes {
            warnings.push(format!("{}: {n}", short_name(path)));
        }
        // A single provider whose copy still carries EVERY slot of the game's
        // own table is game-consistent — nothing in it can erase the game's
        // entries — and is used byte for byte (fidelity beats re-serializing
        // a file the mod's tool wrote in its own shape).
        //
        // A single provider that does NOT cover the game's own table (an
        // older base, a foreign copy) goes through the union below: using its
        // file alone would silently DELETE the game's newer entries and stop
        // the game from booting, so the game's slots are restored and only
        // the provider's edits and additions are carried over.
        //
        // With two or more providers the union always runs: one mod's copy of
        // a shared table must never replace another mod's edits or additions.
        if decoded.len() == 1 {
            let covered = match (
                &base,
                crate::unitdata::UdFile::parse(decoded[0].1.clone()).ok(),
            ) {
                (Some(b), Some(top)) => {
                    crate::unitdata::alignment_coverage(b, &top) == b.count()
                }
                _ => false,
            };
            if covered || base.is_none() {
                // covered: the provider's file already holds everything the
                // game has. No verified game copy: there is nothing to
                // reconcile the provider against — it is the only source.
                continue;
            }
            warnings.push(format!(
                "{}: {} does not carry every entry of the game's own table — the \
                 missing entries are restored and the mod's changes are applied on top",
                short_name(path),
                decoded[0].0
            ));
        }
        if base.is_none() {
            warnings.push(format!(
                "{}: combining without the game's own table — every mod's new entries \
                 are added, shared entries follow the highest-priority mod",
                short_name(path)
            ));
        }
        let result = combine(base, &decoded);
        match result {
            Ok((bytes, stats, dropped)) => {
                for label in &dropped {
                    warnings.push(format!(
                        "mod {}: {} cannot be merged (its table cannot be read) — that \
                         mod's table entries are left out; its other files still load",
                        label,
                        short_name(path)
                    ));
                }
                let target = out
                    .iter()
                    .position(|o| resolved_key(o, resolver) == path);
                if let Some(idx) = target {
                    let e = &mut out[idx];
                    e.payload = bytes;
                    e.extract = e.payload.len() as u64;
                    e.compressed = false;
                    e.unreadable = false;
                    e.file_size_orig = Some(e.payload.len() as u64);
                    e.file_offset_orig = None;
                }
                let mut desc = Vec::new();
                for (label, (edits, adds, drops)) in stats {
                    if edits > 0 || adds > 0 || drops > 0 {
                        let mut d = format!("{label}: {edits} updated, {adds} added");
                        if drops > 0 {
                            d.push_str(&format!(", {drops} duplicate entries dropped"));
                        }
                        desc.push(d);
                    }
                }
                warnings.push(format!(
                    "{}: merged from {} mod{} + game data{}",
                    short_name(path),
                    providers.len(),
                    if providers.len() == 1 { "" } else { "s" },
                    if desc.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", desc.join(", "))
                    }
                ));
            }
            Err(e) => warnings.push(format!(
                "{}: merging failed ({e}) — the highest-priority mod's file is used as-is",
                short_name(path)
            )),
        }
    }
}

/// Parse + merge one unit table; returns the combined bytes, a per-mod
/// (updated, added) summary in provider order, and the labels of provider
/// tables that could not be read (their content is left out of the merge —
/// the caller warns about them). With a base table, providers may edit base
/// slots; without one, the merge is additions-only (nothing can be erased).
/// The combined table must parse back cleanly — otherwise the merge fails
/// and the caller falls back to a provider's own, game-proven file.
pub fn merge_tables(
    base_bytes: &Option<Vec<u8>>,
    providers: &[(String, Vec<u8>)],
) -> Result<(Vec<u8>, Vec<(String, (usize, usize, usize))>, Vec<String>), String> {
    let base = match base_bytes {
        Some(b) => Some(crate::unitdata::UdFile::parse(b.clone())?),
        None => None,
    };
    combine(base, providers)
}

/// The unit-table combine used by every caller. `base` is the verified game
/// copy when one was found; with `base` = None the merge is additions-only
/// (nothing can be erased). The output is always re-parsed before being
/// returned.
pub fn combine(
    base: Option<crate::unitdata::UdFile>,
    providers: &[(String, Vec<u8>)],
) -> Result<(Vec<u8>, Vec<(String, (usize, usize, usize))>, Vec<String>), String> {
    let mut parsed: Vec<(String, crate::unitdata::UdFile)> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    for (label, bytes) in providers {
        match crate::unitdata::UdFile::parse(bytes.clone()) {
            Ok(f) => parsed.push((label.clone(), f)),
            Err(_) => dropped.push(label.clone()),
        }
    }
    if parsed.is_empty() {
        return Err("no provider table could be read".into());
    }
    let (out_bytes, stats) = match base {
        Some(b) => {
            let provs: Vec<crate::unitdata::Provider> = parsed
                .iter()
                .map(|(label, f)| crate::unitdata::Provider { label: label.clone(), file: f })
                .collect();
            let out = crate::unitdata::merge(&b, &provs)?;
            (out.bytes, out.stats)
        }
        None => {
            // no verified game copy: the highest-priority provider's file is
            // the base (its bytes are game-proven) and every other provider
            // only contributes entries it does not have yet
            let (top_label, top_file) = parsed
                .last()
                .map(|(l, f)| (l.clone(), f))
                .ok_or("no providers")?;
            let lower = &parsed[..parsed.len() - 1];
            let provs: Vec<crate::unitdata::Provider> = lower
                .iter()
                .map(|(label, f)| crate::unitdata::Provider { label: label.clone(), file: f })
                .collect();
            let out = crate::unitdata::merge_additions_only(top_file, &provs)?;
            let mut stats = out.stats;
            stats.edited.push((top_label.clone(), 0));
            stats.added.push((top_label.clone(), 0));
            stats.net_dropped.push((top_label.clone(), 0));
            (out.bytes, stats)
        }
    };
    // the combined table must be a valid unit table — a broken one would
    // stop the game from booting at all, so this is a hard requirement
    if let Err(e) = crate::unitdata::UdFile::parse(out_bytes.clone()) {
        return Err(format!("the combined table does not read back cleanly ({e})"));
    }
    let list = stats
        .edited
        .into_iter()
        .zip(stats.added.into_iter())
        .zip(stats.net_dropped.into_iter())
        .map(|(((l1, edits), (l2, adds)), (_l3, drops))| {
            (if l1 == l2 { l1 } else { l2 }, (edits, adds, drops))
        })
        .collect();
    Ok((out_bytes, list, dropped))
}

/// Locate the game's own copy of one unit table (validated — see below).
/// Every GAME-OWNED archive that carries the hashed name is a candidate;
/// `data42.cpk` (the mod layer) and archives numbered above it are other
/// tools' layers and are never trusted. A candidate is accepted only when
/// it:
///  * parses as a unit table,
///  * belongs to the same table family as the mods' copies (same format
///    word),
///  * matches the mods' copies slot for slot (≥95% coverage against every
///    provider): the game's own table is contained in every tool-built copy,
///    so a foreign or stale copy that disagrees with the mods' tables is
///    skipped.
/// The first candidate that passes wins (highest archive = newest layer).
pub fn pick_vanilla_table(
    game_dir: &std::path::Path,
    path: &str,
    providers: &[(String, Vec<u8>)],
    notes: &mut Vec<String>,
) -> Option<crate::unitdata::UdFile> {
    let (candidates, user_layers) = match crate::vanilla::find_vanilla_candidates(game_dir, path) {
        Ok(c) => c,
        Err(e) => {
            notes.push(format!("the game's own table cannot be looked up ({e})"));
            return None;
        }
    };
    for name in &user_layers {
        notes.push(format!(
            "{name}: carries this table but sits above the game's own archives — a \
             tool-written layer, not used as the game's own copy"
        ));
    }
    if candidates.is_empty() {
        notes.push("no game archive carries the game's own copy of this table".to_string());
        return None;
    }
    let parsed_provs: Vec<crate::unitdata::UdFile> = providers
        .iter()
        .filter_map(|(_, b)| crate::unitdata::UdFile::parse(b.clone()).ok())
        .collect();
    if parsed_provs.is_empty() {
        return None;
    }
    let h2s: std::collections::HashSet<u32> = parsed_provs.iter().map(|f| f.h2).collect();
    let mut rejected = 0usize;
    for (name, bytes) in candidates {
        let cand = match crate::unitdata::UdFile::parse(bytes) {
            Ok(f) => f,
            Err(_) => {
                rejected += 1;
                notes.push(format!(
                    "{name}: its copy of this table cannot be read as one — not used"
                ));
                continue;
            }
        };
        if cand.count() == 0 {
            rejected += 1;
            continue;
        }
        if !h2s.contains(&cand.h2) {
            rejected += 1;
            notes.push(format!(
                "{name}: holds a copy from a different table family — not used"
            ));
            continue;
        }
        let covered = parsed_provs.iter().all(|f| {
            crate::unitdata::alignment_coverage(&cand, f) * 100 >= 95 * cand.count()
        });
        if !covered {
            rejected += 1;
            notes.push(format!(
                "{name}: its copy does not match the mods' tables — not the game's \
                 own file — not used"
            ));
            continue;
        }
        if rejected > 0 {
            let plural = if rejected == 1 { "" } else { "s" };
            notes.push(format!(
                "{name}: this archive's copy is used as the game's own table \
                 ({rejected} earlier candidate{plural} skipped)"
            ));
        }
        return Some(cand);
    }
    None
}

fn short_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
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
    backup_impl(st, false)
}

/// The automatic backup on the first Save. Mods are usually already imported
/// at that point, but data42.cpk on disk is still the untouched vanilla
/// archive — the content check below guarantees that.
pub fn backup_for_save(st: &State) -> Result<String, String> {
    backup_impl(st, true)
}

fn backup_impl(st: &State, for_save: bool) -> Result<String, String> {
    let src = st.data42();
    if !src.exists() {
        return Err(format!("data42.cpk not found at {}", src.display()));
    }
    let dst = st.backup_path();
    if dst.exists() {
        return Ok(format!("backup already exists: {}", dst.display()));
    }
    // The backup must be the PRISTINE vanilla archive: restoring it is only
    // meaningful when it holds the game's own files. A data42 that already
    // has mods merged in would turn every future restore into "restore the
    // mods", so backing up is refused once mods are installed.
    if !for_save && !st.mods.is_empty() {
        return Err(
            "mods are installed — the vanilla backup can only be made before any mod is \
             saved into data42.cpk. Remove all mods first, or just press Save: the first \
             Save makes the vanilla backup automatically (from the untouched data42.cpk)."
                .into(),
        );
    }
    // Content check: the current data42.cpk must still look vanilla — only
    // the credits file inside (that is exactly what the vanilla archive is).
    let raw = std::fs::read(&src).map_err(|e| e.to_string())?;
    let c = Cpk::parse(&raw).map_err(|e| format!("data42.cpk cannot be read: {e}"))?;
    if c.entries.iter().any(|e| !crate::cpk::is_credits_entry(e)) {
        return Err(
            "data42.cpk already contains mod files — it cannot be backed up as vanilla. \
             Restore your original data42.cpk (or the existing backup) first."
                .into(),
        );
    }
    if !c.entries.iter().any(crate::cpk::is_credits_entry) {
        return Err(
            "data42.cpk does not contain the credits file \
             (AF416E97…) that the vanilla archive always carries — refusing to \
             back up a file that would not restore correctly."
                .into(),
        );
    }
    std::fs::create_dir_all(dst.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
    Ok(format!("backup written: {} (vanilla, credits file verified)", dst.display()))
}

/// Does this parsed archive contain the credits file?
fn has_credits(c: &Cpk) -> bool {
    c.entries.iter().any(crate::cpk::is_credits_entry)
}

pub fn restore(st: &State) -> Result<String, String> {
    let src = st.backup_path();
    if !src.exists() {
        return Err("no backup found".into());
    }
    if game_locked(&st.data42()) {
        return Err("game appears to be running (data42.cpk is locked)".into());
    }
    // The vanilla backup must carry the credits file. Older or broken backups
    // sometimes lack it — graft it from the current data42.cpk (when that one
    // still has it) so the restored archive is complete. Neither has it:
    // refuse instead of writing an archive the game cannot fully use.
    let braw = std::fs::read(&src).map_err(|e| e.to_string())?;
    let mut bcpk = Cpk::parse(&braw).map_err(|e| format!("the backup cannot be read: {e}"))?;
    let mut grafted = false;
    if !has_credits(&bcpk) {
        let cur_raw = std::fs::read(st.data42()).map_err(|e| e.to_string())?;
        let cur = Cpk::parse(&cur_raw).map_err(|e| format!("data42.cpk cannot be read: {e}"))?;
        let credit = cur
            .entries
            .iter()
            .find(|e| crate::cpk::is_credits_entry(e))
            .ok_or_else(|| {
                "the backup has no credits file and data42.cpk has none either — \
                 the vanilla credits file (AF416E97…) is missing everywhere"
                    .to_string()
            })?;
        bcpk.entries.push(credit.clone());
        grafted = true;
    }
    let blob = if grafted {
        let mut fixed = Cpk::default_like(&bcpk);
        fixed.entries = bcpk.entries.clone();
        let b = fixed.build_verified().map_err(|e| {
            format!("the repaired backup cannot be built ({e}) — the backup file is left untouched")
        })?;
        // also repair the stored backup itself so future restores are clean
        let _ = Cpk::write_atomic(&src, &b);
        b
    } else {
        braw
    };
    let dst = st.data42();
    let tmp = dst.with_extension("restoretmp");
    std::fs::write(&tmp, &blob).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
    Ok(if grafted {
        "vanilla data42.cpk restored (the credits file was missing from the backup — \
          it has been copied back in from the current archive)"
            .into()
    } else {
        "vanilla data42.cpk restored".into()
    })
}

/// Apply the draft: build the merged CPK with the CRI-canonical layout
/// (identical structure to what CpkMaker/YACpkTool produce — the built
/// archive is verified by re-parsing it before anything is written),
/// write atomically, update state sources.
pub fn apply(st: &mut State) -> Result<String, String> {
    let data42 = st.data42();
    if !data42.exists() {
        return Err(format!("data42.cpk not found at {}", data42.display()));
    }
    if game_locked(&data42) {
        return Err("game must be closed before saving changes".into());
    }
    let mut backup_note = String::new();
    if !st.backed_up {
        match backup_for_save(st) {
            Ok(m) => {
                backup_note = m;
                st.backed_up = true;
                let _ = crate::mods::save_state(st);
            }
            Err(e) => {
                // a vanilla backup that cannot be made must never capture a
                // modded archive as "vanilla" — but it also must not block
                // the save itself; the save continues without a backup and
                // the result says so
                if st.backup_path().exists() {
                    st.backed_up = true;
                } else {
                    backup_note = format!("note: no vanilla backup was made ({e})");
                }
            }
        }
    }
    let raw = std::fs::read(&data42).map_err(|e| e.to_string())?;
    let mut base = Cpk::parse(&raw)?;
    // The credits file must always be present. A data42 that lost it (e.g. it
    // was saved while a mod claimed it, before the protection existed) gets
    // it copied back in from the vanilla backup — the save then always ships
    // credits + the mod files next to it.
    let mut credits_healed = false;
    if !base.entries.iter().any(crate::cpk::is_credits_entry) {
        if st.backup_path().exists() {
            let vraw = std::fs::read(st.backup_path()).map_err(|e| e.to_string())?;
            let vbase = Cpk::parse(&vraw)?;
            if let Some(credit) = vbase.entries.iter().find(|e| crate::cpk::is_credits_entry(e)) {
                base.entries.push(credit.clone());
                credits_healed = true;
            }
        }
    }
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
    // payload-level changes count too: a merged unit table replaces a file's
    // content without changing the entry count
    let resolver = crate::names::Resolver::new();
    let mut payload_changed = plan.entries.len() != base.entries.len();
    if !payload_changed {
        let base_by: std::collections::HashMap<String, &Entry> = base
            .entries
            .iter()
            .map(|e| (resolved_key(e, &resolver), e))
            .collect();
        payload_changed = plan.entries.iter().any(|e| {
            match base_by.get(&resolved_key(e, &resolver)) {
                Some(b) => {
                    b.payload != e.payload || b.compressed != e.compressed || b.extract != e.extract
                }
                None => true,
            }
        });
    }
    // keep-game picks force a rebuild even when nothing else changed: the
    // swapped-in vanilla content must actually reach the file
    let changed = plan.added + plan.replaced + plan.removed > 0
        || payload_changed
        || !game_picks.is_empty()
        || credits_healed;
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
    // hard guard: no build may ever leave without the credits file
    if !merged.entries.iter().any(crate::cpk::is_credits_entry) {
        return Err(
            "the credits file (AF416E97…) would be missing from the rebuilt data42.cpk — \
             nothing was written. Restore the vanilla backup and save again."
                .into(),
        );
    }
    // the rebuilt archive is verified by re-parsing it (every entry present,
    // every payload byte-identical) BEFORE anything touches data42.cpk — a
    // build that cannot be read back cleanly never replaces a working one
    let blob = merged.build_verified().map_err(|e| {
        format!(
            "the rebuilt data42.cpk did not verify ({e}) — nothing was written; \
             the previous archive stays in place"
        )
    })?;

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
    if credits_healed {
        msg += "\nnote: the credits file was missing from data42.cpk — it has been restored from the vanilla backup (every save keeps it)";
    }
    if !backup_note.is_empty() {
        msg += &format!("\n{backup_note}");
    }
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
    use crate::cpk::{CREDITS_PATH, CREDITS_STORED_NAME};
    use crate::utf::Utf;
    use crate::mods::{parse_manifest, Mod};

    fn fx(p: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/"))
            .join(p)
    }

    fn entry(name: &str, payload: &[u8]) -> Entry {
        Entry {
            dir: String::new(),
            name: name.into(),
            payload: payload.into(),
            extract: payload.len() as u64,
            ident: 0,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        }
    }

    fn write_cpk(path: &std::path::Path, entries: Vec<Entry>) {
        let mut c = Cpk::minimal();
        c.entries = entries;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, c.build()).unwrap();
    }

    /// A game dir with a vanilla data42.cpk that holds exactly the credits
    /// file — what the real game ships.
    fn vanilla_game_dir(tag: &str) -> (std::path::PathBuf, State) {
        let dir = std::env::temp_dir().join(format!("dbtb-merge-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_cpk(
            &dir.join("cpk").join("data42.cpk"),
            vec![entry(CREDITS_STORED_NAME, b"VANILLA-CREDITS")],
        );
        let mut st = State::default();
        st.game_dir = dir.clone();
        st.vanilla_size = 0;
        (dir, st)
    }

    fn mod_claiming_credits(dir: &std::path::Path, extra_file: bool) -> Mod {
        let mut entries = vec![entry(CREDITS_STORED_NAME, b"MOD-CREDITS")];
        let mut files = vec![CREDITS_PATH.to_string()];
        if extra_file {
            entries.push(entry("data/x.bin", b"MODX"));
            files.push("data/x.bin".into());
        }
        write_cpk(&dir.join("modmanager").join("mods").join("M.cpk"), entries);
        Mod {
            name: "M".into(),
            manifest: Default::default(),
            cpk_path: dir.join("modmanager").join("mods").join("M.cpk"),
            enabled: true,
            files,
            ..Default::default()
        }
    }

    #[test]
    fn credits_file_survives_every_plan() {
        let (_dir, mut st) = vanilla_game_dir("credits-plan");
        let base = Cpk::load(&st.data42()).unwrap();

        // a mod that ships a credits file cannot replace or delete it
        st.mods = vec![mod_claiming_credits(&_dir, false)];
        let p = plan(&base, &st);
        assert_eq!(p.entries.len(), 1, "no mod files added, credits kept");
        assert_eq!(p.entries[0].payload, b"VANILLA-CREDITS", "the game's copy wins");
        assert!(
            p.warnings.iter().any(|w| w.contains("credits")),
            "the override is reported: {:?}",
            p.warnings
        );

        // disabling every mod and saving can never delete it either
        for m in &mut st.mods {
            m.enabled = false;
        }
        st.sources.insert(CREDITS_PATH.to_string(), "M".into());
        let p2 = plan(&base, &st);
        assert_eq!(p2.entries.len(), 1);
        assert_eq!(p2.entries[0].payload, b"VANILLA-CREDITS");
        assert_eq!(p2.removed, 0);
    }

    #[test]
    fn credits_and_mod_files_are_appended_side_by_side() {
        let (_dir, mut st) = vanilla_game_dir("credits-append");
        let base = Cpk::load(&st.data42()).unwrap();
        st.mods = vec![mod_claiming_credits(&_dir, true)];
        let p = plan(&base, &st);
        let keys: Vec<String> = p.entries.iter().map(|e| e.name.clone()).collect();
        assert!(keys.contains(&CREDITS_STORED_NAME.to_string()), "{keys:?}");
        let x = p.entries.iter().find(|e| e.name == "data/x.bin").unwrap();
        assert_eq!(x.payload, b"MODX");
        let credits = p.entries.iter().find(|e| e.name == CREDITS_STORED_NAME).unwrap();
        assert_eq!(credits.payload, b"VANILLA-CREDITS");
        assert_eq!(p.added, 1, "only the real mod file counts as added");
    }

    #[test]
    fn backup_rules_and_credits_verification() {
        let (dir, st) = vanilla_game_dir("backup-rules");

        // no mods yet: the backup works and is verified to hold the credits
        let msg = backup(&st).unwrap();
        assert!(msg.contains("backup written"), "{msg}");
        let b = Cpk::load(&st.backup_path()).unwrap();
        assert_eq!(b.entries.len(), 1);
        assert_eq!(b.entries[0].payload, b"VANILLA-CREDITS");

        // a second backup is a no-op
        let msg = backup(&st).unwrap();
        assert!(msg.contains("already exists"), "{msg}");
        std::fs::remove_file(st.backup_path()).unwrap();

        // with mods installed a manual backup is refused
        let mut st2 = State { game_dir: dir.clone(), vanilla_size: 0, ..Default::default() };
        st2.mods = vec![mod_claiming_credits(&dir, false)];
        let err = backup(&st2).unwrap_err();
        assert!(err.contains("mods are installed"), "{err}");

        // the auto-backup on the first save is still allowed while data42 is
        // pristine vanilla
        let msg = backup_for_save(&st2).unwrap();
        assert!(msg.contains("backup written"), "{msg}");
        std::fs::remove_file(st2.backup_path()).unwrap();

        // a data42 that already contains mod files can never be backed up
        // as vanilla
        let modded = vec![
            entry(CREDITS_STORED_NAME, b"VANILLA-CREDITS"),
            entry("data/x.bin", b"MODX"),
        ];
        write_cpk(&dir.join("cpk").join("data42.cpk"), modded);
        let err = backup_for_save(&st2).unwrap_err();
        assert!(err.contains("already contains mod files"), "{err}");
    }

    #[test]
    fn restore_grafts_missing_credits_into_backup() {
        let (dir, st) = vanilla_game_dir("restore-graft");
        backup(&st).unwrap();

        // simulate an old broken backup without the credits file
        let broken = vec![entry("data/y.bin", b"WHY")];
        write_cpk(&st.backup_path(), broken);
        // and a current data42 that still carries the credits file
        write_cpk(
            &dir.join("cpk").join("data42.cpk"),
            vec![entry(CREDITS_STORED_NAME, b"VANILLA-CREDITS"), entry("data/z.bin", b"ZED")],
        );

        restore(&st).unwrap();
        let c = Cpk::load(&st.data42()).unwrap();
        let names: Vec<&str> = c.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&CREDITS_STORED_NAME), "credits restored: {names:?}");
        assert!(names.contains(&"data/y.bin"), "the backup's own file stays");
        // the stored backup itself was repaired for future restores
        let b = Cpk::load(&st.backup_path()).unwrap();
        assert!(b.entries.iter().any(|e| e.name == CREDITS_STORED_NAME));
    }

    #[test]
    fn apply_keeps_credits_and_heals_a_broken_data42() {
        let (dir, mut st) = vanilla_game_dir("apply-heal");
        backup(&st).unwrap();
        st.mods = vec![mod_claiming_credits(&dir, true)];

        // first save with the mod enabled: credits + the mod file
        let msg = apply(&mut st).unwrap();
        let c = Cpk::load(&st.data42()).unwrap();
        let names: Vec<&str> = c.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&CREDITS_STORED_NAME), "credits kept: {msg} {names:?}");
        let credits = c.entries.iter().find(|e| e.name == CREDITS_STORED_NAME).unwrap();
        assert_eq!(credits.payload, b"VANILLA-CREDITS");
        assert!(names.contains(&"data/x.bin"), "mod file appended next to credits");

        // now simulate the old bug: a data42 that lost the credits file
        write_cpk(
            &dir.join("cpk").join("data42.cpk"),
            vec![entry("data/x.bin", b"MODX")],
        );
        for m in &mut st.mods {
            m.enabled = false;
        }
        let msg = apply(&mut st).unwrap();
        assert!(msg.contains("credits file was missing"), "{msg}");
        let c = Cpk::load(&st.data42()).unwrap();
        assert!(
            c.entries.iter().any(|e| e.name == CREDITS_STORED_NAME),
            "the save heals data42 with the backup's credits file"
        );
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
