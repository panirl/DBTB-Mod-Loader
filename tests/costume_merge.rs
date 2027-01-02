//! End-to-end regression for reassignment mods against REAL game tables.
//!
//! The fixtures are the actual files behind the reported crash: "17 only"
//! and "18 only" reassign gamma presets (each rewrites CharaPresetList's
//! costume-list record with its own pages), "17 and 18" is the user's
//! manually combined, game-proven file, Pan GT is the Chichi→Pan-GT swap,
//! and `cpl_vanilla.bin` is the game's own table shape (same body, costume
//! record holding the game's own pages).
//!
//! Byte facts these tests pin down:
//!  * two reassignment mods must NOT end up as two appended entries — the
//!    combined table carries ONE costume record holding every mod's pages
//!    plus the game's own pages (the page multiset equals the manual
//!    "17 and 18" file's);
//!  * a single reassignment mod whose copy fails the rewrite match is
//!    rewritten into the slot as pages, never appended as a second copy;
//!  * Pan-GT's game-proven in-place replacement is preserved;
//!  * a unit file a single mod ships always reaches data42.cpk.

use dbtb_mod_manager::cpk::{Cpk, Entry};
use dbtb_mod_manager::merge;
use dbtb_mod_manager::mods::{Mod, State};
use dbtb_mod_manager::unitdata::{self, UdFile};

const CPL_HASH: &str = "56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1";
const CPL_PATH: &str = "data/Common/UnitData/CharaPresetList.cpl";

