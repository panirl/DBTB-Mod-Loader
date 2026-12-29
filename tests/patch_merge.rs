//! Regression tests for truncated-data42 handling and the mod management
//! flows. Save ALWAYS produces the CRI-canonical rebuild now (the append-
//! patch path was removed): a truncated vanilla entry contributes its
//! readable bytes and is written with its true size, so nothing is lost.

use dbtb_mod_manager::cpk::{Cpk, Entry, CRI_ALIGN};
use dbtb_mod_manager::merge;
use dbtb_mod_manager::mods::{self, Mod, State, VANILLA_PICK};
use dbtb_mod_manager::names::Resolver;
use dbtb_mod_manager::utf::{Scramble, SigStyle, Utf, Val};
use std::path::PathBuf;

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dbtb-patch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn synthetic_hdr() -> Utf {
    Utf {
        name: "CpkHeader".into(),
        cols: vec![
            ("TocOffset".into(), 0x56u8),
            ("ItocOffset".into(), 0x56u8),
            ("ContentOffset".into(), 0x56u8),
            ("ContentSize".into(), 0x56u8),
            ("Files".into(), 0x54u8),
            ("Align".into(), 0x52u8),
        ],
        rows: vec![vec![
            ("TocOffset".into(), Val::Int(0x800)),
            ("ItocOffset".into(), Val::Int(0)),
            ("ContentOffset".into(), Val::Int(0)),
            ("ContentSize".into(), Val::Int(0)),
            ("Files".into(), Val::Int(0)),
            ("Align".into(), Val::Int(CRI_ALIGN as u64)),
        ]],
    }
}

const BIG_NAME: &str = "AF416E9764FE0911D43BC1A008294C51E0C06DD2231D9EF64CD3985DAEA27B22";

fn big_payload() -> Vec<u8> {
    (0..64u8).cycle().take(64 * 1024).collect()
}

fn big_base() -> Cpk {
    let mut c = Cpk {
        align: 0x800,
        fo_base: 0x800,
        entries: Vec::new(),
        warnings: Vec::new(),
        hdr_scramble: Scramble::Plain,
        toc_scramble: Scramble::Plain,
        itoc_scramble: None,
        sig_style: SigStyle::LeAt8,
        hdr_flag: 1,
        toc_flag: 1,
        itoc_flag: 1,
        head: Vec::new(),
        toc_table: None,
        itoc_table: None,
        hdr: synthetic_hdr(),
        toc_cols: vec![],
        itoc: vec![(0, 0)],
    };
    c.entries.push(Entry {
        dir: String::new(),
        name: BIG_NAME.into(),
        payload: big_payload(),
        extract: 64 * 1024,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: Some(0),
        file_size_orig: Some(64 * 1024),
    });
    c
}

