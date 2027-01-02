//! Fixture checks. The builder now emits the CRI-canonical schema decoded
//! from a CpkMaker-built archive (44-column CpkHeader, 7-column CpkTocInfo, CpkExtendId
//! ITOC), which intentionally differs byte-wise from the old Python-written
//! fixtures — so the byte-equality assertions became structural: same entry
//! set, same payloads, same CRI shape, plus a full round-trip.

use dbtb_mod_manager::cpk::Cpk;
use dbtb_mod_manager::utf::Utf;
use dbtb_mod_manager::merge::plan;
use dbtb_mod_manager::mods::{parse_manifest, Mod, State};

fn fx(p: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/")).join(p)
}

fn fixture_state() -> (State, Cpk) {
    let base = Cpk::load(&fx("base.cpk")).unwrap();
    let mut st = State::default();
    st.mods = vec![
        Mod {
            name: "ModA".into(),
            manifest: parse_manifest(&std::fs::read_to_string(fx("modA.txt")).unwrap()),
            cpk_path: fx("modA.cpk"),
            enabled: true,
            priority: 0,
            files: vec!["data/emotes/idle.bac".into(), "data/emotes/new.txt".into()],
        },
        Mod {
            name: "ModB".into(),
            manifest: Default::default(),
            cpk_path: fx("modB.cpk"),
            enabled: true,
            priority: 5,
            files: vec!["data/emotes/idle.bac".into(), "data/shaders/char.emb".into()],
        },
    ];
    (st, base)
}

#[test]
fn base_cpk_matches_python() {
    let c = Cpk::load(&fx("base.cpk")).unwrap();
    let keys: Vec<String> = c.entries.iter().map(|e| e.key()).collect();
    // TOC is sorted by FileName; DirName may be empty (bare empty pool entry)
    assert_eq!(
        keys,
        vec![
            "data/shaders/char.emb",
            "data/emotes/idle.bac",
            "rootfile.txt",
        ]
    );
    let idle = c.entries.iter().find(|e| e.name == "idle.bac").unwrap();
    assert_eq!(c.extract(idle).unwrap(), b"vanilla-idle-1");
}

#[test]
fn rebuild_matches_fixture_entries() {
    let c = Cpk::load(&fx("base_rebuilt.cpk")).unwrap();
    let rebuilt = c.build();
    let rc = Cpk::parse(&rebuilt).unwrap();
    assert_eq!(rc.hdr.cols.len(), c.hdr.cols.len(), "header schema preserved");
    assert_eq!(rc.entries.len(), c.entries.len());
    let by_key = |c: &Cpk| -> std::collections::BTreeMap<String, Vec<u8>> {
        c.entries
            .iter()
            .map(|e| (e.key(), e.payload.clone()))
            .collect()
    };
    assert_eq!(by_key(&rc), by_key(&c));
}

#[test]
fn mod_cpks_match_python() {
    let ma = Cpk::load(&fx("modA.cpk")).unwrap();
    let ma_idle = ma.entries.iter().find(|e| e.name == "idle.bac").unwrap();
    assert_eq!(ma.extract(ma_idle).unwrap(), b"MODA-idle");
    let mb = Cpk::load(&fx("modB.cpk")).unwrap();
    let mb_shader = mb.entries.iter().find(|e| e.name == "char.emb").unwrap();
    assert_eq!(mb.extract(mb_shader).unwrap(), b"MODB-shader");
}

#[test]
fn merged_cpk_structural_parity() {
    let (st, base) = fixture_state();
    let p = plan(&base, &st);
    let mut merged = Cpk::default_like(&base);
    merged.entries = p.entries;
    let blob = merged.build();
    // round-trip the merged bytes and compare against the fixture's entries
    let mc = Cpk::parse(&blob).unwrap();
    let expected = Cpk::load(&fx("merged.cpk")).unwrap();
    let by_key = |c: &Cpk| -> std::collections::BTreeMap<String, Vec<u8>> {
        c.entries
            .iter()
            .map(|e| (e.key(), e.payload.clone()))
            .collect()
    };
    assert_eq!(by_key(&mc), by_key(&expected));
    let idle = mc.entries.iter().find(|e| e.key() == "data/emotes/idle.bac").unwrap();
    assert_eq!(mc.extract(idle).unwrap(), b"MODB-idle");
    // the merge preserves the base archive's own header schema (the fixture
    // base carries a small synthetic header)
    assert_eq!(mc.hdr.cols.len(), 8);
    // proven-layout constants: the TOC at 0x800, content after the index
    let row = &mc.hdr.rows[0];
    assert_eq!(dbtb_mod_manager::utf::Utf::get_i(row, "TocOffset"), 0x800);
    assert!(dbtb_mod_manager::utf::Utf::get_i(row, "ContentOffset") >= 0x800);
}

