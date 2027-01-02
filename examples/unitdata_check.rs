//! Validates the unit-table merger against real game files.
//!
//! Usage: `cargo run --release --example unitdata_check -- <dir>`
//! where <dir> contains `Files/1`, `Files/2`, `Files/3`, `Files/4` with the
//! three UnitData tables per mod set (as extracted from real mods).

use dbtb_mod_manager::unitdata::*;
use std::path::Path;

const CPMP: &str = "41024E61EFE2CF8275BF7D686EBFBA964C7B44AD1288E7BD2D1443FD72849CC3";
const CPL: &str = "56EE2C6A51F0DF6A5FF1A8514A93C14B170DDBB61434A3BD8C207EA568FEC7A1";
const CPTL: &str = "BD439B3640ED81784C0B6CCF33F75AD4C7A96D70A39081356D21605DEC5CD20B";

fn load(dir: &Path, set: &str, hash: &str) -> Option<Vec<u8>> {
    let p = dir.join("Files").join(set).join(hash);
    std::fs::read(&p).ok()
}

fn roundtrip(label: &str, bytes: &[u8]) -> bool {
    let f = match UdFile::parse(bytes.to_vec()) {
        Ok(f) => f,
        Err(e) => {
            println!("  FAIL {label}: parse: {e}");
            return false;
        }
    };
    // rebuild with no providers == the base itself
    let out = match merge(&f, &[]) {
        Ok(o) => o.bytes,
        Err(e) => {
            println!("  FAIL {label}: merge noop: {e}");
            return false;
        }
    };
    let g = match UdFile::parse(out) {
        Ok(g) => g,
        Err(e) => {
            println!("  FAIL {label}: reparse: {e}");
            return false;
        }
    };
    if g.count() != f.count() {
        println!("  FAIL {label}: count {} != {}", g.count(), f.count());
        return false;
    }
    for i in 0..f.count() {
        if g.entries[i].fields != f.entries[i].fields
            || g.blob(i) != f.blob(i)
            || g.record(i) != f.record(i)
        {
            println!("  FAIL {label}: slot {i} differs after rebuild");
            return false;
        }
    }
    println!("  ok   {label}: {} entries, blobs+records byte-faithful", f.count());
    true
}

