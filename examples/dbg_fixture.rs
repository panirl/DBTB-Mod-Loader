use dbtb_mod_manager::cpk::Cpk;
fn fx(p: &str) -> std::path::PathBuf { std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/")).join(p) }
fn main() {
    // full merge flow like the failing test
    use dbtb_mod_manager::mods::{parse_manifest, Mod, State};
    use dbtb_mod_manager::merge::plan;
    let base = Cpk::load(&fx("base.cpk")).unwrap();
    let mut st = State::default();
    st.mods = vec![
        Mod { name: "ModA".into(), manifest: parse_manifest(&std::fs::read_to_string(fx("modA.txt")).unwrap()), cpk_path: fx("modA.cpk"), enabled: true, priority: 0, files: vec!["data/emotes/idle.bac".into(), "data/emotes/new.txt".into()], ..Default::default() },
        Mod { name: "ModB".into(), manifest: Default::default(), cpk_path: fx("modB.cpk"), enabled: true, priority: 5, files: vec!["data/emotes/idle.bac".into(), "data/shaders/char.emb".into()], ..Default::default() },
    ];
    let pl = plan(&base, &st);
    println!("PLAN:");
    for e in &pl.entries { println!("  {} fo={:?} len={} p={:?}", e.key(), e.file_offset_orig, e.payload.len(), std::str::from_utf8(&e.payload[..e.payload.len().min(9)])); }
    let mut m = Cpk::default_like(&base);
    m.entries = pl.entries;
    let blob = m.build();
    let r = Cpk::parse(&blob).unwrap();
    println!("REBUILT: fo_base={:#x} content_off={:#x}", r.fo_base, dbtb_mod_manager::utf::Utf::get_i(&r.hdr.rows[0], "ContentOffset"));
    for e in &r.entries { println!("  {} fo={:?} len={} p={:?}", e.key(), e.file_offset_orig, e.payload.len(), std::str::from_utf8(&e.payload[..e.payload.len().min(9)])); }
    return;
    #[allow(dead_code)]
    let c = Cpk::load(&fx("base.cpk")).unwrap();
    println!("base: fo_base={:#x} align={:#x} content_off={:#x}", c.fo_base, c.align, dbtb_mod_manager::utf::Utf::get_i(&c.hdr.rows[0], "ContentOffset"));
    for e in &c.entries { println!("  {} fo={:?} len={}", e.key(), e.file_offset_orig, e.payload.len()); }
    let mut m = Cpk::default_like(&c);
    m.entries = c.entries.clone();
    let blob = m.build();
    std::fs::write("/tmp/dbg_rebuilt.cpk", &blob).unwrap();
    let r = Cpk::parse(&blob).unwrap();
    println!("rebuilt: fo_base={:#x} content_off={:#x} warnings={:?}", r.fo_base, dbtb_mod_manager::utf::Utf::get_i(&r.hdr.rows[0], "ContentOffset"), r.warnings);
    for e in &r.entries { println!("  {} fo={:?} len={} pfx={:?}", e.key(), e.file_offset_orig, e.payload.len(), &e.payload[..e.payload.len().min(9)]); }
}
