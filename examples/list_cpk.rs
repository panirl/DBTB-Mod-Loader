//! List every entry of one or more CPKs: stored name, resolved name (when
//! the name DB knows it), sizes, compression flag, and the raw first bytes.
//! Run with: cargo run --release --example list_cpk -- file1.cpk file2.cpk ...

use dbtb_mod_manager::cpk::Cpk;
use dbtb_mod_manager::names::Resolver;
use dbtb_mod_manager::unitdata;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let resolver = Resolver::new();
    for path in &args {
        let buf = std::fs::read(path).unwrap();
        println!("== {path}: {} bytes", buf.len());
        match Cpk::parse(&buf) {
            Ok(c) => {
                println!(
                    "   align={:#x} fo_base={} entries={}",
                    c.align,
                    c.fo_base,
                    c.entries.len()
                );
                for (i, e) in c.entries.iter().enumerate() {
                    let key = e.key();
                    let (resolved, st) = resolver.resolve(&key, e.ident);
                    let head: String = e
                        .payload
                        .iter()
                        .take(8)
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    let kind = if unitdata::is_unit_path(&resolved) {
                        let ud = if e.compressed {
                            dbtb_mod_manager::layla::decompress(&e.payload)
                                .map(|b| unitdata::UdFile::parse(b).ok())
                                .unwrap_or(None)
                        } else {
                            unitdata::UdFile::parse(e.payload.clone()).ok()
                        };
                        match ud {
                            Some(f) => format!(
                                "UNIT-TABLE {} entries h2={} tails={}",
                                f.count(),
                                f.h2,
                                f.tail.iter().filter(|t| **t).count()
                            ),
                            None => "UNIT-TABLE (unparseable!)".to_string(),
                        }
                    } else {
                        String::new()
                    };
                    println!(
                        "  [{i}] dir={:?} name={}",
                        e.dir,
                        if e.dir.is_empty() { key.as_str() } else { e.name.as_str() }
                    );
                    println!(
                        "       resolved={resolved} (status {st:?}) extract={} stored={} compressed={} ident={} {}",
                        e.extract,
                        e.payload.len(),
                        e.compressed,
                        e.ident,
                        kind
                    );
                    println!("       head={head}");
                }
                if !c.warnings.is_empty() {
                    println!("   warnings: {:?}", c.warnings);
                }
            }
            Err(e) => println!("   PARSE ERROR: {e}"),
        }
    }
}
