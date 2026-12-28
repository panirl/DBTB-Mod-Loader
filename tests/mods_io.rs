//! Integration tests for the new mod-import/export paths: bare .cpk/.pak
//! files, cpk-only zips, the zip writer and the mod exporter.

use dbtb_mod_manager::cpk::{Cpk, Entry};
use dbtb_mod_manager::mods::{self, Mod, State};
use std::path::PathBuf;

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "dbtb-test-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn tiny_cpk(name: &str, payload: &[u8]) -> Vec<u8> {
    let mut c = Cpk::default_like(&Cpk {
        align: 0x800,
                fo_base: 0x800,
        entries: Vec::new(),
        warnings: Vec::new(),
        hdr_scramble: dbtb_mod_manager::utf::Scramble::Plain,
        toc_scramble: dbtb_mod_manager::utf::Scramble::Plain,
        itoc_scramble: None,
        sig_style: dbtb_mod_manager::utf::SigStyle::LeAt8,
        hdr_flag: 1,
        toc_flag: 1,
        itoc_flag: 1,
        head: Vec::new(),
        toc_table: None,
        itoc_table: None,
        hdr: dbtb_mod_manager::utf::Utf {
            name: "CpkHeader".into(),
            cols: vec![
                ("TocOffset".into(), 0x56),
                ("ContentOffset".into(), 0x56),
                ("ContentSize".into(), 0x56),
                ("Files".into(), 0x54),
                ("Align".into(), 0x52),
            ],
            rows: vec![vec![
                ("TocOffset".into(), dbtb_mod_manager::utf::Val::Int(0x800)),
                ("ContentOffset".into(), dbtb_mod_manager::utf::Val::Int(0)),
                ("ContentSize".into(), dbtb_mod_manager::utf::Val::Int(0)),
                ("Files".into(), dbtb_mod_manager::utf::Val::Int(0)),
                ("Align".into(), dbtb_mod_manager::utf::Val::Int(0x800)),
            ]],
        },
        toc_cols: vec![],
        itoc: vec![],
    });
    c.entries.push(Entry {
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
    });
    c.build()
}

fn fresh_state(dir: &std::path::Path) -> State {
    let mut st = State::default();
    st.game_dir = dir.to_path_buf();
    st
}

