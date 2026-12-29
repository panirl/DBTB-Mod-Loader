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
fn export_import_keeps_multiline_metadata_and_images() {
    // A mod whose metadata matches what the GameBanana page shows —
    // description with line breaks, credits (key authors), splash art and
    // screenshots. Export → upload → download → import must keep all of it.
    let work = tmp_dir("gb-roundtrip");
    let cpk = tiny_cpk("data/x.bin", b"GBMOD");
    let cpk_path = work.join("GbMod.cpk");
    std::fs::write(&cpk_path, &cpk).unwrap();
    let mut st = fresh_state(&work);
    mods::import_path(&mut st, &cpk_path).unwrap();

    let description = "line one\n\nline three with = in it\nlast line";
    let mut manifest = st.mods[0].manifest.clone();
    manifest.insert("name".into(), "GbMod".into());
    manifest.insert("version".into(), "1.2".into());
    manifest.insert("author".into(), "uploader".into());
    manifest.insert("credits".into(), "uploader, key_author1, key_author2".into());
    manifest.insert("description".into(), description.into());
    manifest.insert("url".into(), "https://gamebanana.com/mods/123456".into());

    // the editor stored splash + screenshots in the mod folder
    let dir = st.mod_dir("GbMod");
    std::fs::create_dir_all(dir.join("screenshots")).unwrap();
    let splash_png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 73, 72, 68, 82, 1, 1, 1, 1,
    ];
    std::fs::write(dir.join("splash.png"), splash_png).unwrap();
    std::fs::write(dir.join("screenshots").join("shot_1.png"), b"fakepng1").unwrap();
    std::fs::write(dir.join("screenshots").join("shot_2.png"), b"fakepng2").unwrap();
    manifest.insert("splash".into(), "splash.png".into());
    manifest.insert(
        "screenshots".into(),
        "screenshots/shot_1.png;screenshots/shot_2.png".into(),
    );

    // export as a zip (what gets uploaded to GameBanana)
    let zip_dest = work.join("gbmod.zip");
    mods::export_mod(&st, "GbMod", &manifest, &zip_dest, true, "cpk").unwrap();

    // "download from GameBanana and install": a fresh state imports the zip
    let mut st2 = fresh_state(&work.join("fresh"));
    std::fs::create_dir_all(work.join("fresh")).unwrap();
    st2.game_dir = work.join("fresh");
    mods::import_path(&mut st2, &zip_dest).unwrap();
    assert_eq!(st2.mods.len(), 1);
    let m = &st2.mods[0];
    assert_eq!(m.manifest.get("author").unwrap(), "uploader");
    assert_eq!(
        m.manifest.get("credits").unwrap(),
        "uploader, key_author1, key_author2"
    );
    assert_eq!(m.manifest.get("description").unwrap(), description);
    assert_eq!(
        m.manifest.get("url").unwrap(),
        "https://gamebanana.com/mods/123456"
    );
    // the images travelled with the zip and were restored into the mod
    let d2 = st2.mod_dir("GbMod");
    assert!(d2.join("splash.png").exists());
    assert!(d2.join("screenshots").join("shot_1.png").exists());
    assert!(d2.join("screenshots").join("shot_2.png").exists());
    assert_eq!(
        m.manifest.get("screenshots").unwrap(),
        "screenshots/shot_1.png;screenshots/shot_2.png"
    );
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

