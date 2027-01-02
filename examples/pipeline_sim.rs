//! Reproduce the real save pipeline end-to-end with real mod CPKs (Pan-GT +
//! Mod-1/2/3) against a synthetic game dir that mirrors the user's folder
//! (official archives + the obsolete data40 experiment present).
//!
//! Usage: pipeline_sim <upload-dir> [scenario ...]
//! The upload dir must hold Pan-GT.cpk, Mod-1/2/3.cpk and Files_extracted/.

use dbtb_mod_manager::cpk::{Cpk, Entry, CREDITS_STORED_NAME};
use dbtb_mod_manager::merge;
use dbtb_mod_manager::mods::{Mod, State};
use dbtb_mod_manager::unitdata::UdFile;
use std::path::{Path, PathBuf};

const CPTL_HASH: &str = "BD439B3640ED81784C0B6CCF33F75AD4C7A96D70A39081356D21605DEC5CD20B";
const CPMP_HASH: &str = "41024E61EFE2CF8275BF7D686EBFBA964C7B44AD1288E7BD2D1443FD72849CC3";
const CPL_HASH: &str = "56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1";
const CPTL_PATH: &str = "data/Common/UnitData/CharaPartsList.cptl";
const CPMP_PATH: &str = "data/Common/UnitData/CharaPartsMaterialPresetList.cpmp";
const CPL_PATH: &str = "data/Common/UnitData/CharaPresetList.cpl";

struct Ctx {
    up: PathBuf,
}

impl Ctx {
    fn fx(&self, name: &str) -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap_or_else(|e| panic!("fixture {name}: {e}"))
    }
    fn up(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.up.join(name)).unwrap_or_else(|e| panic!("upload {name}: {e}"))
    }
}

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

fn setup_game_dir(ctx: &Ctx, dir: &Path, with_data40: bool) {
    let cpk = dir.join("cpk");
    std::fs::create_dir_all(&cpk).unwrap();
    std::fs::write(cpk.join("data21.cpk"), single_file_cpk(CPTL_HASH, ctx.fx("cptl_vanilla.bin"))).unwrap();
    std::fs::write(cpk.join("data22.cpk"), single_file_cpk(CPMP_HASH, ctx.fx("cpmp_vanilla.bin"))).unwrap();
    std::fs::write(
        cpk.join("data23.cpk"),
        single_file_cpk(
            CPL_HASH,
            ctx.up("Files_extracted/Files/4/56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1"),
        ),
    )
    .unwrap();
    std::fs::write(
        cpk.join("data42.cpk"),
        single_file_cpk(CREDITS_STORED_NAME, b"VANILLA-CREDITS-VIDEO".to_vec()),
    )
    .unwrap();
    if with_data40 {
        let mut c = Cpk { entries: Vec::new(), ..Cpk::minimal() };
        for (hash, path) in [
            (CPTL_HASH, "Files_extracted/Files/2/BD439B3640ED81784C0B6CCF33F75AD4C7A96D70A39081356D21605DEC5CD20B"),
            (CPMP_HASH, "Files_extracted/Files/2/41024E61EFE2CF8275BF7D686EBFBA964C7B44AD1288E7BD2D1443FD72849CC3"),
            (CPL_HASH, "Files_extracted/Files/2/56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1"),
        ] {
            let b = ctx.up(path);
            let n = b.len() as u64;
            c.entries.push(Entry {
                dir: String::new(),
                name: hash.to_string(),
                payload: b,
                extract: n,
                ident: 0,
                source: None,
                unreadable: false,
                compressed: false,
                file_offset_orig: None,
                file_size_orig: None,
            });
        }
        std::fs::write(cpk.join("data40.cpk"), c.build()).unwrap();
    }
}

fn import(ctx: &Ctx, st: &mut State, tag: &str, file: &str) {
    let dst = st.mod_dir(tag);
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(dst.join("mod.cpk"), ctx.up(file)).unwrap();
    let c = Cpk::load(&dst.join("mod.cpk")).unwrap();
    let res = dbtb_mod_manager::names::Resolver::new();
    let files = dbtb_mod_manager::mods::mod_files(&c, &res);
    st.mods.push(Mod {
        name: tag.to_string(),
        manifest: Default::default(),
        cpk_path: dst.join("mod.cpk"),
        enabled: true,
        priority: 0,
        files,
    });
}

