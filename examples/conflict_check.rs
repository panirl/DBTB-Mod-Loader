//! Reproduces the two-mod conflict scenario end to end with real data:
//! vanilla archives + two mods that share the three unit tables.
//!
//! Usage: cargo run --release --example conflict_check -- <game-archive-dir> <samples-dir>

use dbtb_mod_manager::cpk::{Cpk, Entry, CREDITS_STORED_NAME};
use dbtb_mod_manager::merge::plan;
use dbtb_mod_manager::mods::{Mod, State};
use std::path::{Path, PathBuf};

const CPMP: &str = "41024E61EFE2CF8275BF7D686EBFBA964C7B44AD1288E7BD2D1443FD72849CC3";
const CPL: &str = "56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1";
const CPTL: &str = "BD439B3640ED81784C0B6CCF33F75AD4C7A96D70A39081356D21605DEC5CD20B";

fn main() {
    let arch_dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "/home/z/my-project/upload".into()));
    let samples = PathBuf::from(std::env::args().nth(2).unwrap_or_else(|| "/home/z/my-project/upload/Files_extracted".into()));

    // 1. fake game dir with the real vanilla archives
    let dir = std::env::temp_dir().join(format!("dbtb-conflict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("cpk")).unwrap();
    for a in ["data14.cpk", "data40.cpk"] {
        std::fs::copy(arch_dir.join(a), dir.join("cpk").join(a)).unwrap();
    }
    // vanilla data42: credits only
    let mut v42 = Cpk::minimal();
    v42.entries.push(Entry {
        dir: String::new(), name: CREDITS_STORED_NAME.into(),
        payload: b"VANILLA-CREDITS".to_vec(), extract: 15, ident: 0, source: None,
        unreadable: false, compressed: false, file_offset_orig: None, file_size_orig: None,
    });
    std::fs::write(dir.join("cpk").join("data42.cpk"), v42.build()).unwrap();

    // 2. two mods from the real samples
    let mut st = State::default();
    st.game_dir = dir.clone();
    st.vanilla_size = 0;
    for (n, set) in [("ModA", "1"), ("ModB", "2")] {
        let mut c = Cpk::minimal();
        let mut files = Vec::new();
        let resolver = dbtb_mod_manager::names::Resolver::new();
        for h in [CPMP, CPL, CPTL] {
            let p = samples.join("Files").join(set).join(h);
            let bytes = std::fs::read(&p).unwrap_or_else(|_| panic!("missing {p:?}"));
            c.entries.push(Entry {
                dir: String::new(), name: h.into(), payload: bytes, extract: 0,
                ident: 0, source: None, unreadable: false, compressed: false,
                file_offset_orig: None, file_size_orig: None,
            });
            let (rk, _) = resolver.resolve(h, 0);
            files.push(rk);
        }
        // a distinct per-mod file too
        let own = format!("data/mods/{n}/own.bin");
        let hashed = dbtb_mod_manager::names::hash_path(&own);
        c.entries.push(Entry {
            dir: String::new(), name: hashed.clone(), payload: n.as_bytes().to_vec(),
            extract: n.len() as u64, ident: 0, source: None, unreadable: false,
            compressed: false, file_offset_orig: None, file_size_orig: None,
        });
        files.push(hashed.clone());
        let cpk_path = dir.join("modmanager").join("mods").join(format!("{n}.cpk"));
        std::fs::create_dir_all(cpk_path.parent().unwrap()).unwrap();
        std::fs::write(&cpk_path, c.build()).unwrap();
        st.mods.push(Mod {
            name: n.into(), manifest: Default::default(), cpk_path,
            enabled: true, priority: 0, files, ..Default::default()
        });
    }

    // 3. vanilla tables reachable? (find_vanilla scans the archives)
    for p in dbtb_mod_manager::unitdata::UNIT_PATHS {
        match dbtb_mod_manager::vanilla::find_vanilla(&dir, p) {
            Ok(Some(b)) => println!("vanilla {}: {} bytes", p.rsplit('/').next().unwrap(), b.len()),
            Ok(None) => println!("vanilla {}: NOT FOUND", p),
            Err(e) => println!("vanilla {}: ERR {e}", p),
        }
    }

    // 4. plan
    let base = Cpk::load(&dir.join("cpk").join("data42.cpk")).unwrap();
    let pl = plan(&base, &st);
    println!("\nplan: {} entries, added {} replaced {} removed {}", pl.entries.len(), pl.added, pl.replaced, pl.removed);
    for w in &pl.warnings { println!("  warn: {w}"); }
    // duplicate stored names / resolved keys?
    let resolver = dbtb_mod_manager::names::Resolver::new();
    let mut seen: std::collections::BTreeMap<String, usize> = Default::default();
    for e in &pl.entries {
        let (k, _) = resolver.resolve(&e.key(), e.ident);
        *seen.entry(k).or_default() += 1;
    }
    let dups: Vec<_> = seen.iter().filter(|(_, c)| **c > 1).collect();
    println!("duplicate resolved keys: {}", if dups.is_empty() { "none".into() } else { format!("{dups:?}") });
    let mut snames: std::collections::BTreeMap<String, usize> = Default::default();
    for e in &pl.entries { *snames.entry(e.name.to_uppercase()).or_default() += 1; }
    let sdups: Vec<_> = snames.iter().filter(|(_, c)| **c > 1).collect();
    println!("duplicate stored names: {}", if sdups.is_empty() { "none".into() } else { format!("{sdups:?}") });

    // 5. the merged tables parse + layout check vs vanilla
    for h in [CPMP, CPL, CPTL] {
        if let Some(e) = pl.entries.iter().find(|e| e.name.to_uppercase() == h) {
            match dbtb_mod_manager::unitdata::UdFile::parse(e.payload.clone()) {
                Ok(f) => {
                    let d = &e.payload;
                    let count = f.count();
                    let min_off2 = f.entries.iter().map(|x| x.off2).min().unwrap_or(0) as usize;
                    let tail = f.entries.iter().filter(|x| x.fields > 0 && (x.off1 as usize) >= min_off2).count();
                    // tail pairs still adjacent? (off2 == off1 + fields*8)
                    let pairs_ok = f.entries.iter()
                        .filter(|x| x.fields > 0 && (x.off1 as usize) >= min_off2)
                        .all(|x| x.off2 == x.off1 + x.fields * 8);
                    println!("merged {} ({}): {} entries, min_off2={min_off2:#x}, tail entries={tail}, tail pairs intact={pairs_ok}, file len={:#x}",
                        h[..8].to_lowercase(), if e.compressed { "compressed" } else { "raw" }, count, d.len());
                }
                Err(err) => println!("merged {}: DOES NOT PARSE: {err}", h[..8].to_lowercase()),
            }
        } else {
            println!("merged {}: MISSING from plan", h[..8].to_lowercase());
        }
    }

    // 6. build the final archive and re-parse it
    let mut merged = Cpk::default_like(&base);
    for e in pl.entries.iter() { merged.entries.push(e.clone()); }
    let blob = merged.build();
    println!("\nfinal data42: {} bytes", blob.len());
    match Cpk::parse(&blob) {
        Ok(c2) => {
            println!("re-parse: {} entries", c2.entries.len());
            let mut names: Vec<String> = c2.entries.iter().map(|e| e.name.to_uppercase()).collect();
            let n0 = names.len();
            names.sort(); names.dedup();
            println!("unique stored names: {}/{}", names.len(), n0);
            let mut ids: Vec<u64> = c2.entries.iter().map(|e| e.ident).collect();
            ids.sort(); ids.dedup();
            println!("unique ids: {}/{}", ids.len(), c2.entries.len());
        }
        Err(e) => println!("RE-PARSE FAILED: {e}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
