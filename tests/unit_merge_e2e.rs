//! End-to-end unit-table merge against real tool-built tables.
//!
//! The sample bytes are the three character-unit tables from three real
//! CpkMaker-built mods (3 different example character models) that share
//! `CharaPartsList.cptl` and `CharaPartsMaterialPresetList.cpmp`; the same
//! bytes are embedded in `tests/fixtures`. The fixtures directory holds:
//!  * `cptl_mod{1,2,3}.bin` — the three mods' parts tables,
//!  * `cpmp_mod{1,2,3}.bin` — the three mods' material preset tables,
//!  * `cptl_vanilla.bin` / `cpmp_vanilla.bin` — the tables the mods' tool
//!    started from (each mod's table = this + its own edits/additions).
//!
//! A vanilla archive is laid out in a synthetic game folder; next to it an
//! old experiment archive carries the same hashed name with one stale
//! addition — exactly the shape of a user-made archive from earlier tests
//! that must never pose as the game's own file.

use dbtb_mod_manager::cpk::{Cpk, Entry};
use dbtb_mod_manager::merge;
use dbtb_mod_manager::unitdata::UdFile;

fn fixture(name: &str) -> Vec<u8> {
    let dir = env!("CARGO_MANIFEST_DIR").to_string();
    std::fs::read(std::path::Path::new(&dir).join("tests/fixtures").join(name))
        .unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

/// One-entry CPK holding `payload` under `hash` — stands in for a game
/// archive carrying one file.
fn single_file_cpk(hash: &str, payload: Vec<u8>) -> Vec<u8> {
    let mut c = Cpk::minimal();
    let n = payload.len() as u64;
    c.entries.push(Entry {
        dir: String::new(),
        name: hash.to_string(),
        payload,
        extract: n,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    c.build()
}

/// Append one tail-pair entry (blob `[0x11; 8]`, record with the hex name
/// `DEADBEEF…`) — a stale addition no current mod carries.
fn with_stale_tail(raw: &[u8]) -> Vec<u8> {
    let count = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
    let old_len = raw.len();
    let mut out = raw.to_vec();
    out[0..4].copy_from_slice(&((count + 1) as u32).to_le_bytes());
    // every existing offset shifts by the new 12-byte row
    for i in 0..count {
        let at = 8 + i * 12;
        for k in [0usize, 8usize] {
            let v = u32::from_le_bytes(out[at + k..at + k + 4].try_into().unwrap());
            if v != 0 {
                out[at + k..at + k + 4].copy_from_slice(&(v + 12).to_le_bytes());
            }
        }
    }
    let off1 = (old_len + 12) as u32;
    let mut rec = vec![0u8, 0u8];
    rec.extend_from_slice(b"DEADBEEFDEADBEEFDEADBEEFDEADBEEF");
    rec.push(0);
    while rec.len() % 4 != 0 {
        rec.push(0);
    }
    rec.extend_from_slice(&42u32.to_le_bytes());
    out.extend_from_slice(&off1.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(off1 + 8).to_le_bytes());
    out.extend_from_slice(&[0x11u8; 8]);
    out.extend_from_slice(&rec);
    out
}

fn setup_game_dir(dir: &std::path::Path, cptl_hash: &str, cpmp_hash: &str) {
    let cpk = dir.join("cpk");
    std::fs::create_dir_all(&cpk).unwrap();
    // the game's own tables, in two official-style archives
    std::fs::write(
        cpk.join("data21.cpk"),
        single_file_cpk(cptl_hash, fixture("cptl_vanilla.bin")),
    )
    .unwrap();
    std::fs::write(
        cpk.join("data22.cpk"),
        single_file_cpk(cpmp_hash, fixture("cpmp_vanilla.bin")),
    )
    .unwrap();
    // an old experiment: same hashed parts table, but with a stale addition
    std::fs::write(
        cpk.join("data40.cpk"),
        single_file_cpk(cptl_hash, with_stale_tail(&fixture("cptl_vanilla.bin"))),
    )
    .unwrap();
}

const CPTL_HASH: &str = "BD439B3640ED81784C0B6CCF33F75AD4C7A96D70A39081356D21605DEC5CD20B";
const CPMP_HASH: &str = "41024E61EFE2CF8275BF7D686EBFBA964C7B44AD1288E7BD2D1443FD72849CC3";
const CPTL_PATH: &str = "data/Common/UnitData/CharaPartsList.cptl";
const CPMP_PATH: &str = "data/Common/UnitData/CharaPartsMaterialPresetList.cpmp";

/// The three mods re-point seven u32 slots each, at disjoint fixed offsets
/// (measured by diffing the three real tables). The union must carry all
/// 21 writes: every mod's character keeps its material wiring.
const M1_REGIONS: [usize; 7] = [0xa9fa0, 0xaa020, 0xaa0a0, 0xaa120, 0xaa1a0, 0xaa220, 0xaa2a0];
const M2_REGIONS: [usize; 7] = [0xa96a0, 0xa9720, 0xa97a0, 0xa9820, 0xa98a0, 0xa9920, 0xa99a0];
const M3_REGIONS: [usize; 7] = [0xa9b20, 0xa9ba0, 0xa9c20, 0xa9ca0, 0xa9d20, 0xa9da0, 0xa9e20];

fn sevens(bytes: &[u8], regions: &[usize]) -> usize {
    regions
        .iter()
        .filter(|&&r| &bytes[r..r + 4] == &[7u8, 0, 0, 0])
        .count()
}

#[test]
fn three_mods_share_the_parts_table_with_every_edit_kept() {
    let dir = std::path::Path::new("/tmp/dbtb_e2e_test");
    let _ = std::fs::remove_dir_all(dir);
    setup_game_dir(dir, CPTL_HASH, CPMP_HASH);

    let provs: Vec<(String, Vec<u8>)> = (1..=3)
        .map(|m| (format!("Mod-{m}"), fixture(&format!("cptl_mod{m}.bin"))))
        .collect();

    let mut notes = Vec::new();
    let base = merge::pick_vanilla_table(dir, CPTL_PATH, &provs, &mut notes);
    let base = base.expect("the game's own table must be found and validated");
    assert_eq!(base.count(), 6723);

    let (bytes, stats, dropped) = merge::combine(Some(base), &provs).unwrap();
    assert!(dropped.is_empty());
    assert_eq!(bytes.len(), 2_298_476, "same-shape tables keep their size");
    let f = UdFile::parse(bytes.clone()).expect("combined table parses");
    assert_eq!(f.count(), 6723);
    assert_eq!(
        (sevens(&bytes, &M1_REGIONS), sevens(&bytes, &M2_REGIONS), sevens(&bytes, &M3_REGIONS)),
        (7, 7, 7),
        "all three mods' re-pointing must survive the merge"
    );
    // no mod may win by erasing another: each provider keeps exactly its own
    // seven edits, nothing else claims slots
    let total_edits: usize = stats.iter().map(|(_, (e, _, _))| e).sum();
    assert_eq!(total_edits, 21, "exactly the three mods' edits, nothing more");

    // strongest guarantee: the combined table differs from the game's own
    // bytes ONLY at the 21 wired u32s — the game reads a file identical to
    // its own table except those slots
    let van = fixture("cptl_vanilla.bin");
    let mut diff_ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != van[i] {
            let s = i;
            while i < bytes.len() && bytes[i] != van[i] {
                i += 1;
            }
            diff_ranges.push((s, i));
        } else {
            i += 1;
        }
    }
    let mut expected: Vec<(usize, usize)> = Vec::new();
    for r in M1_REGIONS.iter().chain(M2_REGIONS.iter()).chain(M3_REGIONS.iter()) {
        expected.push((*r, *r + 1));
    }
    expected.sort();
    assert_eq!(diff_ranges, expected, "only the wired slots may differ");
}

#[test]
fn three_mods_share_the_material_presets_with_every_addition_kept() {
    let dir = std::path::Path::new("/tmp/dbtb_e2e_test2");
    let _ = std::fs::remove_dir_all(dir);
    setup_game_dir(dir, CPTL_HASH, CPMP_HASH);

    let provs: Vec<(String, Vec<u8>)> = (1..=3)
        .map(|m| (format!("Mod-{m}"), fixture(&format!("cpmp_mod{m}.bin"))))
        .collect();

    let mut notes = Vec::new();
    let base = merge::pick_vanilla_table(dir, CPMP_PATH, &provs, &mut notes);
    let base = base.expect("the game's own table must be found and validated");
    assert_eq!(base.count(), 31244);

    let (bytes, stats, dropped) = merge::combine(Some(base), &provs).unwrap();
    assert!(dropped.is_empty());
    let f = UdFile::parse(bytes.clone()).expect("combined table parses");
    // 16 additions per mod, all of them kept as tail pairs
    assert_eq!(f.tail.iter().filter(|t| **t).count(), 48);
    let total_adds: usize = stats.iter().map(|(_, (_, a, _))| a).sum();
    assert_eq!(total_adds, 48, "every mod's material presets are in the table");
    // each mod's texture-reference identity must be present
    let mut ids = std::collections::HashSet::new();
    for i in 0..f.count() {
        if f.tail[i] {
            for id in f.identity(i) {
                ids.insert(String::from_utf8_lossy(id).to_string());
            }
        }
    }
    for want in [
        "8D2FAC4BB2462F2C311053E90E612A9B",
        "2DC2AB6FEB7D1DCB7B1AA9230F2E903C",
        "9E8F7212FAAEC1A2F79C9D23B46AC317",
    ] {
        assert!(ids.contains(want), "identity {want} missing from the merge");
    }
    // strongest guarantee: every one of the game's own slots carries the
    // exact blob and record bytes it had before — the additions extend the
    // file (offsets shift, as with the game's own writer), but nothing
    // inside any existing entry is moved or re-serialized
    let van = UdFile::parse(fixture("cpmp_vanilla.bin")).unwrap();
    for i in 0..van.count() {
        assert_eq!(f.blob(i), van.blob(i), "slot {i} blob changed");
        assert_eq!(f.record(i), van.record(i), "slot {i} record changed");
    }
}

#[test]
fn a_stale_experiment_archive_is_never_taken_as_the_game_copy() {
    // game dir WITHOUT the official archives — only the stale experiment
    let dir = std::path::Path::new("/tmp/dbtb_e2e_test3");
    let _ = std::fs::remove_dir_all(dir);
    let cpk = dir.join("cpk");
    std::fs::create_dir_all(&cpk).unwrap();
    std::fs::write(
        cpk.join("data40.cpk"),
        single_file_cpk(CPTL_HASH, with_stale_tail(&fixture("cptl_vanilla.bin"))),
    )
    .unwrap();

    let provs: Vec<(String, Vec<u8>)> = (1..=3)
        .map(|m| (format!("Mod-{m}"), fixture(&format!("cptl_mod{m}.bin"))))
        .collect();

    let mut notes = Vec::new();
    let base = merge::pick_vanilla_table(dir, CPTL_PATH, &provs, &mut notes);
    assert!(base.is_none(), "the stale copy must be rejected");
    assert!(
        notes.iter().any(|n| n.contains("data40") && n.contains("not used")),
        "the rejection must be reported: {notes:?}"
    );

    // and the additions-only merge that follows keeps every mod's new
    // entries without ever overwriting a slot
    let (bytes, _stats, dropped) = merge::combine(None, &provs).unwrap();
    assert!(dropped.is_empty());
    let f = UdFile::parse(bytes).expect("additions-only table parses");
    assert_eq!(f.count(), 6723, "no additions between these mods' tables");
}

#[test]
fn no_game_archives_at_all_still_produces_a_valid_table() {
    let dir = std::path::Path::new("/tmp/dbtb_e2e_test4");
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir.join("cpk")).unwrap();

    // CPMP providers carry real additions; the additions-only merge keeps
    // them all and never touches another mod's slots
    let provs: Vec<(String, Vec<u8>)> = (1..=3)
        .map(|m| (format!("Mod-{m}"), fixture(&format!("cpmp_mod{m}.bin"))))
        .collect();
    let mut notes = Vec::new();
    let base = merge::pick_vanilla_table(dir, CPMP_PATH, &provs, &mut notes);
    assert!(base.is_none());
    let (bytes, stats, _) = merge::combine(None, &provs).unwrap();
    let f = UdFile::parse(bytes).expect("combined table parses");
    // the top provider's own 16 additions are part of the base; the other
    // two providers' 16 each are added on top — 48 tail pairs in total
    assert_eq!(f.tail.iter().filter(|t| **t).count(), 48);
    let total_adds: usize = stats.iter().map(|(_, (_, a, _))| a).sum();
    assert_eq!(total_adds, 32);
}


// --------------------------------------------------------------------------
// single-provider tables (a mod that is the only one touching a table)
// --------------------------------------------------------------------------

use dbtb_mod_manager::mods::{Mod, State};
use dbtb_mod_manager::unitdata::UdEntry;

fn one_entry_cpk(hash: &str, payload: &[u8]) -> Vec<u8> {
    let mut c = Cpk::minimal();
    let n = payload.len() as u64;
    c.entries.push(Entry {
        dir: String::new(),
        name: hash.to_string(),
        payload: payload.to_vec(),
        extract: n,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    c.build()
}

fn game_dir_with_tables(dir: &std::path::Path) -> State {
    let cpk = dir.join("cpk");
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(&cpk).unwrap();
    std::fs::write(
        cpk.join("data21.cpk"),
        one_entry_cpk(CPTL_HASH, &fixture("cptl_vanilla.bin")),
    )
    .unwrap();
    std::fs::write(
        cpk.join("data22.cpk"),
        one_entry_cpk(CPMP_HASH, &fixture("cpmp_vanilla.bin")),
    )
    .unwrap();
    std::fs::write(
        cpk.join("data42.cpk"),
        one_entry_cpk(dbtb_mod_manager::cpk::CREDITS_STORED_NAME, b"VANILLA-CREDITS-VIDEO"),
    )
    .unwrap();
    let mut st = State::default();
    st.game_dir = dir.to_path_buf();
    st.vanilla_size = 0;
    st
}

fn add_cptl_mod(st: &mut State, name: &str, table: &[u8], priority: u64) {
    let dir = st.mod_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mod.cpk"), one_entry_cpk(CPTL_HASH, table)).unwrap();
    st.mods.push(Mod {
        name: name.to_string(),
        manifest: Default::default(),
        cpk_path: dir.join("mod.cpk"),
        enabled: true,
        priority,
        files: vec![CPTL_PATH.to_string()],
    });
}

fn saved_cptl(st: &State) -> Vec<u8> {
    let c = Cpk::load(&st.data42()).unwrap();
    let res = dbtb_mod_manager::names::Resolver::new();
    let e = c
        .entries
        .iter()
        .find(|e| {
            let (r, _) = res.resolve(&e.key(), e.ident);
            r == CPTL_PATH
        })
        .expect("cptl present in the saved data42");
    assert!(!e.compressed, "unit tables are stored raw");
    e.payload.clone()
}

/// A well-formed table that holds only the first `keep` entries of `van` —
/// the shape of a mod whose tool started from an older game version.
fn older_copy(van: &[u8], keep: usize) -> Vec<u8> {
    let mut truncated = UdFile::parse(van.to_vec()).unwrap();
    truncated.entries.truncate(keep);
    truncated.tail.truncate(keep);
    // the canonical rebuild of the truncated entry list
    dbtb_mod_manager::unitdata::merge(&truncated, &[]).unwrap().bytes
}

/// A single mod whose table still carries every slot of the game's own copy
/// is saved byte for byte — its file is game-consistent and the manager does
/// not re-serialize what the mod's tool wrote.
#[test]
fn single_provider_covering_the_game_copy_stays_untouched() {
    let dir = std::path::Path::new("/tmp/dbtb_e2e_single_ok");
    let mut st = game_dir_with_tables(dir);

    // the mod's table = the game's copy + 7 same-shape blob edits
    let mut table = fixture("cptl_vanilla.bin");
    for r in M1_REGIONS {
        table[r..r + 4].copy_from_slice(&7u32.to_le_bytes());
    }
    add_cptl_mod(&mut st, "Solo", &table, 0);
    merge::apply(&mut st).unwrap();

    let saved = saved_cptl(&st);
    assert_eq!(saved, table, "the mod's table is stored byte for byte");
}

/// A single mod whose table was built on an OLDER game copy (it lacks entries
/// the game's own table has) must not delete those entries: the save restores
/// them and applies the mod's own edits on top.
#[test]
fn single_provider_missing_game_slots_gets_them_restored() {
    let dir = std::path::Path::new("/tmp/dbtb_e2e_single_old");
    let mut st = game_dir_with_tables(dir);

    let van = fixture("cptl_vanilla.bin");
    let old = UdFile::parse(van.clone()).unwrap();
    let keep = old.count() - 2;
    let mut table = older_copy(&van, keep);
    // and it edits one entry it still carries (slot 10's blob)
    let mid = UdFile::parse(table.clone()).unwrap();
    let at = mid.entries[10].off1 as usize;
    table[at..at + 4].copy_from_slice(&0x11223344u32.to_le_bytes());

    add_cptl_mod(&mut st, "OldBase", &table, 0);
    let msg = merge::apply(&mut st).unwrap();
    assert!(
        msg.contains("does not carry every entry"),
        "the restore is reported: {msg}"
    );

    let saved = UdFile::parse(saved_cptl(&st)).unwrap();
    assert_eq!(saved.count(), old.count(), "the game's entries are back");
    for i in 0..saved.count() {
        if i == 10 {
            assert_eq!(&saved.blob(i)[..4], &0x11223344u32.to_le_bytes());
        } else {
            assert_eq!(saved.blob(i), old.blob(i), "slot {i} blob");
        }
    }
    // the restored slots also carry the game's own records
    assert_eq!(saved.record(old.count() - 1), old.record(old.count() - 1));
    assert_eq!(saved.record(old.count() - 2), old.record(old.count() - 2));
}
