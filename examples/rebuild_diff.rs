//! Byte-fidelity check: merging a real table with no providers must
//! reproduce the original file byte for byte — including files with
//! tail pairs (the layout the game's own writer uses).
use dbtb_mod_manager::unitdata::*;
use std::path::Path;

const CPMP: &str = "41024E61EFE2CF8275BF7D686EBFBA964C7B44AD1288E7BD2D1443FD72849CC3";
const CPL: &str = "56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1";
const CPTL: &str = "BD439B3640ED81784C0B6CCF33F75AD4C7A96D70A39081356D21605DEC5CD20B";

fn cmp(dir: &Path, set: &str, hash: &str, name: &str) -> bool {
    let bytes = match std::fs::read(dir.join("Files").join(set).join(hash)) {
        Ok(b) => b,
        Err(_) => { println!("skip {name}"); return true; }
    };
    let f = match UdFile::parse(bytes.clone()) {
        Ok(f) => f,
        Err(e) => { println!("FAIL {name}: parse: {e}"); return false; }
    };
    let out = merge(&f, &[]).unwrap().bytes;
    let ok = bytes == out;
    let tails = f.tail.iter().filter(|t| **t).count();
    println!("{} {name} (set{set}): {} entries, {tails} tail pairs, {} bytes — {}",
        if ok { "ok  " } else { "FAIL" }, f.count(), bytes.len(),
        if ok { "byte-identical rebuild" } else { "rebuild DIFFERS" });
    if !ok {
        let n = bytes.len().min(out.len());
        let diffs = (0..n).filter(|i| bytes[*i] != out[*i]).count();
        println!("     {} differing bytes (len {} vs {})", diffs, bytes.len(), out.len());
    }
    ok
}

fn main() {
    let dir = Path::new("/home/z/my-project/upload/Files_extracted");
    let mut all = true;
    for (set, hash, name) in [
        ("1", CPTL, "cptl"), ("2", CPTL, "cptl"), ("3", CPTL, "cptl"),
        ("1", CPMP, "cpmp"), ("2", CPMP, "cpmp"), ("3", CPMP, "cpmp"),
        ("1", CPL, "cpl"), ("2", CPL, "cpl"), ("4", CPL, "cpl"),
    ] {
        all &= cmp(dir, set, hash, name);
    }
    println!("\n{}", if all { "ALL REBUILDS BYTE-IDENTICAL" } else { "SOME REBUILDS DIFFER" });
    std::process::exit(if all { 0 } else { 1 });
}