/// The ultimate regression: the round-tripped data14.cpk (packed by
/// YACpkTool itself, boots the game) must parse cleanly, hit the name DB on
/// every entry, and rebuild into a structurally identical file.
#[test]
fn data14_yacpktool_roundtrip() {
    let candidates = [
        std::path::PathBuf::from("../../upload/data14.cpk"),
        std::path::PathBuf::from("/home/z/my-project/upload/data14.cpk"),
        std::path::PathBuf::from("/home/z/my-project/scripts/data14_yacpktool.cpk"),
    ];
    let path = match candidates.iter().find(|p| p.exists()) {
        Some(p) => p.clone(),
        None => {
            eprintln!("data14.cpk not available — skipping");
            return;
        }
    };
    let buf = std::fs::read(&path).unwrap();
    let c = Cpk::parse(&buf).unwrap();
    assert_eq!(c.entries.len(), 72, "Files=72 in the YACpkTool header");
    assert_eq!(c.align, 0x800);
    assert!(c.fo_base != 0, "fo base resolved");
    // every name hits the community name DB (YACpkTool preserved them all)
    let db = dbtb_mod_manager::names::hash_set();
    let hits = c
        .entries
        .iter()
        .filter(|e| db.contains(e.name.as_str()))
        .count();
    assert_eq!(hits, c.entries.len(), "all names must resolve in the DB");
    // content readable at the scored base
    for e in &c.entries {
        assert!(!e.unreadable, "entry {} unreadable", e.name);
        assert_eq!(e.payload.len() as u64, e.extract);
    }
    // rebuild: the proven cpk_patch.py layout — the base's schema survives,
    // the TOC sits at 0x800, entries land 0x800-aligned, payloads are intact
    let rebuilt = c.build();
    let rc = Cpk::parse(&rebuilt).unwrap();
    assert_eq!(rc.entries.len(), c.entries.len());
    assert_eq!(rc.hdr.cols.len(), c.hdr.cols.len());
    let rh = &rc.hdr.rows[0];
    let h = &c.hdr.rows[0];
    for f in ["Version", "Revision", "Align", "Sorted", "EID", "CpkMode", "Codec", "DpkItoc"] {
        assert_eq!(Utf::get_i(rh, f), Utf::get_i(h, f), "header[{f}] changed");
    }
    assert_eq!(Utf::get_s(rh, "Tvers"), Utf::get_s(h, "Tvers"));
    assert_eq!(Utf::get_i(rh, "TocOffset"), 0x800, "TOC right after the head area");
    assert_eq!(Utf::get_i(rh, "EtocOffset"), 0, "unsupported sections dropped");
    assert!(Utf::get_i(rh, "ContentOffset") >= Utf::get_i(rh, "ItocOffset") + Utf::get_i(rh, "ItocSize"));
    assert_eq!(
        Utf::get_i(rh, "EnabledPackedSize"),
        Utf::get_i(rh, "EnabledDataSize"),
        "2 × Σ FileSize in both sums"
    );
    for (a, b) in c.entries.iter().zip(rc.entries.iter()) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.payload, b.payload, "payload bytes preserved for {}", a.name);
        let fo = b.file_offset_orig.expect("rebuilt rows have offsets");
        assert_eq!(fo % rc.align as u64, 0, "0x800-aligned entry {}", a.name);
    }
    // every entry reads back byte-for-byte from the rebuilt file
    for e in &rc.entries {
        let out = rc.extract(e).unwrap();
        assert_eq!(out.len() as u64, e.extract);
    }

}

#[test]
fn per_file_override_and_disable() {
    let (mut st, base) = fixture_state();
    st.per_file.insert("data/emotes/idle.bac".into(), "ModA".into());
    let p = plan(&base, &st);
    let idle = p.entries.iter().find(|e| e.key() == "data/emotes/idle.bac").unwrap();
    assert_eq!(idle.payload, b"MODA-idle");

    let (mut st2, base2) = fixture_state();
    st2.mods.iter_mut().for_each(|m| m.enabled = false);
    let p2 = plan(&base2, &st2);
    assert_eq!(p2.entries.len(), base2.entries.len());
}

