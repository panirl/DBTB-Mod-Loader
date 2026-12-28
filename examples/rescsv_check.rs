//! Parse a real ResCSV table entry out of an archive and show decrypted text.
use dbtb_mod_manager::cpk::Cpk;
use dbtb_mod_manager::rescsv::Table;
fn main() {
    let path = std::env::args().nth(1).expect("usage: rescsv_check <cpk> [entry-hash-prefix]");
    let pref = std::env::args().nth(2).unwrap_or_else(|| "00D93095".into());
    let buf = std::fs::read(&path).unwrap();
    let c = Cpk::parse(&buf).unwrap();
    let e = c.entries.iter().find(|e| e.name.starts_with(&pref))
        .expect("entry not found");
    println!("entry {} ({} bytes, extract {})", e.name, e.payload.len(), e.extract);
    let raw = c.extract(e).expect("extract failed");
    match Table::parse(&raw) {
        Ok(t) => {
            println!("ResCSV: {} rows × {} columns", t.rows.len(), t.columns);
            let mut shown = 0;
            for (ri, row) in t.rows.iter().enumerate() {
                for (ci, cell) in row.cells.iter().enumerate() {
                    if let dbtb_mod_manager::rescsv::Cell::Text(s) = cell {
                        if !s.is_empty() && shown < 5 {
                            let head: String = s.chars().take(40).collect();
                            println!("  row{ri} col{ci}: {head:?}");
                            shown += 1;
                        }
                    }
                }
            }
            if shown == 0 {
                println!("  (no text cells shown)");
            }
        }
        Err(e) => println!("NOT ResCSV: {e}"),
    }
}
