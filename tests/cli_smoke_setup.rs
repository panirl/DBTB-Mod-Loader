// Writes a synthetic game dir + mod cpk for the CLI smoke run (run manually).
use dbtb_mod_manager::cpk::{Cpk, Entry};
use dbtb_mod_manager::utf::{Scramble, SigStyle, Utf, Val};

fn base_cpk(n: usize) -> Vec<u8> {
    let mut c = Cpk {
        align: 0x800,
                fo_base: 0x800,
        entries: Vec::new(),
        warnings: Vec::new(),
        hdr_scramble: Scramble::Plain,
        toc_scramble: Scramble::Plain,
        itoc_scramble: None,
        sig_style: SigStyle::LeAt8,
        hdr_flag: 1,
        toc_flag: 1,
        itoc_flag: 1,
        head: Vec::new(),
        toc_table: None,
        itoc_table: None,
        hdr: Utf {
                name: "CpkHeader".into(),
            cols: vec![
                ("TocOffset".into(), 0x56),
                ("ItocOffset".into(), 0x56),
                ("ContentOffset".into(), 0x56),
                ("ContentSize".into(), 0x56),
                ("Files".into(), 0x54),
                ("Align".into(), 0x52),
            ],
            rows: vec![vec![
                ("TocOffset".into(), Val::Int(0x800)),
                ("ItocOffset".into(), Val::Int(0)),
                ("ContentOffset".into(), Val::Int(0)),
                ("ContentSize".into(), Val::Int(0)),
                ("Files".into(), Val::Int(0)),
                ("Align".into(), Val::Int(0x800)),
            ]],
        },
        toc_cols: vec![],
        itoc: vec![],
    };
    for i in 0..n {
        c.entries.push(Entry {
            dir: String::new(),
            name: format!("{i:064X}"),
            payload: vec![i as u8; 500 + i * 13],
            extract: (500 + i * 13) as u64,
            ident: i as u64,
            source: None,
            unreadable: false,
            compressed: false,
            file_offset_orig: None,
            file_size_orig: None,
        });
    }
    c.build()
}

#[test]
fn write_cli_smoke_fixture() {
    std::fs::create_dir_all("/tmp/gameCli/cpk").unwrap();
    std::fs::create_dir_all("/tmp/modpkg").unwrap();
    std::fs::write("/tmp/gameCli/cpk/data42.cpk", base_cpk(10)).unwrap();
    let mut m = Cpk {
        align: 0x10,
        fo_base: 0x800,
        entries: Vec::new(),
        warnings: Vec::new(),
        hdr_scramble: Scramble::Plain,
        toc_scramble: Scramble::Plain,
        itoc_scramble: None,
        sig_style: SigStyle::LeAt8,
        hdr_flag: 1,
        toc_flag: 1,
        itoc_flag: 1,
        head: Vec::new(),
        toc_table: None,
        itoc_table: None,
        hdr: Utf {
                name: "CpkHeader".into(),
            cols: vec![
                ("TocOffset".into(), 0x56),
                ("ContentOffset".into(), 0x56),
                ("ContentSize".into(), 0x56),
                ("Files".into(), 0x54),
                ("Align".into(), 0x52),
            ],
            rows: vec![vec![
                ("TocOffset".into(), Val::Int(0x800)),
                ("ContentOffset".into(), Val::Int(0)),
                ("ContentSize".into(), Val::Int(0)),
                ("Files".into(), Val::Int(0)),
                ("Align".into(), Val::Int(0x800)),
            ]],
        },
        toc_cols: vec![],
        itoc: vec![],
    };
    m.entries.push(Entry {
        dir: String::new(),
        name: format!("{:064X}", 3),
        payload: b"CLI-replacement".to_vec(),
        extract: 15,
        ident: 0,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    m.entries.push(Entry {
        dir: String::new(),
        name: "E".repeat(64),
        payload: b"CLI-new".to_vec(),
        extract: 7,
        ident: 1,
        source: None,
        unreadable: false,
        compressed: false,
        file_offset_orig: None,
        file_size_orig: None,
    });
    std::fs::write("/tmp/modpkg/CliMod.cpk", m.build()).unwrap();
    println!("fixtures written");
}