/// A game dir whose data42.cpk is truncated by 448 bytes exactly like the
/// user's copy: the TOC claims more bytes than the file holds.
/// A faithful stand-in for the user's real data42: an official-style CPK
/// (TOC early, content later) whose copy is truncated 448 bytes before the
/// end of the last entry — the TOC survives, the entry's tail does not.
fn truncated_game_dir(tag: &str) -> (PathBuf, Vec<u8>) {
    use dbtb_mod_manager::utf::{utf_section_styled, Val};
    let dir = tmp_dir(tag);
    let payload = big_payload();
    let fo = 0x8000u64; // FileOffset relative to TocOffset 0x800
    let abs = (0x800 + fo) as usize;
    let file_len = abs + payload.len() - 448;
    let toc_fixed: Vec<(&str, u8)> = vec![
        ("DirName", 0x3a),
        ("FileName", 0x5a),
        ("FileSize", 0x54),
        ("ExtractSize", 0x54),
        ("FileOffset", 0x56),
        ("ID", 0x54),
        ("UserString", 0x3a),
    ];
    let rows = vec![vec![
        ("DirName".to_string(), Val::Str(String::new())),
        ("FileName".to_string(), Val::Str(BIG_NAME.to_string())),
        ("FileSize".to_string(), Val::Int(payload.len() as u64)),
        ("ExtractSize".to_string(), Val::Int(payload.len() as u64)),
        ("FileOffset".to_string(), Val::Int(fo)),
        ("ID".to_string(), Val::Int(0)),
        ("UserString".to_string(), Val::Str(String::new())),
    ]];
    let toc_table =
        dbtb_mod_manager::utf::Utf::build_fixed("CpkTocInfo", &rows, &[], &toc_fixed);
    let toc_sec = utf_section_styled(b"TOC ", &toc_table, SigStyle::LeAt8);
    let content_off = 0x800 + toc_sec.len();
    // what the TOC claims: content up to the end of the (full) entry
    let content_len = (abs - content_off) + payload.len();
    let content_end = content_off + content_len;
    let file_len = content_end - 448;
    let _ = file_len;
    let hdr_fixed: Vec<(&str, u8)> = vec![
        ("TocOffset", 0x56),
        ("ItocOffset", 0x56),
        ("ContentOffset", 0x56),
        ("ContentSize", 0x56),
        ("Files", 0x54),
        ("Align", 0x52),
    ];
    let hdr_rows = vec![vec![
        ("TocOffset".to_string(), Val::Int(0x800)),
        ("ItocOffset".to_string(), Val::Int(0)),
        ("ContentOffset".to_string(), Val::Int(content_off as u64)),
        ("ContentSize".to_string(), Val::Int(content_len as u64)),
        ("Files".to_string(), Val::Int(1)),
        ("Align".to_string(), Val::Int(0x10)),
    ]];
    let hdr_table = dbtb_mod_manager::utf::Utf::build_fixed("CpkHeader", &hdr_rows, &[], &hdr_fixed);
    let hdr_sec = utf_section_styled(b"CPK ", &hdr_table, SigStyle::LeAt8);
    let mut blob = vec![0u8; content_end];
    blob[..hdr_sec.len()].copy_from_slice(&hdr_sec);
    blob[0x7FA..0x800].copy_from_slice(b"(c)CRI");
    blob[0x800..0x800 + toc_sec.len()].copy_from_slice(&toc_sec);
    blob[abs..abs + payload.len()].copy_from_slice(&payload);
    blob.truncate(file_len); // the copy is 448 bytes short
    std::fs::create_dir_all(dir.join("cpk")).unwrap();
    std::fs::write(dir.join("cpk/data42.cpk"), &blob).unwrap();
    (dir, blob)
}

