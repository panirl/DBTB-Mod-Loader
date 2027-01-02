//! Validate the CRILAYLA decompressor against the official data14.cpk:
//! every compressed entry must unpack to exactly ExtractSize bytes.
//!
//! cargo run --release --example layla_check -- <cpk>

use dbtb_mod_manager::cpk::Cpk;
use dbtb_mod_manager::layla;

fn main() {
    let path = std::env::args().nth(1).expect("usage: layla_check <cpk>");
    let buf = std::fs::read(&path).unwrap();
    let c = Cpk::parse(&buf).unwrap();
    let mut ok = 0usize;
    let mut fail = 0usize;
    for (i, e) in c.entries.iter().enumerate() {
        if !e.compressed {
            continue;
        }
        match layla::decompress(&e.payload) {
            Err(err) => {
                println!("  [{i}] {} ERROR: {}", &e.name[..e.name.len().min(20)], err);
                fail += 1;
            }
            Ok(out) => {
                let expect = e.extract as usize;
                if out.len() == expect {
                    ok += 1;
                } else {
                    println!(
                        "  [{i}] {} SIZE MISMATCH: {} vs {}",
                        &e.name[..e.name.len().min(20)],
                        out.len(),
                        expect
                    );
                    fail += 1;
                }
            }
        }
    }
    println!("decompressed OK: {ok}, failed: {fail} (total entries {})", c.entries.len());
    if fail > 0 {
        std::process::exit(1);
    }
}