/// A png with a 1×1 black pixel — small, real, decodable.
fn tiny_png() -> Vec<u8> {
    let img = image::DynamicImage::new_rgb8(1, 1);
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Export → import keeps every piece of metadata: author, credits,
/// description, splash art and screenshots (what GameBanana uploads need).
#[test]
fn export_import_round_trip_keeps_all_metadata() {
    let work = tmp_dir("meta-roundtrip");
    let cpk_path = work.join("MetaMod.cpk");
    std::fs::write(&cpk_path, tiny_cpk("data/meta/one.bin", b"META1")).unwrap();
    let mut st = fresh_state(&work);
    mods::import_path(&mut st, &cpk_path).unwrap();

    // edit metadata and attach a splash + two screenshots, like the editor
    let dir = st.mod_dir("MetaMod");
    let mut manifest = st.mods[0].manifest.clone();
    manifest.insert("name".into(), "MetaMod".into());
    manifest.insert("version".into(), "2.0".into());
    manifest.insert("author".into(), "PanIRL".into());
    manifest.insert("credits".into(), "TesterOne, TesterTwo".into());
    manifest.insert("description".into(), "full metadata round trip".into());
    let png = tiny_png();
    let stored = mods::store_images_into(
        &dir,
        vec![
            ("splash.png".into(), png.clone()),
            ("screenshot1.png".into(), png.clone()),
            ("screenshot2.png".into(), png.clone()),
        ],
        &mut manifest,
    );
    assert_eq!(stored, 3, "splash + two screenshots stored");
    st.mods[0].manifest = manifest.clone();
    mods::save_state(&st).unwrap();

    // export as a zip
    let zip_path = work.join("MetaMod.zip");
    mods::export_mod(&st, "MetaMod", &manifest, &zip_path, true, "cpk").unwrap();
    let entries = dbtb_mod_manager::ziprd::read_zip(&std::fs::read(&zip_path).unwrap()).unwrap();
    assert!(entries.iter().any(|e| e.name == "splash.png"));
    assert!(entries.iter().any(|e| e.name == "screenshots/shot_1.png"));
    assert!(entries.iter().any(|e| e.name == "screenshots/shot_2.png"));

    // import into a FRESH state: everything comes back
    let work2 = tmp_dir("meta-roundtrip2");
    let mut st2 = fresh_state(&work2);
    let msg = mods::import_path(&mut st2, &zip_path).unwrap();
    assert!(msg.contains("metadata image"), "{msg}");
    assert_eq!(st2.mods.len(), 1);
    let m = &st2.mods[0];
    assert_eq!(m.name, "MetaMod");
    assert_eq!(m.manifest.get("author").map(|s| s.as_str()), Some("PanIRL"));
    assert_eq!(
        m.manifest.get("credits").map(|s| s.as_str()),
        Some("TesterOne, TesterTwo")
    );
    assert_eq!(m.manifest.get("description").map(|s| s.as_str()), Some("full metadata round trip"));
    assert_eq!(m.manifest.get("splash").map(|s| s.as_str()), Some("splash.png"));
    let dir2 = st2.mod_dir("MetaMod");
    let splash = std::fs::read(dir2.join("splash.png")).unwrap();
    assert_eq!(splash, png, "splash bytes survive byte for byte");
    let shots = std::fs::read_dir(dir2.join("screenshots")).unwrap().count();
    assert_eq!(shots, 2, "both screenshots restored");
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&work2);
}