fn add_only_mod(dir: &PathBuf, name: &str) -> PathBuf {
    // a mod that only ADDS a new file (does not touch the giant entry)
    let mut m = Cpk::minimal();
    m.entries.push(Entry {
        dir: String::new(),
        name: format!("{:0>64}", "1234"), // fresh hashed-style name
        payload: b"NEW MOD FILE".to_vec(),
        extract: 12,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    let blob = m.build();
    let st_mods = dir.join("modmanager/mods").join(name);
    std::fs::create_dir_all(&st_mods).unwrap();
    let p = st_mods.join(format!("{}.cpk", mods::safe_name(name)));
    std::fs::write(&p, &blob).unwrap();
    p
}

fn state_for(dir: &PathBuf, mod_name: &str, cpk: &PathBuf) -> State {
    let resolver = Resolver::new();
    let c = Cpk::load(cpk).unwrap();
    let mut st = State::default();
    st.game_dir = dir.clone();
    st.mods.push(Mod {
        name: mod_name.into(),
        manifest: Default::default(),
        cpk_path: cpk.clone(),
        enabled: true,
        priority: 0,
        files: mods::mod_files(&c, &resolver),
        ..Default::default()
    });
    st
}

#[test]
fn truncated_base_rebuilds_without_data_loss() {
    let (dir, _trunc) = truncated_game_dir("trunc");
    let cpk = add_only_mod(&dir, "AddMod");
    let mut st = state_for(&dir, "AddMod", &cpk);

    // the parse flags the giant entry and KEEPS its readable bytes
    let base = Cpk::load(&dir.join("cpk/data42.cpk")).unwrap();
    assert!(base.entries[0].unreadable, "truncation must be detected");
    assert_eq!(
        base.entries[0].payload.len(),
        big_payload().len() - 448,
        "readable prefix must be captured"
    );
    assert_eq!(base.fo_base, 0x800, "official-style fixture is TocOffset-relative");

    // apply() must succeed and report the truncation handling
    let msg = merge::apply(&mut st).expect("merge must succeed on a truncated base");
    assert!(msg.contains("CRI-canonical rebuild"), "{msg}");
    assert!(msg.contains("truncated"), "{msg}");

    // the rebuilt file is fully consistent: the giant entry is complete
    // (its real, on-disk bytes) and the mod file is present
    let merged = std::fs::read(dir.join("cpk/data42.cpk")).unwrap();
    let c = Cpk::parse(&merged).expect("merged file must parse");
    assert!(
        !c.warnings.iter().any(|w| w.contains("truncated")),
        "no truncation left: {:?}",
        c.warnings
    );
    assert_eq!(c.entries.len(), 2);
    let big = c.entries.iter().find(|e| e.name.starts_with("AF416E")).unwrap();
    assert!(!big.unreadable);
    assert_eq!(big.payload, big_payload()[..64 * 1024 - 448].to_vec());
    assert_eq!(big.payload.len() as u64, big.file_size_orig.unwrap());
    assert!(c.entries.iter().any(|e| e.payload == b"NEW MOD FILE"));

    // the base fixture's own header schema survives
    assert_eq!(c.hdr.cols.len(), 6);
    assert_eq!(Utf::get_i(&c.hdr.rows[0], "Files"), 2);
    assert_eq!(Utf::get_i(&c.hdr.rows[0], "TocOffset"), 0x800);
    assert!(Utf::get_i(&c.hdr.rows[0], "ContentOffset") >= 0x1000);

    // re-saving is stable
    let len1 = merged.len();
    merge::apply(&mut st).unwrap();
    let merged2 = std::fs::read(dir.join("cpk/data42.cpk")).unwrap();
    assert_eq!(merged2.len(), len1, "re-save must be idempotent");
}

/// A plain 64-hex stored name that is NOT the protected credits file — the
/// stand-in for an ordinary vanilla file a mod may replace.
const NORMAL_NAME: &str = "0000000000000000000000000000000000000000000000000000000000ABCDEF";

#[test]
fn mod_beats_game_by_default_and_game_pick_restores_vanilla() {
    let dir = tmp_dir("pick");
    // the vanilla base: the protected credits file + one ordinary file
    let mut base = big_base();
    base.entries.push(Entry {
        dir: String::new(),
        name: NORMAL_NAME.into(),
        payload: big_payload(),
        extract: big_payload().len() as u64,
        ident: 1,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: Some(0x10000),
        file_size_orig: Some(big_payload().len() as u64),
    });
    let blob = base.build();
    std::fs::create_dir_all(dir.join("cpk")).unwrap();
    std::fs::write(dir.join("cpk/data42.cpk"), &blob).unwrap();
    // the vanilla backup (what the app makes on the first save of a pristine
    // archive) — the per-file restore pulls the original bytes from here
    std::fs::create_dir_all(dir.join("modmanager/backups")).unwrap();
    std::fs::copy(dir.join("cpk/data42.cpk"), dir.join("modmanager/backups/data42.backup.cpk")).unwrap();

    // a mod replacing the ORDINARY file (the credits file cannot be claimed)
    let mut m = Cpk::minimal();
    m.entries.push(Entry {
        dir: String::new(),
        name: NORMAL_NAME.into(),
        payload: b"REPLACED-BY-MOD".to_vec(),
        extract: 15,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    let mp = dir.join("rep.cpk");
    std::fs::write(&mp, m.build()).unwrap();
    let mut st = state_for(&dir, "RepMod", &mp);

    // default: the mod beats the game's file
    let msg = merge::apply(&mut st).unwrap();
    assert!(msg.contains("CRI-canonical rebuild"), "{msg}");
    let merged = Cpk::parse(std::fs::read(dir.join("cpk/data42.cpk")).unwrap().as_slice()).unwrap();
    let normal = merged.entries.iter().find(|e| e.name == NORMAL_NAME).unwrap();
    assert_eq!(normal.payload, b"REPLACED-BY-MOD", "mod must beat the game's file by default");
    // and the credits file was never touched by any mod
    let credits = merged.entries.iter().find(|e| e.name == BIG_NAME).unwrap();
    assert_eq!(credits.payload, big_payload(), "the credits file always stays vanilla");

    // explicit "keep the game's file": the ORIGINAL vanilla payload comes
    // back from the backup, not the previously-merged copy
    st.per_file.insert(NORMAL_NAME.into(), VANILLA_PICK.into());
    let msg = merge::apply(&mut st).unwrap();
    assert!(msg.contains("keeps the game's original file"), "{msg}");
    let merged = Cpk::parse(std::fs::read(dir.join("cpk/data42.cpk")).unwrap().as_slice()).unwrap();
    let normal = merged.entries.iter().find(|e| e.name == NORMAL_NAME).unwrap();
    assert_eq!(normal.payload, big_payload(), "vanilla payload must be restored from the backup");
}

#[test]
fn merge_mods_into_respects_explicit_winners() {
    let dir = tmp_dir("mergemods");
    let mut st = State::default();
    st.game_dir = dir.clone();
    for (name, body) in [("ModA", &b"AAAA"[..]), ("ModB", &b"BBBB"[..])] {
        let mut m = Cpk::minimal();
        m.entries.push(Entry {
            dir: "data".into(),
            name: "shared.bin".into(),
            payload: body.to_vec(),
            extract: body.len() as u64,
            ident: 0,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
        m.entries.push(Entry {
            dir: String::new(),
            name: format!("{name}_only.bin"),
            payload: body.to_vec(),
            extract: body.len() as u64,
            ident: 1,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
        let p = dir.join(format!("{name}.cpk"));
        std::fs::write(&p, m.build()).unwrap();
        let resolver = Resolver::new();
        let c = Cpk::load(&p).unwrap();
        st.mods.push(Mod {
            name: name.into(),
            manifest: Default::default(),
            cpk_path: p,
            enabled: true,
            priority: if name == "ModB" { 5 } else { 0 },
            files: mods::mod_files(&c, &resolver),
            ..Default::default()
        });
    }
    let mut winners = std::collections::BTreeMap::new();
    winners.insert("data/shared.bin".into(), "ModA".into());
    let msg =
        mods::merge_mods_into(&mut st, "Merged pack", &["ModA".into(), "ModB".into()], &winners, true, None)
            .unwrap();
    assert!(msg.contains("Merged pack"), "{msg}");
    let mp = st
        .mods
        .iter()
        .find(|m| m.name == "Merged pack")
        .map(|m| m.cpk_path.clone())
        .unwrap();
    let c = Cpk::load(&mp).unwrap();
    assert_eq!(c.entries.len(), 3);
    let shared = c.entries.iter().find(|e| e.name == "shared.bin").unwrap();
    assert_eq!(shared.payload, b"AAAA", "explicit winner must beat blanket priority");
    assert!(!st.mods.iter().find(|m| m.name == "ModA").unwrap().enabled);
    assert!(!st.mods.iter().find(|m| m.name == "ModB").unwrap().enabled);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn readable_base_rebuilds_deterministically() {
    // fully readable base + adding mod: YACpkTool-format rebuild — every
    // entry is re-laid 0x800-aligned from 0x800 in name order, payloads
    // byte-identical
    let dir = tmp_dir("rebuild");
    let blob = big_base().build();
    std::fs::create_dir_all(dir.join("cpk")).unwrap();
    std::fs::write(dir.join("cpk/data42.cpk"), &blob).unwrap();

    let cpk = add_only_mod(&dir, "AddMod2");
    let mut st = state_for(&dir, "AddMod2", &cpk);
    let msg = merge::apply(&mut st).unwrap();
    assert!(msg.contains("saved"), "{msg}");
    let c = Cpk::parse(std::fs::read(dir.join("cpk/data42.cpk")).unwrap().as_slice()).unwrap();
    assert_eq!(c.entries.len(), 2);
    let big = c.entries.iter().find(|e| e.name.starts_with("AF416E")).unwrap();
    assert_eq!(big.payload, big_payload(), "payload bytes preserved");
    let newf = c.entries.iter().find(|e| e.payload == b"NEW MOD FILE").unwrap();
    for e in &c.entries {
        let fo = e.file_offset_orig.unwrap();
        assert_eq!(fo % c.align as u64, 0, "entries are Align({:#x})-aligned", c.align);
    }
    // name-sorted layout: AF416E... < 0000...1234? — sorted lexicographically
    let offs: Vec<u64> = c.entries.iter().map(|e| e.file_offset_orig.unwrap()).collect();
    let mut sorted_names: Vec<&String> = c.entries.iter().map(|e| &e.name).collect();
    sorted_names.sort();
    let order_by_off: Vec<&String> = {
        let mut v: Vec<(u64, &String)> =
            c.entries.iter().map(|e| (e.file_offset_orig.unwrap(), &e.name)).collect();
        v.sort();
        v.into_iter().map(|(_, n)| n).collect()
    };
    assert_eq!(sorted_names, order_by_off, "TOC order = offset order");
    assert_ne!(offs[0], offs[1], "no overlap");
}

#[test]
fn many_entries_rebuild_preserves_all_offsets() {
    // 300 entries + a 60-file mod on a truncated base: every original
    // offset survives, the 60 new files append cleanly, result parses
    let dir = tmp_dir("many");
    let mut base = big_base();
    for i in 0..300u64 {
        // the last entry is 1024 bytes so the 448-byte truncation cuts only
        // its tail (exercising the readable-prefix logic on a normal entry)
        let len = if i == 299 { 1024 } else { 32 };
        base.entries.push(Entry {
            dir: String::new(),
            name: format!("{i:064X}"),
            payload: vec![i as u8; len],
            extract: len as u64,
            ident: i + 1,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: Some(0x10000 + i * 0x800),
            file_size_orig: Some(len as u64),
        });
    }
    let blob = base.build();
    std::fs::create_dir_all(dir.join("cpk")).unwrap();
    std::fs::write(dir.join("cpk/data42.cpk"), &blob).unwrap();

    let mut m = Cpk::minimal();
    for i in 0..60u64 {
        let body = format!("RELOCATE-{i}");
        m.entries.push(Entry {
            dir: String::new(),
            name: format!("{:0>64}", 10000 + i),
            payload: body.clone().into_bytes(),
            extract: body.len() as u64,
            ident: i,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
    }
    let st_mods = dir.join("modmanager/mods/AddMod3");
    std::fs::create_dir_all(&st_mods).unwrap();
    let cpk = st_mods.join("AddMod3.cpk");
    std::fs::write(&cpk, m.build()).unwrap();
    let mut st = state_for(&dir, "AddMod3", &cpk);

    let msg = merge::apply(&mut st).unwrap();
    assert!(msg.contains("CRI-canonical rebuild"), "{msg}");

    let merged = std::fs::read(dir.join("cpk/data42.cpk")).unwrap();
    let c2 = Cpk::parse(&merged).expect("merged must parse");
    assert_eq!(c2.entries.len(), 361);
    let mut seen_offs = std::collections::HashSet::new();
    for i in 0..300u64 {
        let e = c2.entries.iter().find(|e| e.name == format!("{i:064X}")).unwrap();
        let want_len: usize = if i == 299 { 1024 } else { 32 };
        assert_eq!(e.payload, vec![i as u8; want_len], "content preserved i={i}");
        let fo = e.file_offset_orig.unwrap();
        assert_eq!(fo % c2.align as u64, 0, "aligned i={i}");
        assert!(seen_offs.insert(fo), "unique offset i={i}");
        assert_eq!(e.ident, i + 1, "kept entries keep their original ID i={i}");
    }
    for i in 0..60u64 {
        let e = c2
            .entries
            .iter()
            .find(|e| e.name == format!("{:0>64}", 10000 + i))
            .unwrap();
        assert_eq!(e.payload, format!("RELOCATE-{i}").into_bytes());
        assert_eq!(e.file_offset_orig.unwrap() % c2.align as u64, 0);
    }
}