#[test]
fn import_bare_cpk_creates_mod() {
    let work = tmp_dir("bare-cpk");
    let cpk = tiny_cpk("data/char/new_face.bin", b"HELLO");
    let cpk_path = work.join("MyCoolMod.cpk");
    std::fs::write(&cpk_path, &cpk).unwrap();
    let mut st = fresh_state(&work);
    let msg = mods::import_path(&mut st, &cpk_path).unwrap();
    assert!(msg.contains("MyCoolMod"), "{msg}");
    assert_eq!(st.mods.len(), 1);
    let m = &st.mods[0];
    assert_eq!(m.name, "MyCoolMod");
    assert_eq!(m.files, vec!["data/char/new_face.bin".to_string()]);
    assert!(!m.enabled);
    // the manifest was auto-generated and persisted
    let txt = std::fs::read_to_string(st.mod_dir("MyCoolMod").join("mod.txt")).unwrap();
    assert!(txt.contains("name=MyCoolMod"));
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn import_bare_pak_same_as_cpk() {
    let work = tmp_dir("bare-pak");
    let pak = tiny_cpk("x.bin", b"PAKDATA");
    let pak_path = work.join("PakMod.pak");
    std::fs::write(&pak_path, &pak).unwrap();
    let mut st = fresh_state(&work);
    mods::import_path(&mut st, &pak_path).unwrap();
    assert_eq!(st.mods.len(), 1);
    assert_eq!(st.mods[0].name, "PakMod");
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn import_zip_without_manifest_autogenerates() {
    let work = tmp_dir("zip-nomanifest");
    let cpk = tiny_cpk("data/emotes/idle.bac", b"ZIPMOD");
    let blob = dbtb_mod_manager::ziprd::write_zip(&[
        ("MyZippedMod.cpk".into(), cpk),
        ("readme.txt".into(), b"this is not a manifest".to_vec()),
    ]);
    let zip_path = work.join("mod.zip");
    std::fs::write(&zip_path, &blob).unwrap();
    let mut st = fresh_state(&work);
    let msg = mods::import_path(&mut st, &zip_path).unwrap();
    assert!(msg.contains("MyZippedMod"), "{msg}");
    // the readme.txt has no '=' lines -> not treated as a manifest
    let txt = std::fs::read_to_string(st.mod_dir("MyZippedMod").join("mod.txt")).unwrap();
    assert!(txt.contains("name=MyZippedMod"));
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn import_folder_with_pak_and_manifest() {
    let work = tmp_dir("folder-pak");
    let src = work.join("TheMod");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("mod.cpk"), tiny_cpk("a.bin", b"FOLDER")).unwrap();
    std::fs::write(src.join("mod.txt"), "name=FancyName\nversion=2.0\n").unwrap();
    let mut st = fresh_state(&work);
    mods::import_path(&mut st, &src).unwrap();
    assert_eq!(st.mods[0].name, "FancyName");
    assert_eq!(st.mods[0].manifest.get("version").unwrap(), "2.0");
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn export_mod_as_zip_and_folder_round_trip() {
    let work = tmp_dir("export");
    let cpk = tiny_cpk("data/x.bin", b"EXPORT-ME");
    let cpk_path = work.join("Exporter.cpk");
    std::fs::write(&cpk_path, &cpk).unwrap();
    let mut st = fresh_state(&work);
    mods::import_path(&mut st, &cpk_path).unwrap();

    // editable metadata, as the GUI editor would produce
    let mut manifest = st.mods[0].manifest.clone();
    manifest.insert("name".into(), "Exporter".into());
    manifest.insert("version".into(), "3.1".into());
    manifest.insert("author".into(), "tester".into());
    manifest.insert("description".into(), "round trip test".into());

    // as zip
    let zip_dest = work.join("exported.zip");
    let msg = mods::export_mod(&st, "Exporter", &manifest, &zip_dest, true, "cpk").unwrap();
    assert!(msg.contains("exported.zip"), "{msg}");
    let entries = dbtb_mod_manager::ziprd::read_zip(&std::fs::read(&zip_dest).unwrap()).unwrap();
    assert!(entries.iter().any(|e| e.name == "mod.txt"));
    let payload = entries
        .iter()
        .find(|e| e.name == "Exporter.cpk")
        .expect("cpk payload in zip");
    let c = Cpk::parse(&payload.data).unwrap();
    assert_eq!(c.entries[0].payload, b"EXPORT-ME");
    let txt = entries.iter().find(|e| e.name == "mod.txt").unwrap();
    let txt = String::from_utf8_lossy(&txt.data).into_owned();
    assert!(txt.contains("name=Exporter") && txt.contains("version=3.1"));

    // as folder with .pak payload
    let folder_dest = work.join("out_folder");
    let msg = mods::export_mod(&st, "Exporter", &manifest, &folder_dest, false, "pak").unwrap();
    assert!(msg.contains("out_folder"), "{msg}");
    let pak = folder_dest.join("Exporter.pak");
    assert!(pak.exists());
    let c = Cpk::load(&pak).unwrap();
    assert_eq!(c.entries[0].payload, b"EXPORT-ME");
    assert!(folder_dest.join("mod.txt").exists());
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn zip_writer_round_trip_deflate_reader() {
    let members = vec![
        ("mod.txt".to_string(), b"name=Z\n".to_vec()),
        ("a.bin".to_string(), vec![7u8; 5000]),
    ];
    let blob = dbtb_mod_manager::ziprd::write_zip(&members);
    let read = dbtb_mod_manager::ziprd::read_zip(&blob).unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].name, "mod.txt");
    assert_eq!(read[0].data, b"name=Z\n");
    assert_eq!(read[1].data, vec![7u8; 5000]);
}

#[test]
fn scramble_mode_recorded_and_reused() {
    // the writer emits plain tables (YACpkTool style) and the parse records
    // whatever conventions a file uses — rebuilt files round-trip as-is
    let blob = tiny_cpk("a.bin", b"DATA");
    let c = Cpk::parse(&blob).unwrap();
    assert_eq!(c.hdr_scramble, dbtb_mod_manager::utf::Scramble::Plain);
    assert_eq!(c.toc_scramble, dbtb_mod_manager::utf::Scramble::Plain);
    assert_eq!(c.sig_style, dbtb_mod_manager::utf::SigStyle::LeAt8);
    let rebuilt = c.build();
    let c2 = Cpk::parse(&rebuilt).unwrap();
    assert_eq!(c2.hdr_scramble, dbtb_mod_manager::utf::Scramble::Plain);
    assert_eq!(c2.sig_style, dbtb_mod_manager::utf::SigStyle::LeAt8);
    assert_eq!(c2.entries[0].payload, b"DATA");
}

// ------------------------------------------------- mergemods union regression
//
// A merge of a 92-file mod and a 2-file mod once produced 20 files: the
// winner map was keyed by RESOLVED file keys while the union loop matched
// RAW stored names (64-hex), so every entry whose hash resolved to a real
// path was silently dropped. The union must be keyed on resolved keys.

/// The first `n` unique (hash, path) pairs from the bundled database.
fn crate_name_pairs(n: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (h, p) in dbtb_mod_manager::names::all_pairs() {
        if seen.insert(h.clone()) {
            out.push((h, p));
            if out.len() == n {
                break;
            }
        }
    }
    out
}

#[test]
fn merge_mods_union_keeps_every_file() {
    let work = tmp_dir("merge-union");
    let st0 = fresh_state(&work);
    let _ = &st0;

    let pairs = crate_name_pairs(91);
    // mod A: 90 hashed + 2 raw = 92 files
    let a_hashed: Vec<String> = pairs[..90].iter().map(|(h, _)| h.clone()).collect();
    let a_blob = {
        let mut c = Cpk::default_like(&Cpk::minimal());
        for (i, h) in a_hashed.iter().enumerate() {
            c.entries.push(Entry {
                dir: String::new(),
                name: h.clone(),
                payload: format!("PAN-hash-{i}").into_bytes(),
                extract: format!("PAN-hash-{i}").len() as u64,
                ident: i as u64,
                source: None,
                unreadable: false,
                compressed: false,
                file_offset_orig: None,
                file_size_orig: None,
            });
        }
        for (j, r) in ["data/mergedtest/extra0.bin", "data/mergedtest/extra1.bin"]
            .iter()
            .enumerate()
        {
            c.entries.push(Entry {
                dir: String::new(),
                name: (*r).to_string(),
                payload: format!("PAN-raw-{j}").into_bytes(),
                extract: format!("PAN-raw-{j}").len() as u64,
                ident: (90 + j) as u64,
                source: None,
                unreadable: false,
                compressed: false,
                file_offset_orig: None,
                file_size_orig: None,
            });
        }
        c.build()
    };
    // mod B: 2 files — one SHARED hashed key (payload differs) + one raw
    let shared_hash = a_hashed[7].clone();
    let b_blob = {
        let mut c = Cpk::default_like(&Cpk::minimal());
        c.entries.push(Entry {
            dir: String::new(),
            name: shared_hash.clone(),
            payload: b"VOICE-WINS".to_vec(),
            extract: 10,
            ident: 0,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
        c.entries.push(Entry {
            dir: String::new(),
            name: "data/mergedtest/voice_extra.bin".to_string(),
            payload: b"VOICE-EXTRA".to_vec(),
            extract: 11,
            ident: 1,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
        c.build()
    };
    std::fs::create_dir_all(work.join("Pan")).unwrap();
    std::fs::create_dir_all(work.join("Voice")).unwrap();
    std::fs::write(work.join("Pan").join("Pan.cpk"), &a_blob).unwrap();
    std::fs::write(work.join("Voice").join("Voice.cpk"), &b_blob).unwrap();

    let mut st = fresh_state(&work);
    let mut manifest = std::collections::BTreeMap::new();
    manifest.insert("name".to_string(), "Pan".to_string());
    st.mods.push(Mod {
        name: "Pan".into(),
        manifest: manifest.clone(),
        cpk_path: work.join("Pan").join("Pan.cpk"),
        enabled: true,
        priority: 3,
        files: Vec::new(),
    });
    manifest.insert("name".to_string(), "Voice".to_string());
    st.mods.push(Mod {
        name: "Voice".into(),
        manifest,
        cpk_path: work.join("Voice").join("Voice.cpk"),
        enabled: true,
        priority: 6,
        files: Vec::new(),
    });

    let winners = std::collections::BTreeMap::new();
    let msg = dbtb_mod_manager::mods::merge_mods_into(&mut st, "Merged", &["Pan".into(), "Voice".into()], &winners, false, None)
        .unwrap();
    assert!(msg.contains("93 files"), "expected 93 files in the report: {msg}");

    let merged = st.mods.iter().find(|m| m.name == "Merged").unwrap();
    assert_eq!(merged.files.len(), 93, "union of 92 + 2 with one shared key");

    // the merged archive holds 93 entries and the SHARED key carries the
    // higher-priority mod's payload
    let c = Cpk::load(&merged.cpk_path).unwrap();
    assert_eq!(c.entries.len(), 93);
    let res = dbtb_mod_manager::names::Resolver::new();
    let shared_entry = c
        .entries
        .iter()
        .find(|e| res.resolve(&e.key(), e.ident).0 == pairs[7].1.clone())
        .expect("shared key present");
    assert_eq!(shared_entry.payload, b"VOICE-WINS");
    // the lower-priority mod's unique files all survived too
    for (j, r) in ["data/mergedtest/extra0.bin", "data/mergedtest/extra1.bin"].iter().enumerate() {
        let e = c.entries.iter().find(|e| e.name == *r).expect(r);
        assert_eq!(e.payload, format!("PAN-raw-{j}").into_bytes());
    }
}
