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
        let b = fixed.build();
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
    // keep-game picks force a rebuild even when nothing else changed: the
    // swapped-in vanilla content must actually reach the file
    let changed =
        plan.added + plan.replaced + plan.removed > 0 || !game_picks.is_empty() || credits_healed;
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