/// GameBanana-style installs: identifiers always win, descriptive fields only
/// fill what the package does not already carry.
#[test]
fn import_fill_semantics_for_gamebanana_metadata() {
    let work = tmp_dir("gb-fill");
    // a bare cpk (the typical GameBanana payload without mod.txt)
    let cpk_path = work.join("BareGb.cpk");
    std::fs::write(&cpk_path, tiny_cpk("data/gb/skin.bin", b"GBSKIN")).unwrap();
    let mut st = fresh_state(&work);
    let extra: Vec<(&str, String)> = vec![
        ("gb_id", "765436".to_string()),
        ("gb_version", "1.1".to_string()),
    ];
    let fill: Vec<(&str, String)> = vec![
        ("author", "PanIRL".to_string()),
        ("description", "site description".to_string()),
        ("credits", "Key Author".to_string()),
    ];
    let (name, n, imgs) = mods::import_path_meta(&mut st, &cpk_path, &extra, &fill, &[]).unwrap();
    assert_eq!(name, "BareGb");
    assert_eq!(n, 1);
    assert!(imgs.is_empty(), "no images supplied: {imgs}");
    let m = &st.mods[0];
    assert_eq!(m.manifest.get("gb_id").map(|s| s.as_str()), Some("765436"));
    assert_eq!(m.manifest.get("author").map(|s| s.as_str()), Some("PanIRL"));
    assert_eq!(m.manifest.get("description").map(|s| s.as_str()), Some("site description"));
    assert_eq!(m.manifest.get("credits").map(|s| s.as_str()), Some("Key Author"));

    // a package that already carries richer metadata keeps it: fill never
    // overwrites a non-empty value
    let rich_dir = work.join("RichMod");
    std::fs::create_dir_all(&rich_dir).unwrap();
    std::fs::write(rich_dir.join("rich.cpk"), tiny_cpk("data/gb/rich.bin", b"RICH")).unwrap();
    std::fs::write(
        rich_dir.join("mod.txt"),
        "name=RichMod\nauthor=PackageAuthor\ndescription=package description\n",
    )
    .unwrap();
    let (name2, _, _) =
        mods::import_path_meta(&mut st, &rich_dir, &extra, &fill, &[]).unwrap();
    assert_eq!(name2, "RichMod");
    let m2 = st.mods.iter().find(|m| m.name == "RichMod").unwrap();
    assert_eq!(m2.manifest.get("author").map(|s| s.as_str()), Some("PackageAuthor"));
    assert_eq!(
        m2.manifest.get("description").map(|s| s.as_str()),
        Some("package description")
    );
    // gb_* extras DO overwrite (they are identifiers, not descriptive text)
    assert_eq!(m2.manifest.get("gb_id").map(|s| s.as_str()), Some("765436"));
    let _ = std::fs::remove_dir_all(&work);
}

/// Caller-supplied metadata images (GameBanana previews) take precedence over
/// images inside the package, and a screenshot is promoted to splash when the
/// package carries no splash.
#[test]
fn caller_images_win_and_screenshot_promotes_to_splash() {
    let work = tmp_dir("img-precedence");
    let png_a = tiny_png();
    // a package with only a screenshot-named image
    let blob = dbtb_mod_manager::ziprd::write_zip(&[
        ("Pack.cpk".into(), tiny_cpk("data/pack/x.bin", b"PACK")),
        ("screenshot9.png".into(), png_a.clone()),
    ]);
    let zip_path = work.join("pack.zip");
    std::fs::write(&zip_path, &blob).unwrap();
    let mut st = fresh_state(&work);
    let caller_splash = tiny_png();
    let caller_shots = vec![(
        "splash.png".to_string(),
        caller_splash.clone(),
    )];
    let (_, _, imgs) =
        mods::import_path_meta(&mut st, &zip_path, &[], &[], &caller_shots).unwrap();
    assert!(imgs.contains("2 metadata image"), "1 caller splash + 1 package screenshot: {imgs}");
    let dir = st.mod_dir("Pack");
    let splash = std::fs::read(dir.join("splash.png")).unwrap();
    assert_eq!(splash, caller_splash, "the caller's splash wins");
    let shots = std::fs::read_dir(dir.join("screenshots")).unwrap().count();
    assert_eq!(shots, 1, "the package's screenshot is stored too");

    // without a caller image the package screenshot is promoted to splash
    let zip2 = work.join("pack2.zip");
    std::fs::write(&zip2, &blob).unwrap();
    let work2 = tmp_dir("img-precedence2");
    let mut st2 = fresh_state(&work2);
    mods::import_path(&mut st2, &zip2).unwrap();
    let dir2 = st2.mod_dir("Pack");
    assert!(dir2.join("splash.png").is_file(), "screenshot promoted to splash");
    assert_eq!(st2.mods[0].manifest.get("splash").map(|s| s.as_str()), Some("splash.png"));
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&work2);
}