fn show(label: &str, f: &UdFile, n: usize) {
    println!(
        "  {label}: {} slots, first {} identities: {:?}",
        f.count(),
        n,
        (0..n.min(f.count()))
            .map(|i| String::from_utf8_lossy(&f.identity_key(i))[..8.min(String::from_utf8_lossy(&f.identity_key(i)).len())].to_string())
            .collect::<Vec<_>>()
    );
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/home/z/my-project/upload/Files_extracted".into());
    let dir = Path::new(&dir);
    let mut all_ok = true;

    println!("== round-trip fidelity on the real files ==");
    for (set, hash, name) in [
        ("1", CPTL, "cptl set1"),
        ("2", CPTL, "cptl set2"),
        ("3", CPTL, "cptl set3"),
        ("1", CPMP, "cpmp set1"),
        ("2", CPMP, "cpmp set2"),
        ("3", CPMP, "cpmp set3"),
        ("1", CPL, "cpl set1"),
        ("2", CPL, "cpl set2"),
        ("4", CPL, "cpl set4"),
    ] {
        if let Some(bytes) = load(dir, set, hash) {
            all_ok &= roundtrip(name, &bytes);
        } else {
            println!("  skip {name}: file missing");
        }
    }

    println!("\n== cptl merge: base = set2 (vanilla-like), providers = set1 + set3 ==");
    if let (Some(b2), Some(b1), Some(b3)) = (load(dir, "2", CPTL), load(dir, "1", CPTL), load(dir, "3", CPTL)) {
        let base = UdFile::parse(b2.clone()).unwrap();
        let m1 = UdFile::parse(b1.clone()).unwrap();
        let m3 = UdFile::parse(b3.clone()).unwrap();
        let out = merge(
            &base,
            &[
                Provider { label: "set1".into(), file: &m1 },
                Provider { label: "set3".into(), file: &m3 },
            ],
        )
        .unwrap();
        println!(
            "  stats: edited set1={} set3={}, added set1={} set3={}, dedup={}",
            out.stats.edited[0].1, out.stats.edited[1].1,
            out.stats.added[0].1, out.stats.added[1].1, out.stats.duplicates
        );
        let g = UdFile::parse(out.bytes).unwrap();
        // base slots keep positions; set2's insertions (slots 6720, 6721) stay;
        // set1's cluster edits (4865..4938) and set3's (5078..5123) must land
        let mut ok = true;
        for i in 0..base.count() {
            let want = if (4865..=4938).contains(&i) && m1.blob(i) != base.blob(i) {
                m1.blob(i)
            } else if (5078..=5123).contains(&i) && m3.blob(i) != base.blob(i) {
                m3.blob(i)
            } else {
                base.blob(i)
            };
            // careful: set2 also edited its own inserted slots — only compare
            // slots that both files carry with the same identity
            if g.blob(i) != want {
                println!("  FAIL slot {i}: merged blob differs from expectation");
                ok = false;
                break;
            }
        }
        ok &= g.count() == base.count();
        println!("  {}", if ok { "ok   base slots verified" } else { "FAILED" });
        all_ok &= ok;
        show("merged cptl", &g, 3);
    } else {
        println!("  skip: cptl files missing");
    }

    println!("\n== cpmp merge: base = set2, providers = set1 + set3 (append-only) ==");
    if let (Some(b2), Some(b1), Some(b3)) = (load(dir, "2", CPMP), load(dir, "1", CPMP), load(dir, "3", CPMP)) {
        let base = UdFile::parse(b2.clone()).unwrap();
        let m1 = UdFile::parse(b1.clone()).unwrap();
        let m3 = UdFile::parse(b3.clone()).unwrap();
        let out = merge(
            &base,
            &[
                Provider { label: "set1".into(), file: &m1 },
                Provider { label: "set3".into(), file: &m3 },
            ],
        )
        .unwrap();
        println!(
            "  stats: added set1={} set3={}, dedup={}",
            out.stats.added[0].1, out.stats.added[1].1, out.stats.duplicates
        );
        let g = UdFile::parse(out.bytes).unwrap();
        // every provider addition must appear with its original data
        let mut found1 = 0usize;
        let mut found3 = 0usize;
        for i in base.count()..m1.count() {
            let blob = m1.blob(i);
            if (0..g.count()).any(|k| g.blob(k) == blob && g.identity_key(k) == m1.identity_key(i)) {
                found1 += 1;
            }
        }
        for i in base.count()..m3.count() {
            let blob = m3.blob(i);
            if (0..g.count()).any(|k| g.blob(k) == blob && g.identity_key(k) == m3.identity_key(i)) {
                found3 += 1;
            }
        }
        println!(
            "  additions recovered: set1 {found1}/{}  set3 {found3}/{}",
            m1.count() - base.count(),
            m3.count() - base.count()
        );
        all_ok &= found1 == m1.count() - base.count() && found3 == m3.count() - base.count();
    } else {
        println!("  skip: cpmp files missing");
    }

    println!("\n== cpl merge: base = set1, provider = set2 (one edit + one addition) ==");
    if let (Some(b1), Some(b2)) = (load(dir, "1", CPL), load(dir, "2", CPL)) {
        let base = UdFile::parse(b1.clone()).unwrap();
        let m2 = UdFile::parse(b2.clone()).unwrap();
        let out = merge(&base, &[Provider { label: "set2".into(), file: &m2 }]).unwrap();
        println!(
            "  stats: edited set2={} added set2={} dedup={}",
            out.stats.edited[0].1, out.stats.added[0].1, out.stats.duplicates
        );
        let g = UdFile::parse(out.bytes).unwrap();
        let ok = g.count() == base.count() + out.stats.added[0].1
            && g.blob(705) == m2.blob(705)
            && (base.count()..g.count())
                .any(|k| g.identity_key(k) == m2.identity_key(1640));
        println!("  {}", if ok { "ok   edit at 705 applied, addition present" } else { "FAILED" });
        all_ok &= ok;
    } else {
        println!("  skip: cpl files missing");
    }

    println!(
        "\n{}",
        if all_ok { "ALL CHECKS PASSED" } else { "SOME CHECKS FAILED" }
    );
    std::process::exit(if all_ok { 0 } else { 1 });
}