fn dup_record_scan(label: &str, f: &UdFile) -> usize {
    let mut seen = std::collections::HashMap::new();
    for i in 0..f.count() {
        let key = f.record(i).to_vec();
        seen.entry(key).or_insert_with(Vec::new).push(i);
    }
    let mut dups = 0;
    for (k, v) in &seen {
        if v.len() > 1 {
            dups += 1;
            println!(
                "  !! {label}: identical record appears at slots {:?} ({} bytes)",
                v,
                k.len()
            );
        }
    }
    dups
}

fn run_scenario(ctx: &Ctx, name: &str, mods: &[&str], with_data40: bool) {
    let dir = Path::new("/tmp/dbtb_sim").join(name.replace('+', "_"));
    let _ = std::fs::remove_dir_all(&dir);
    setup_game_dir(ctx, &dir, with_data40);
    let mut st = State::default();
    st.game_dir = dir.clone();
    st.vanilla_size = 0;
    for (tag, file) in [
        ("Pan-GT", "Pan-GT.cpk"),
        ("Mod-1", "Mod-1.cpk"),
        ("Mod-2", "Mod-2.cpk"),
        ("Mod-3", "Mod-3.cpk"),
    ] {
        if mods.contains(&tag) {
            import(ctx, &mut st, tag, file);
        }
    }
    println!("===== scenario {name} (data40 in folder: {with_data40}) =====");
    match merge::apply(&mut st) {
        Ok(msg) => {
            for line in msg.lines() {
                println!("  {line}");
            }
        }
        Err(e) => {
            println!("  APPLY FAILED: {e}");
            return;
        }
    }
    let out = Cpk::load(&st.data42()).unwrap();
    println!("  output data42: {} entries", out.entries.len());
    let res = dbtb_mod_manager::names::Resolver::new();
    for want in [CPTL_PATH, CPMP_PATH, CPL_PATH] {
        let e = match out.entries.iter().find(|e| {
            let (r, _) = res.resolve(&e.key(), e.ident);
            r == want
        }) {
            Some(e) => e,
            None => {
                println!("  {want}: not present in data42 (served by its own archive)");
                continue;
            }
        };
        let bytes = if e.compressed {
            dbtb_mod_manager::layla::decompress(&e.payload).unwrap()
        } else {
            e.payload.clone()
        };
        match UdFile::parse(bytes.clone()) {
            Ok(f) => {
                let tails = f.tail.iter().filter(|t| **t).count();
                println!(
                    "  {}: {} entries h2={} tails={}",
                    want.rsplit('/').next().unwrap(),
                    f.count(),
                    f.h2,
                    tails
                );
                let dups = dup_record_scan(want.rsplit('/').next().unwrap(), &f);
                if dups > 0 {
                    println!("  !! {want}: {dups} duplicated records");
                }
                let tag = want.rsplit('/').next().unwrap().replace('.', "_");
                std::fs::write(dir.join(&tag), bytes).unwrap();
            }
            Err(er) => println!("  !! {want}: DOES NOT PARSE: {er}"),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let up = match args.first() {
        Some(p) => PathBuf::from(p),
        None => {
            eprintln!(
                "usage: pipeline_sim <dir-with-Pan-GT.cpk-Mod-1-2-3-and-Files_extracted> [scenario ...]"
            );
            std::process::exit(2);
        }
    };
    let ctx = Ctx { up };
    let only: Vec<&String> = args.iter().skip(1).collect();
    let scenarios: [(&str, &[&str]); 4] = [
        ("pan_alone", &["Pan-GT"]),
        ("m123", &["Mod-1", "Mod-2", "Mod-3"]),
        ("pan_m123", &["Pan-GT", "Mod-1", "Mod-2", "Mod-3"]),
        ("pan_m1", &["Pan-GT", "Mod-1"]),
    ];
    for with43 in [false, true] {
        for (name, mods) in &scenarios {
            if !only.is_empty() && !only.iter().any(|s| s.as_str() == *name) {
                continue;
            }
            run_scenario(&ctx, name, mods, with43);
        }
    }
}
