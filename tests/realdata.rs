//! Real-file regression: the data14.cpk in upload/ is either the OFFICIAL
//! pack (77 CRILAYLA entries) or the YACpkTool round-trip (72 raw entries) —
//! both must parse, resolve in the name DB, and rebuild consistently.
use dbtb_mod_manager::cpk::Cpk;

fn real_data14() -> Option<std::path::PathBuf> {
    let candidates = [
        std::path::PathBuf::from("../../upload/data14.cpk"),
        std::path::PathBuf::from("/home/z/my-project/upload/data14.cpk"),
        std::path::PathBuf::from("/home/z/my-project/scripts/data14_yacpktool.cpk"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

#[test]
fn parse_real_data14() {
    let path = match real_data14() {
        Some(p) => p,
        None => {
            eprintln!("real data14.cpk not available — skipping");
            return;
        }
    };
    let c = Cpk::load(&path).unwrap();
    // names are 64-hex and sorted
    assert!(c
        .entries
        .windows(2)
        .all(|w| w[0].name.as_bytes() <= w[1].name.as_bytes()));
    assert!(c
        .entries
        .iter()
        .all(|e| e.name.len() == 64 && e.name.chars().all(|ch| ch.is_ascii_hexdigit())));
    // every name resolves in the authoritative DB
    let db = dbtb_mod_manager::names::hash_set();
    let hits = c.entries.iter().filter(|e| db.contains(e.name.as_str())).count();
    assert_eq!(hits, c.entries.len(), "every real name must hit the DB");
    // every entry readable and rebuild-consistent
    let rebuilt = c.build();
    let rc = Cpk::parse(&rebuilt).unwrap();
    assert_eq!(rc.entries.len(), c.entries.len());
    for (a, b) in c.entries.iter().zip(rc.entries.iter()) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.payload, b.payload);
    }
}
