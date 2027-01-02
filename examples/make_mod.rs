//! Write a tiny parseable mod CPK for the CLI smoke test.
use dbtb_mod_manager::cpk::{Cpk, Entry};
fn main() {
    let out = std::env::args().nth(1).expect("usage: make_mod <out.cpk>");
    let mut m = Cpk::minimal();
    for (name, body) in [
        ("AF416E9764FE0911D43BC1A008294C51E0C06DD2231D9EF64CD3985DAEA27B22", b"MODDED-CREDITS-CONTENT-MODDED-CREDITS-CONTENT-MODDED-CREDITS-CONTENT-MODDED-CREDITS-CONTENT".to_vec()),
        ("BD8695006F6D2E808BEC3D264A9840DC7B9250255430AC2E44A22DE2E4085BA5", b"MODDED-AI-PARAM-MODDED-AI-PARAM-MODDED-AI-PARAM".to_vec()),
    ] {
        m.entries.push(Entry {
            dir: String::new(),
            name: name.into(),
            payload: body.clone(),
            extract: body.len() as u64,
            ident: 0,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
    }
    std::fs::write(&out, m.build()).unwrap();
    println!("written {out}");
}
