//! Rebuild the YACpkTool round-tripped data14 and compare the structure
//! against the original file: layout constants, header row, TOC rows,
//! content bytes. The only expected differences are the ETOC timestamps
//! (ours = build time, theirs = repack time).
//!
//! cargo run --release --example parity_check -- <yacpktool-data14>

use dbtb_mod_manager::cpk::Cpk;
use dbtb_mod_manager::utf::{Utf, Val};

fn main() {
    let path = std::env::args().nth(1).expect("usage: parity_check <cpk>");
    let buf = std::fs::read(&path).unwrap();
    let c = Cpk::parse(&buf).unwrap();
    println!("parsed: {} entries, fo_base={:#x}, align={:#x}", c.entries.len(), c.fo_base, c.align);

    let rebuilt = c.build();
    std::fs::write("/tmp/parity_rebuilt.cpk", &rebuilt).unwrap();
    let rc = Cpk::parse(&rebuilt).unwrap();
    println!("rebuilt: {} entries, fo_base={:#x}, align={:#x}", rc.entries.len(), rc.fo_base, rc.align);

    let h = &c.hdr.rows[0];
    let rh = &rc.hdr.rows[0];
    for f in [
        "ContentOffset", "ContentSize", "TocOffset", "TocSize", "EtocOffset", "EtocSize",
        "EnabledPackedSize", "EnabledDataSize", "Files", "Version", "Revision", "Align",
        "Sorted", "EID", "CpkMode", "Tvers", "Codec", "DpkItoc",
    ] {
        let a = Utf::get_i(h, f);
        let b = Utf::get_i(rh, f);
        let mark = if a == b { "ok" } else { "DIFF" };
        println!("  hdr[{f}] {mark}: {a:#x} vs {b:#x}");
    }
    println!(
        "  hdr[Tvers] {}: {:?} vs {:?}",
        if Utf::get_s(h, "Tvers") == Utf::get_s(rh, "Tvers") { "ok" } else { "DIFF" },
        Utf::get_s(h, "Tvers"),
        Utf::get_s(rh, "Tvers")
    );

    // TOC rows: name/fs/es/fo/id must be identical
    let mut bad = 0usize;
    for (a, b) in c.entries.iter().zip(rc.entries.iter()) {
        if a.name != b.name
            || a.payload != b.payload
            || a.extract != b.extract
            || a.file_offset_orig != b.file_offset_orig
            || a.ident != b.ident
        {
            eprintln!("  MISMATCH {}: {:?}/{:?}/{} vs {:?}/{:?}/{}", a.name, a.file_offset_orig, a.ident, a.payload.len(), b.file_offset_orig, b.ident, b.payload.len());
            bad += 1;
        }
    }
    println!("TOC rows identical: {}/{} (bad {bad})", c.entries.len() - bad, c.entries.len());

    // content bytes at the same absolute positions must match the original
    let mut content_bad = 0usize;
    for e in &rc.entries {
        let abs = rc.fo_base + e.file_offset_orig.unwrap() as usize;
        if abs + e.payload.len() > rebuilt.len() || rebuilt[abs..abs + e.payload.len()] != e.payload {
            content_bad += 1;
        }
    }
    println!("content bytes at identical positions: {} bad", content_bad);

    // same file size?
    println!("file size: {} vs {} ({})", buf.len(), rebuilt.len(), if buf.len() == rebuilt.len() { "SAME" } else { "diff" });

    // header table column count + schema flags
    println!("hdr cols: {} vs 35", rc.hdr.cols.len());
    let expect: Vec<(&str, u8)> = vec![
        ("UpdateDateTime", 0x56), ("FileSize", 0x16), ("ContentOffset", 0x56), ("ContentSize", 0x56),
        ("TocOffset", 0x56), ("TocSize", 0x56), ("TocCrc", 0x14), ("EtocOffset", 0x56), ("EtocSize", 0x56),
        ("ItocOffset", 0x16), ("ItocSize", 0x16), ("ItocCrc", 0x14), ("GtocOffset", 0x16), ("GtocSize", 0x16),
        ("GtocCrc", 0x14), ("EnabledPackedSize", 0x56), ("EnabledDataSize", 0x56), ("TotalDataSize", 0x16),
        ("Tocs", 0x14), ("Files", 0x54), ("Groups", 0x54), ("Attrs", 0x54), ("TotalFiles", 0x14),
        ("Directories", 0x14), ("Updates", 0x14), ("Version", 0x52), ("Revision", 0x52), ("Align", 0x52),
        ("Sorted", 0x52), ("EID", 0x12), ("CpkMode", 0x54), ("Tvers", 0x5a), ("Comment", 0x1a),
        ("Codec", 0x54), ("DpkItoc", 0x54),
    ];
    let got: Vec<(String, u8)> = rc.hdr.cols.clone();
    let schema_ok = got.len() == expect.len()
        && got.iter().zip(expect.iter()).all(|((gn, gf), (en, ef))| gn == en && gf == ef);
    println!("header schema matches YACpkTool: {}", schema_ok);
    let _ = Val::Int(0);
}