fn fixture(name: &str) -> Vec<u8> {
    let dir = env!("CARGO_MANIFEST_DIR").to_string();
    std::fs::read(std::path::Path::new(&dir).join("tests/fixtures").join(name))
        .unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

fn one_entry_cpk(hash: &str, payload: &[u8]) -> Vec<u8> {
    let mut c = Cpk::minimal();
    c.entries.push(Entry {
        dir: String::new(),
        name: hash.to_string(),
        payload: payload.to_vec(),
        extract: payload.len() as u64,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    c.build()
}

fn game_dir_with_cpl(dir: &std::path::Path, vanilla: bool) -> State {
    let cpk = dir.join("cpk");
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(&cpk).unwrap();
    if vanilla {
        std::fs::write(
            cpk.join("data21.cpk"),
            one_entry_cpk(CPL_HASH, &fixture("cpl_vanilla.bin")),
        )
        .unwrap();
    }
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

fn add_cpl_mod(st: &mut State, name: &str, fixture_name: &str, priority: u64) {
    let table = fixture(&format!("cpl_{fixture_name}.bin"));
    let dir = st.mod_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mod.cpk"), one_entry_cpk(CPL_HASH, &table)).unwrap();
    st.mods.push(Mod {
        name: name.to_string(),
        manifest: Default::default(),
        cpk_path: dir.join("mod.cpk"),
        enabled: true,
        priority,
        files: vec![CPL_PATH.to_string()],
    });
}

fn saved_cpl(st: &State) -> Vec<u8> {
    let c = Cpk::load(&st.data42()).unwrap();
    let res = dbtb_mod_manager::names::Resolver::new();
    let e = c
        .entries
        .iter()
        .find(|e| {
            let (r, _) = res.resolve(&e.key(), e.ident);
            r == CPL_PATH
        })
        .expect("the saved data42 must carry CharaPresetList.cpl");
    assert!(!e.compressed, "unit tables are stored raw");
    e.payload.clone()
}

fn last_record(table: &[u8]) -> Vec<u8> {
    let f = UdFile::parse(table.to_vec()).expect("table parses");
    f.record(f.count() - 1).to_vec()
}

/// the costume record's pages as a sorted multiset of page bytes
fn pages(rec: &[u8]) -> Vec<Vec<u8>> {
    let (h, ranges) = unitdata::costume_pages(rec).expect("record is costume-shaped");
    let mut v: Vec<Vec<u8>> = ranges.iter().map(|&(s, l)| rec[s..s + l].to_vec()).collect();
    v.sort();
    assert!(!v.is_empty() && h > 0);
    v
}

fn costume_entry_count(table: &[u8]) -> usize {
    let f = UdFile::parse(table.to_vec()).unwrap();
    (0..f.count())
        .filter(|&i| unitdata::costume_pages(f.record(i)).is_some())
        .count()
}

#[test]
fn two_gamma_mods_combine_like_the_manual_file() {
    let dir = std::path::Path::new("/tmp/dbtb_cpl_two");
    let mut st = game_dir_with_cpl(dir, true);
    add_cpl_mod(&mut st, "17 only", "17only", 0);
    add_cpl_mod(&mut st, "18 only", "18only", 1);
    let msg = merge::apply(&mut st).unwrap();
    eprintln!("save report: {msg}");

    let saved = saved_cpl(&st);
    let f = UdFile::parse(saved.clone()).expect("combined table parses");
    assert_eq!(
        f.count(),
        UdFile::parse(fixture("cpl_vanilla.bin")).unwrap().count(),
        "no appended second copy — the table keeps the game's entry count"
    );
    assert_eq!(
        costume_entry_count(&saved),
        1,
        "exactly one costume-list record must remain"
    );
    let rec = last_record(&saved);
    assert_eq!(
        pages(&rec),
        pages(&last_record(&fixture("cpl_1718.bin"))),
        "the combined record's pages must equal the manual '17 and 18' file's"
    );
}

#[test]
fn gamma_and_pan_gt_and_gamma_all_keep_their_pages() {
    let dir = std::path::Path::new("/tmp/dbtb_cpl_three");
    let mut st = game_dir_with_cpl(dir, true);
    add_cpl_mod(&mut st, "17 only", "17only", 0);
    add_cpl_mod(&mut st, "18 only", "18only", 1);
    add_cpl_mod(&mut st, "Pan GT", "pangt", 2);
    merge::apply(&mut st).unwrap();

    let saved = saved_cpl(&st);
    assert_eq!(costume_entry_count(&saved), 1);
    let rec = last_record(&saved);
    let got = pages(&rec);
    for name in ["cpl_17only", "cpl_18only", "cpl_pangt", "cpl_vanilla"] {
        let want = pages(&last_record(&fixture(&format!("{name}.bin"))));
        for w in &want {
            assert!(
                got.contains(w),
                "{name}'s page must survive the three-way combine"
            );
        }
    }
}

#[test]
fn single_gamma_mod_is_rewritten_into_the_slot_never_appended() {
    let dir = std::path::Path::new("/tmp/dbtb_cpl_single");
    let mut st = game_dir_with_cpl(dir, true);
    add_cpl_mod(&mut st, "17 only", "17only", 0);
    merge::apply(&mut st).unwrap();

    let saved = saved_cpl(&st);
    let f = UdFile::parse(saved.clone()).unwrap();
    assert_eq!(
        f.count(),
        UdFile::parse(fixture("cpl_vanilla.bin")).unwrap().count(),
        "the mod's copy must not be appended as a second entry"
    );
    assert_eq!(costume_entry_count(&saved), 1);
    // the slot's pages carry BOTH the mod's pages and the game's own
    let got = pages(&last_record(&saved));
    for name in ["cpl_17only", "cpl_vanilla"] {
        for w in pages(&last_record(&fixture(&format!("{name}.bin")))) {
            assert!(got.contains(&w), "{name}'s pages must be present");
        }
    }
}

#[test]
fn pan_gt_single_provider_keeps_the_verified_in_place_replacement() {
    let dir = std::path::Path::new("/tmp/dbtb_cpl_pangt");
    let mut st = game_dir_with_cpl(dir, true);
    add_cpl_mod(&mut st, "Pan GT", "pangt", 0);
    merge::apply(&mut st).unwrap();

    let saved = saved_cpl(&st);
    let f = UdFile::parse(saved.clone()).unwrap();
    assert_eq!(f.count(), UdFile::parse(fixture("cpl_vanilla.bin")).unwrap().count());
    assert_eq!(
        last_record(&saved),
        last_record(&fixture("cpl_pangt.bin")),
        "the mod's own rewritten record replaces the slot's record in place"
    );
}

#[test]
fn merged_output_remerges_without_losing_pages() {
    let base = UdFile::parse(fixture("cpl_vanilla.bin")).unwrap();
    let p17 = UdFile::parse(fixture("cpl_17only.bin")).unwrap();
    let p18 = UdFile::parse(fixture("cpl_18only.bin")).unwrap();
    let provs = vec![
        unitdata::Provider { label: "17 only".into(), file: &p17 },
        unitdata::Provider { label: "18 only".into(), file: &p18 },
    ];
    let out1 = unitdata::merge(&base, &provs).unwrap();
    assert_eq!(out1.stats.costume_merged, 2, "both mods' records combined");
    let base1 = UdFile::parse(out1.bytes.clone()).unwrap();
    assert_eq!(base1.count(), base.count(), "entry count is stable");
    let out2 = unitdata::merge(&base1, &provs).unwrap();
    let parsed2 = UdFile::parse(out2.bytes.clone()).unwrap();
    assert_eq!(base1.count(), parsed2.count(), "re-merge keeps the count");
    assert_eq!(costume_entry_count(&out2.bytes), 1, "still exactly one costume record");
    let before = pages(&last_record(&out1.bytes));
    let after = pages(&last_record(&out2.bytes));
    for w in &before {
        assert!(after.contains(w), "re-merging must not lose a page");
    }
    assert_eq!(
        pages(&last_record(&out1.bytes)),
        pages(&last_record(&fixture("cpl_1718.bin"))),
        "and the first merge still equals the manual combine's pages"
    );
}

#[test]
fn a_unit_file_only_one_mod_ships_still_reaches_data42() {
    // no game-owned archive carries CharaPresetList here — the mod's file is
    // the only source and must be written into data42.cpk as-is (regression:
    // these files used to go missing when no second mod forced a merge)
    let dir = std::path::Path::new("/tmp/dbtb_cpl_onlysource");
    let mut st = game_dir_with_cpl(dir, false);
    add_cpl_mod(&mut st, "17 only", "17only", 0);
    let msg = merge::apply(&mut st).unwrap();
    eprintln!("save report: {msg}");
    let saved = saved_cpl(&st);
    assert_eq!(
        saved,
        fixture("cpl_17only.bin"),
        "the mod's own table bytes reach data42.cpk unchanged"
    );
}
