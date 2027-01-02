//! Dump the exact structure of a real CPK and round-trip it through our
//! builder: parse → rebuild → byte-diff → re-parse. Run with:
//!   cargo run --release --example cpk_dump -- <path.cpk> [--roundtrip]

use dbtb_mod_manager::cpk::Cpk;
use dbtb_mod_manager::utf::{Scramble, SigStyle, Utf, Val};

fn vt(v: &Val) -> String {
    match v {
        Val::Int(i) => format!("Int({i}=#x{i:x})"),
        Val::Str(s) => format!("Str({s:?})"),
        Val::Data(d) => format!("Data({} bytes)", d.len()),
    }
}

fn dump_utf(name: &str, u: &Utf) {
    println!("-- {name}: {} cols, {} rows", u.cols.len(), u.rows.len());
    for (n, f) in &u.cols {
        println!("   col flag={f:#04x} {n}");
    }
    for (i, r) in u.rows.iter().enumerate().take(4) {
        let s: Vec<String> = r.iter().map(|(n, v)| format!("{n}={}", vt(v))).collect();
        println!("   row[{i}]: {}", s.join(", "));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).expect("usage: cpk_dump <cpk> [--roundtrip] [--out file]");
    let do_roundtrip = args.iter().any(|a| a == "--roundtrip");
    let out_path = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1));
    let buf = std::fs::read(path).unwrap();
    println!("== {path}: {} bytes", buf.len());
    println!("sig[0..16]={:02x?} (c)CRI@0x7FA={:?}", &buf[..16], &buf[0x7FA..0x800]);

    let c = Cpk::parse(&buf).unwrap();
    println!(
        "parsed: {} entries, align={:#x}, sig={:?}, hdr={:?}, toc={:?}, itoc={:?}",
        c.entries.len(),
        c.align,
        c.sig_style,
        c.hdr_scramble,
        c.toc_scramble,
        c.itoc_scramble
    );
    dump_utf("HEADER", &c.hdr);
    // ITOC table: schema + pool name via parse_table at the header's ItocOffset
    {
        let row0 = &c.hdr.rows[0];
        let itoc_off = Utf::get_i(row0, "ItocOffset") as usize;
        if itoc_off > 0 && itoc_off + 0x20 <= buf.len() {
            match Utf::parse_table(&buf, itoc_off + 0x10) {
                Ok((it, _sz, sc)) => {
                    dump_utf("ITOC", &it);
                    println!("   itoc scramble={sc:?}");
                    // replicate the descramble to read the string pool (table name)
                    let tbl_abs = itoc_off as u64 + 0x10;
                    let start_m = dbtb_mod_manager::utf::m_at(tbl_abs - 0x10);
                    let mut m = start_m;
                    let mut d = buf[itoc_off + 0x10..itoc_off + 0x10 + 0x400.min(buf.len() - itoc_off - 0x10)].to_vec();
                    for b in d.iter_mut() {
                        *b ^= m as u8;
                        m = m.wrapping_mul(dbtb_mod_manager::utf::T0);
                    }
                    // printable ASCII runs = string pool contents (table name etc.)
                    let mut run: Vec<u8> = Vec::new();
                    let mut runs: Vec<String> = Vec::new();
                    for &b in &d {
                        if (32..127).contains(&b) {
                            run.push(b);
                        } else {
                            if run.len() >= 4 {
                                runs.push(String::from_utf8_lossy(&run).into_owned());
                            }
                            run.clear();
                        }
                    }
                    println!("   itoc ascii runs: {runs:?}");
                }
                Err(e) => println!("   ITOC parse error: {e}"),
            }
        }
    }
    let row = &c.hdr.rows[0];
    for k in ["TocOffset", "TocSize", "ItocOffset", "ItocSize", "ContentOffset", "ContentSize", "Files", "Align", "ID"] {
        let v = row.iter().find(|(n, _)| n == k);
        println!("   hdr[{k}] = {}", v.map(|(_, v)| vt(v)).unwrap_or("ABSENT".into()));
    }
    println!("toc_cols: {:?}", c.toc_cols.iter().map(|(n, f)| format!("{n}({f:#04x})")).collect::<Vec<_>>());
    println!("itoc pairs: {:?}", &c.itoc[..c.itoc.len().min(6)]);
    let e = &c.entries[0];
    println!("entry0: dir={:?} name={} payload={} extract={} ident={} unreadable={} orig_off={:?} orig_size={:?}", e.dir, &e.name[..e.name.len().min(24)], e.payload.len(), e.extract, e.ident, e.unreadable, e.file_offset_orig, e.file_size_orig);

    if do_roundtrip {
        let rebuilt = c.build();
        println!("\nroundtrip: original={} rebuilt={}", buf.len(), rebuilt.len());
        if let Some(op) = out_path {
            std::fs::write(op, &rebuilt).unwrap();
            println!("written: {op}");
        }
        // structural comparison against the original
        if let Ok(c1) = Cpk::parse(&buf) {
            let c2 = Cpk::parse(&rebuilt).unwrap();
            println!("hdr cols: orig {} vs rebuilt {}", c1.hdr.cols.len(), c2.hdr.cols.len());
            for ((n1, f1), (n2, f2)) in c1.hdr.cols.iter().zip(c2.hdr.cols.iter()) {
                if n1 != n2 || f1 != f2 {
                    println!("   HDR COL DIFF: {n1}({f1:#x}) vs {n2}({f2:#x})");
                }
            }
            let r1 = &c1.hdr.rows[0];
            let r2 = &c2.hdr.rows[0];
            for (n1, v1) in r1 {
                let v2 = r2.iter().find(|(n, _)| n == n1).map(|(_, v)| v);
                let vs = match v2 {
                    Some(Val::Int(i)) => format!("Int({i})"),
                    Some(Val::Str(s)) => format!("Str({s})"),
                    Some(Val::Data(d)) => format!("Data({})", d.len()),
                    None => "ABSENT".into(),
                };
                let a = match v1 { Val::Int(i) => format!("Int({i})"), Val::Str(s) => format!("Str({s})"), Val::Data(d) => format!("Data({})", d.len()) };
                if a != vs {
                    println!("   HDR VAL DIFF [{n1}]: orig {a} vs rebuilt {vs}");
                }
            }
            println!("toc cols: orig {} vs rebuilt {}", c1.toc_cols.len(), c2.toc_cols.len());
            println!("entry offsets: orig0 {:?} rebuilt0 {:?}", c1.entries[0].file_offset_orig, c2.entries[0].file_offset_orig);
            // count offset mismatches
            let mut mism = 0usize;
            for (a, b) in c1.entries.iter().zip(c2.entries.iter()) {
                if a.file_offset_orig != b.file_offset_orig {
                    mism += 1;
                    if mism <= 5 {
                        println!("   OFF DIFF {}: {:?} vs {:?}", &a.name[..a.name.len().min(12)], a.file_offset_orig, b.file_offset_orig);
                    }
                }
            }
            println!("offset mismatches: {mism}/{}", c1.entries.len());
            let mut offs_sorted: Vec<u64> = c1
                .entries
                .iter()
                .filter_map(|e| e.file_offset_orig)
                .collect();
            offs_sorted.sort();
            println!("orig min offset: {:?}, first 3: {:?}", offs_sorted.first(), &offs_sorted[..3.min(offs_sorted.len())]);
            let at_zero = c1.entries.iter().find(|e| e.file_offset_orig == Some(0));
            println!("entry at offset 0: {:?}", at_zero.map(|e| &e.name[..12.min(e.name.len())]));
        }
        let diffs = buf
            .iter()
            .zip(rebuilt.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .count();
        println!("differing bytes (common prefix region): {diffs}");
        let c2 = Cpk::parse(&rebuilt).unwrap_or_else(|e| {
            eprintln!("REBUILD DOES NOT PARSE: {e}");
            std::process::exit(1);
        });
        println!("re-parse: {} entries, align={:#x}, sig={:?}", c2.entries.len(), c2.align, c2.sig_style);
        for (a, b) in c.entries.iter().zip(c2.entries.iter()) {
            let same = a.payload == b.payload && a.name == b.name && a.dir == b.dir;
            println!("   {} name={} payload={}/{} same={}", if same { "ok" } else { "DIFF" }, &b.name[..b.name.len().min(20)], a.payload.len(), b.payload.len(), same);
        }
    }
}
