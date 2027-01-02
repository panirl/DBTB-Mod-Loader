//! Extract a unit table from a CPK to a raw file: cpl_extract <in.cpk> <out.bin>

use dbtb_mod_manager::cpk::Cpk;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (src, dst) = (args[0].clone(), args[1].clone());
    let buf = std::fs::read(&src).unwrap();
    let c = Cpk::parse(&buf).unwrap();
    for e in &c.entries {
        let key = e.key();
        let (resolved, _) = dbtb_mod_manager::names::Resolver::new().resolve(&key, e.ident);
        if dbtb_mod_manager::unitdata::is_unit_path(&resolved) {
            let bytes = if e.compressed {
                dbtb_mod_manager::layla::decompress(&e.payload).unwrap()
            } else {
                e.payload.clone()
            };
            std::fs::write(&dst, &bytes).unwrap();
            println!("wrote {} bytes of {} to {dst}", bytes.len(), resolved);
            return;
        }
    }
    panic!("no unit table in {src}");
}
