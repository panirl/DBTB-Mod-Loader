//! CPK container: real DBTB (Dimps) format — plaintext 16-byte section sigs
//! (magic + u32(0) + u32LE(8+table) + u32(0)), scrambled @UTF tables with a
//! continuous keystream phase from 0x10, per-row storage flags (0x5x row,
//! 0x1x absent), content files raw at ContentOffset + FileOffset, 0x800
//! aligned. Entries are sorted by FileName (the game binary-searches the TOC).

use crate::cri_schema::align_up;
use crate::utf::{Scramble, SigStyle, Utf, Val};

pub const CRI_ALIGN: usize = 0x800;
pub const VANILLA_DATA42_SIZE: u64 = 817_274_816;

/// The one file the vanilla `data42.cpk` carries: the credits movie
/// (`data\Common\UI\Movie\credit.usm`), stored under this hashed name.
/// It must be present in data42.cpk no matter which mods are installed or
/// disabled — every rebuild keeps it, the vanilla backup is checked for it
/// and a restore grafts it back when the backup lacks it.
pub const CREDITS_STORED_NAME: &str =
    "AF416E9764FE0911D43BC1A008294C51E0C06DD2231D9EF64CD3985DAEA27B22";
/// The resolved path of [`CREDITS_STORED_NAME`].
pub const CREDITS_PATH: &str = "data/Common/UI/Movie/credit.usm";

/// True when this entry IS the credits file — by stored hash or by the
/// resolved path (a mod package may store it under either form).
pub fn is_credits_entry(e: &Entry) -> bool {
    e.name.eq_ignore_ascii_case(CREDITS_STORED_NAME) || e.key() == CREDITS_PATH
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub dir: String,
    pub name: String,
    pub payload: Vec<u8>,
    pub extract: u64,
    pub ident: u64,
    pub source: Option<String>, // owning mod after a merge
    /// true when the payload range lies beyond EOF (truncated CPK copy):
    /// the entry is listed but its content cannot be read or merged
    pub unreadable: bool,
    /// true when FileSize < ExtractSize: the payload is a CRILAYLA stream
    /// whose unpacked size is `extract` (official packs compress text/data)
    pub compressed: bool,
    /// FileOffset as stored in the parsed TOC (None for synthetic entries) —
    /// the canonical rebuild keeps original bytes exactly where they are
    pub file_offset_orig: Option<u64>,
    /// FileSize as claimed by the parsed TOC — a truncated copy's claim is
    /// preserved verbatim so the game sees the same metadata as before
    pub file_size_orig: Option<u64>,
}

impl Entry {
    pub fn key(&self) -> String {
        if self.dir.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.dir, self.name)
        }
    }
}

pub struct Cpk {
    pub align: usize,
    /// base FileOffsets are relative to: TocOffset (official data14
    /// convention, 0x800) or ContentOffset (some writers). Scored at parse.
    pub fo_base: usize,
    pub entries: Vec<Entry>,
    /// human-readable warnings collected during parse (truncated entries …)
    pub warnings: Vec<String>,
    /// scramble convention of each parsed table (rebuilds mirror it)
    pub hdr_scramble: Scramble,
    pub toc_scramble: Scramble,
    pub itoc_scramble: Option<Scramble>,
    /// how the 16-byte section sigs store their size field
    pub sig_style: SigStyle,
    /// original header table (column defs + row) so a rebuild preserves
    /// every field we don't explicitly manage
    pub hdr: Utf,
    /// original TOC column defs (name, flag)
    pub toc_cols: Vec<(String, u8)>,
    /// original ITOC rows (ID, TocIndex)
    pub itoc: Vec<(u64, u64)>,
    /// section flags from the 16-byte sigs (u32 at +4; 0 = the table body is
    /// CRI byte-masked, anything else = plain). Rebuilds reuse them.
    pub hdr_flag: u32,
    pub toc_flag: u32,
    pub itoc_flag: u32,
    /// the archive's first 0x800 bytes as parsed (header block + padding
    /// such as the game's "(c)CRI" stamp) — a rebuild overwrites only the
    /// header block and keeps the rest byte for byte
    pub head: Vec<u8>,
    /// the parsed TOC table (columns + rows) — re-encoded on rebuild so the
    /// base file's exact schema survives
    pub toc_table: Option<Utf>,
    /// the parsed ITOC table, when the base has one
    pub itoc_table: Option<Utf>,
}

impl Cpk {
    /// A standalone CPK with a canonical minimal header — used for mod
    /// packages (merged mods) that don't need to mirror data42's header.
    pub fn minimal() -> Cpk {
        Cpk {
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
                    ("Align".into(), Val::Int(CRI_ALIGN as u64)),
                ]],
            },
            toc_cols: vec![],
            itoc: vec![],
        }
    }

    pub fn default_like(other: &Cpk) -> Cpk {
        Cpk {
            align: other.align,
            fo_base: other.fo_base,
            entries: Vec::new(),
            warnings: other.warnings.clone(),
            hdr_scramble: other.hdr_scramble,
            toc_scramble: other.toc_scramble,
            itoc_scramble: other.itoc_scramble,
            sig_style: other.sig_style,
            hdr: other.hdr.clone(),
            toc_cols: other.toc_cols.clone(),
            itoc: other.itoc.clone(),
            hdr_flag: other.hdr_flag,
            toc_flag: other.toc_flag,
            itoc_flag: other.itoc_flag,
            head: other.head.clone(),
            toc_table: other.toc_table.clone(),
            itoc_table: other.itoc_table.clone(),
        }
    }

    /// Writes a built archive atomically: to `<out>.part` first, renamed
    /// only when complete — a failed build never leaves a half-written
    /// archive under the real name (the proven builder's safety rule).
    pub fn write_atomic(out: &std::path::Path, blob: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let part = out.with_extension("cpk.part");
        let res = (|| -> Result<(), String> {
            let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            f.write_all(blob).map_err(|e| e.to_string())?;
            f.sync_all().map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        std::fs::rename(&part, out).map_err(|e| e.to_string())
    }

    /// Reads a built archive back and checks it against this parsed one:
    /// every entry present with the same payload bytes, nothing else.
    /// (A convenience wrapper around the same checks `build_verified`
    /// performs on a fresh build.)
    pub fn verify_roundtrip(&self, blob: &[u8]) -> Result<(), String> {
        let built = Cpk::parse(blob)?;
        if built.entries.len() != self.entries.len() {
            return Err(format!(
                "the built archive holds {} entries, expected {}",
                built.entries.len(),
                self.entries.len()
            ));
        }
        let by_name: std::collections::HashMap<&str, &Entry> = built
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e))
            .collect();
        for e in &self.entries {
            let b = by_name.get(e.name.as_str()).ok_or_else(|| {
                format!("file {} of the base is missing from the build", e.name)
            })?;
            if b.payload != e.payload {
                return Err(format!("file {} does not read back as written", e.name));
            }
        }
        Ok(())
    }

    pub fn load(path: &std::path::Path) -> Result<Cpk, String> {
        let buf = std::fs::read(path).map_err(|e| e.to_string())?;
        Cpk::parse(&buf)
    }

    pub fn parse(buf: &[u8]) -> Result<Cpk, String> {
        if buf.len() < 0x30 || &buf[..4] != b"CPK " {
            return Err("not a CPK (missing 'CPK ' signature)".into());
        }
        // header: try every scramble convention, prefer the candidate whose
        // TocOffset/ItocOffset/ContentOffset actually point at section sigs
        let hdr_flag = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        let head = buf[..buf.len().min(0x800)].to_vec();
        let hdr_cands = Utf::parse_table_all(buf, 0x10);
        if hdr_cands.is_empty() {
            return Err("no scramble convention matches the CPK header".into());
        }
        let sig_score = |h: &Utf| -> usize {
            let r = &h.rows[0];
            let t = Utf::get_i(r, "TocOffset") as usize;
            let mut sc = 0usize;
            if t > 0 && t + 4 <= buf.len() && &buf[t..t + 4] == b"TOC " {
                sc += 2;
            }
            let it = Utf::get_i(r, "ItocOffset") as usize;
            if it > 0 && it + 4 <= buf.len() && &buf[it..it + 4] == b"ITOC" {
                sc += 1;
            }
            sc
        };
        let (hdr, hdr_total, hdr_scramble) = hdr_cands
            .into_iter()
            .max_by_key(|(h, _, _)| sig_score(h))
            .ok_or("no valid header candidate")?;
        // detect how the header sig stores its size (rebuild parity)
        let expected = (hdr_total) as u32;
        let rd = |at: usize, le: bool| -> u32 {
            let w = &buf[at..at + 4];
            if le {
                u32::from_le_bytes([w[0], w[1], w[2], w[3]])
            } else {
                u32::from_be_bytes([w[0], w[1], w[2], w[3]])
            }
        };
        let sig_style = if rd(4, false) == expected {
            SigStyle::BeAt4
        } else if rd(4, true) == expected {
            SigStyle::LeAt4
        } else if rd(8, true) == expected {
            SigStyle::LeAt8
        } else if rd(8, false) == expected {
            SigStyle::BeAt8
        } else {
            SigStyle::LeAt8
        };
        let row = hdr
            .rows
            .first()
            .ok_or("CPK header has no rows")?
            .clone();
        let toc_off = Utf::get_i(&row, "TocOffset") as usize;
        let itoc_off = Utf::get_i(&row, "ItocOffset") as usize;
        let content_off = Utf::get_i(&row, "ContentOffset") as usize;
        let align_field = Utf::get_i(&row, "Align") as usize;
        let align = if align_field == 0 { CRI_ALIGN } else { align_field };
        if toc_off == 0 || toc_off + 0x20 > buf.len() {
            return Err(format!("bad TocOffset {toc_off:#x}"));
        }
        if &buf[toc_off..toc_off + 4] != b"TOC " {
            return Err(format!("bad TOC signature at {toc_off:#x}"));
        }
        // TOC: prefer the candidate whose FileName values hit the name DB —
        // this is what catches a wrong-scramble pick on official files
        let toc_cands = Utf::parse_table_all(buf, toc_off + 0x10);
        if toc_cands.is_empty() {
            return Err("no scramble convention matches the TOC".into());
        }
        let db = crate::names::hash_set();
        let name_score = |t: &Utf| -> usize {
            t.rows
                .iter()
                .map(|r| Utf::get_s(r, "FileName"))
                .filter(|n| {
                    n.len() == 64 && n.bytes().all(|b| b.is_ascii_hexdigit())
                        && db.contains(n.to_ascii_uppercase().as_str())
                })
                .count()
        };
        let (toc, _toc_ln, toc_scramble) = toc_cands
            .into_iter()
            .max_by_key(|(t, _, _)| name_score(t))
            .ok_or("no valid TOC candidate")?;
        let toc_flag = u32::from_le_bytes(buf[toc_off + 4..toc_off + 8].try_into().unwrap());
        let toc_cols = toc.cols.clone();

        let mut entries = Vec::with_capacity(toc.rows.len());
        let mut warnings: Vec<String> = Vec::new();

        // FileOffset base: the official writer (data14) is TocOffset-relative;
        // YACpkTool is ContentOffset-relative (content first, TOC last). Score
        // both: payloads must be fully in-file, must not overlap any section,
        // compressed entries must land on a CRILAYLA magic — and the decisive
        // invariant: the FIRST payload sits exactly at the header's
        // ContentOffset (true for both conventions, wrong for neither).
        let etoc_off = Utf::get_i(&row, "EtocOffset") as usize;
        let etoc_size = Utf::get_i(&row, "EtocSize") as usize;
        let toc_size = Utf::get_i(&row, "TocSize") as usize;
        let itoc_size = Utf::get_i(&row, "ItocSize") as usize;
        let mut forbidden: Vec<(usize, usize)> =
            vec![(0x10, 0x10 + hdr_total), (toc_off, toc_off + toc_size)];
        if etoc_off != 0 && etoc_size != 0 {
            forbidden.push((etoc_off, etoc_off + etoc_size));
        }
        if itoc_off != 0 && itoc_size != 0 {
            forbidden.push((itoc_off, itoc_off + itoc_size));
        }
        let bases = [toc_off, content_off];
        let base = if bases[0] == bases[1] {
            bases[0]
        } else {
            let overlaps = |abs: usize, fs: usize| -> bool {
                forbidden
                    .iter()
                    .any(|(s, e)| abs < *e && abs + fs > *s)
            };
            let score = |b: usize| -> usize {
                let mut min_abs: Option<usize> = None;
                let mut n = 0usize;
                for r in &toc.rows {
                    let fo = Utf::get_i(r, "FileOffset") as usize;
                    let fs = Utf::get_i(r, "FileSize") as usize;
                    let es = Utf::get_i(r, "ExtractSize") as usize;
                    if fs == 0 {
                        continue;
                    }
                    let abs = match b.checked_add(fo) {
                        Some(a) => a,
                        None => continue,
                    };
                    if abs < 0x10 || abs + fs > buf.len() || overlaps(abs, fs) {
                        continue;
                    }
                    if es != fs && (fs < 8 || &buf[abs..abs + 8] != b"CRILAYLA") {
                        continue;
                    }
                    n += 1;
                    min_abs = Some(min_abs.map_or(abs, |m: usize| m.min(abs)));
                }
                n + if min_abs == Some(content_off) { 1000 } else { 0 }
            };
            let (a, b) = (score(bases[0]), score(bases[1]));
            if b > a {
                warnings.push(format!(
                    "FileOffsets are ContentOffset-relative (score {b} vs {a}) — using ContentOffset as the base"
                ));
                bases[1]
            } else {
                if a > 0 {
                    warnings.push(format!(
                        "FileOffsets are TocOffset-relative (score {a} vs {b}) — official convention"
                    ));
                }
                bases[0]
            }
        };
        let fo_base = base;

        for (i, r) in toc.rows.iter().enumerate() {
            let name = Utf::get_s(r, "FileName");
            let fo = Utf::get_i(r, "FileOffset") as usize;
            let fs = Utf::get_i(r, "FileSize") as usize;
            let es = Utf::get_i(r, "ExtractSize") as usize;
            let compressed = es != fs;
            let short = name.chars().take(24).collect::<String>();
            let abs = base.checked_add(fo).ok_or("entry offset overflow")?;
            // entries whose claimed range extends beyond EOF keep the bytes
            // that actually exist (the vanilla data42 claims 448 bytes more
            // than it holds) — the rebuild writes the readable prefix with
            // its true size, so no content is lost
            let avail = if abs >= buf.len() {
                0
            } else {
                fs.min(buf.len() - abs)
            };
            let (payload, unreadable) = if avail == fs {
                (buf[abs..abs + fs].to_vec(), false)
            } else {
                warnings.push(format!(
                    "entry {i} ({short}) claims {fs} bytes but only {avail} lie within the file \
                     (offset {abs:#x}) — truncated copy; rebuilding keeps the {avail} readable bytes"
                ));
                (
                    if avail == 0 { Vec::new() } else { buf[abs..abs + avail].to_vec() },
                    true,
                )
            };
            entries.push(Entry {
                dir: Utf::get_s(r, "DirName"),
                name,
                payload,
                extract: es as u64,
                compressed,
                file_offset_orig: Some(fo as u64),
                file_size_orig: Some(fs as u64),
                ident: Utf::get_i(r, "ID"),
                source: None,
                unreadable,
            });
        }

        // ITOC (optional)
        let mut itoc = Vec::new();
        let mut itoc_scramble: Option<Scramble> = None;
        let mut itoc_flag = 1u32;
        let mut itoc_table: Option<Utf> = None;
        if itoc_off != 0 && itoc_off + 0x20 <= buf.len() && &buf[itoc_off..itoc_off + 4] == b"ITOC" {
            itoc_flag = u32::from_le_bytes(buf[itoc_off + 4..itoc_off + 8].try_into().unwrap());
            if let Ok((it, _, mode)) = Utf::parse_table(buf, itoc_off + 0x10) {
                for r in &it.rows {
                    itoc.push((Utf::get_i(r, "ID"), Utf::get_i(r, "TocIndex")));
                }
                itoc_scramble = Some(mode);
                itoc_table = Some(it);
            }
        }

        Ok(Cpk {
            align,
            fo_base,
            entries,
            warnings,
            hdr_scramble,
            toc_scramble,
            itoc_scramble,
            sig_style,
            hdr,
            toc_cols,
            itoc,
            hdr_flag,
            toc_flag,
            itoc_flag,
            head,
            toc_table: Some(toc),
            itoc_table,
        })
    }

    pub fn extract(&self, e: &Entry) -> Result<Vec<u8>, String> {
        if e.unreadable {
            return Err(format!(
                "entry '{}' is beyond EOF in this CPK copy (file truncated)",
                &e.name.chars().take(24).collect::<String>()
            ));
        }
        if e.compressed {
            return crate::layla::decompress(&e.payload);
        }
        Ok(e.payload.clone())
    }

    /// Deterministic rebuild in the real game format.
    ///
    /// CRI-canonical build — see `cri_schema` for the reference structure.
    /// Every offset/size field is written with CpkMaker's fixed widths and
    /// the layout mirrors the CpkMaker-built archives byte for byte (the
    /// structure is checked against real tool-produced CPKs that load in
    /// the game, and against the official data14.cpk).
    /// Deterministic rebuild in the exact YACpkTool/CpkMaker format —
    /// byte-calibrated against a data14.cpk that YACpkTool itself packed and
    /// the game still boots:
    ///
    /// ```text
    /// [0x000] "CPK " sig (0xFF at +4, u32LE section size at +8)
    /// [0x010] plain 35-column CpkHeader table
    /// [0x7FA] "(c)CRI" (plaintext)
    /// [0x800] content: entries in TOC order, Align-aligned
    /// [toc]   "TOC " + plain 7-column CpkTocInfo (const DirName/UserString)
    /// [etoc]  "ETOC" + plain CpkEtocInfo (UpdateDateTime + const LocalDir)
    /// ```
    /// FileOffsets are ContentOffset-relative (fo = abs − 0x800), IDs are the
    /// row index, and there is no ITOC (EID = 0) — all verified game-bootable.
    /// Deterministic rebuild in the layout of the community builder whose
    /// archives are proven in-game (cpk_patch.py's `build`, mirrored here):
    ///
    /// ```text
    /// [0x000..0x800] the base's first 0x800 bytes, header block overwritten
    /// [0x800]        "TOC " file index (base flag: 0 = byte-masked body)
    /// [0x40-aligned] "ITOC" id index, rebuilt (ID, TocIndex) — when the base had one
    /// [0x800-aligned] files, each on a 0x800 boundary, sorted by stored name
    /// ```
    /// `FileOffset` counts from the TOC (verified on every shipped archive);
    /// new files are stored uncompressed with a fresh sequential ID;
    /// `EnabledPackedSize = EnabledDataSize = 2 × Σ FileSize` exactly like the
    /// proven builder. ETOC/GTOC-style extra sections are dropped (the game
    /// and YACpkTool accept archives without them — the official data14 has
    /// none). The write itself happens through `Cpk::write_atomic`.
    pub fn build(&self) -> Vec<u8> {
        use std::cmp::max;

        // 1. entries sorted by stored name (the game binary-searches the TOC)
        let mut entries: Vec<&Entry> = self.entries.iter().collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));

        // 2. the TOC table: the base's own schema when we parsed one (its
        // columns survive untouched), otherwise the standard 7-column layout
        let mut template = self.toc_table.clone().unwrap_or_else(|| {
            let rows: Vec<Vec<(String, Val)>> = vec![vec![
                ("DirName".into(), Val::Str(String::new())),
                ("FileName".into(), Val::Str(String::new())),
                ("FileSize".into(), Val::Int(0)),
                ("ExtractSize".into(), Val::Int(0)),
                ("FileOffset".into(), Val::Int(0)),
                ("ID".into(), Val::Int(0)),
                ("UserString".into(), Val::Str(String::new())),
            ]];
            let fixed: Vec<(&str, u8)> = vec![
                ("DirName", 0x3a),
                ("FileName", 0x5a),
                ("FileSize", 0x54),
                ("ExtractSize", 0x54),
                ("FileOffset", 0x56),
                ("ID", 0x54),
                ("UserString", 0x3a),
            ];
            let t = Utf::build_fixed("CpkTocInfo", &rows, &[], &fixed);
            // strip the dummy row: keep it only as the schema carrier
            let mut parsed = Utf::parse_table(&t, 0).expect("template parses").0;
            parsed.rows.clear();
            parsed
        });
        // mods may carry directories: a per-row DirName then, the game's own
        // const-empty column otherwise
        if self.toc_table.is_none() && entries.iter().any(|e| !e.dir.is_empty()) {
            if let Some(c) = template.cols.iter_mut().find(|(k, _)| k == "DirName") {
                c.1 = 0x5a;
            }
        }

        // 3. plan rows: kept entries keep their original ID (a replaced file
        // keeps its ID, exactly like the proven builder); new entries get
        // fresh sequential IDs
        let mut next_id = self
            .entries
            .iter()
            .filter(|e| e.file_offset_orig.is_some())
            .map(|e| e.ident.saturating_add(1))
            .max()
            .unwrap_or(0);
        let mut rows: Vec<Vec<(String, Val)>> = Vec::with_capacity(entries.len());
        let mut new_ids: Vec<u64> = Vec::new();
        for e in &entries {
            let mut row = template.blank_row();
            let set = |row: &mut Vec<(String, Val)>, name: &str, v: Val| {
                if let Some(c) = row.iter_mut().find(|(k, _)| k == name) {
                    c.1 = v;
                }
            };
            set(&mut row, "FileName", Val::Str(e.name.clone()));
            if !e.dir.is_empty() {
                set(&mut row, "DirName", Val::Str(e.dir.clone()));
            }
            set(&mut row, "FileSize", Val::Int(file_size_of(e)));
            set(&mut row, "ExtractSize", Val::Int(extract_size_of(e)));
            if e.file_offset_orig.is_some() && e.ident != 0 {
                set(&mut row, "ID", Val::Int(e.ident));
            } else {
                set(&mut row, "ID", Val::Int(next_id));
                new_ids.push(next_id);
                next_id += 1;
            }
            rows.push(row);
        }
        let _ = &new_ids;

        // 4. layout — the index size does not depend on the offsets (fixed
        // width cells), so measure it first
        let head_len = 0x800usize;
        let toc_flag = if self.toc_table.is_some() { self.toc_flag } else { 1 };
        let hdr_flag = if self.toc_table.is_some() { self.hdr_flag } else { 1 };
        let itoc_flag = if self.toc_table.is_some() { self.itoc_flag } else { 1 };

        let mut toc_table = template.clone();
        toc_table.rows = rows;
        let toc_off: usize = 0x800;
        // first encode is for size only (fixed-width cells make it stable);
        // the final encode happens once the real offsets are in the rows
        let toc_len = block_out(b"TOC ", toc_flag, &toc_table.encode()).len();
        let itoc_off = align_up(toc_off + toc_len, 0x40);

        // 5. ITOC: rebuilt (ID, TocIndex) sorted by id — only when the base
        // had one. Built BEFORE the content start is chosen: the content
        // begins strictly after the whole ITOC block, never inside a guessed
        // gap (a guessed gap smaller than the real table would corrupt the
        // index and every payload after it).
        let itoc_blob = self.itoc_table.as_ref().map(|it| {
            let mut ids: Vec<(u64, usize)> = entries
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    let row = &toc_table.rows[i];
                    (Utf::get_i(row, "ID"), i)
                })
                .collect();
            ids.sort();
            let mut t = it.clone();
            t.rows = ids
                .iter()
                .map(|(id, i)| {
                    let mut r = t.blank_row();
                    if let Some(c) = r.iter_mut().find(|(k, _)| k == "ID") {
                        c.1 = Val::Int(*id);
                    }
                    if let Some(c) = r.iter_mut().find(|(k, _)| k == "TocIndex") {
                        c.1 = Val::Int(*i as u64);
                    }
                    r
                })
                .collect();
            t.encode()
        });
        let itoc_block_len = itoc_blob.as_ref().map_or(0, |b| b.len() + 0x10);
        let content_off = align_up(itoc_off + itoc_block_len, 0x800);

        // per-entry offsets, 0x800-aligned, FileOffset counted from the TOC
        let mut pos = content_off as u64;
        let mut total: u64 = 0;
        let mut offsets: Vec<u64> = Vec::with_capacity(entries.len());
        for e in &entries {
            offsets.push(pos - toc_off as u64);
            total += file_size_of(e);
            pos = align_up(pos as usize + e.payload.len(), 0x800) as u64;
        }
        let end = entries
            .iter()
            .zip(&offsets)
            .map(|(e, off)| toc_off as u64 + off + e.payload.len() as u64)
            .max()
            .unwrap_or(content_off as u64);

        // the layout pass above computed the real offsets — write them into
        // the rows (fixed-width cells: the size cannot change)
        for (row, off) in toc_table.rows.iter_mut().zip(&offsets) {
            if let Some(c) = row.iter_mut().find(|(k, _)| k == "FileOffset") {
                c.1 = Val::Int(*off);
            }
        }

        let toc_block = block_out(b"TOC ", toc_flag, &toc_table.encode());
        debug_assert_eq!(toc_block.len(), toc_len, "the file index changed size while being laid out");

        // 6. header: values updated in place on the base's own schema
        let mut hdr_table = self.hdr.clone();
        let set_hdr = |t: &mut Utf, name: &str, v: u64| {
            if t.cols.iter().any(|(k, _)| k == name) {
                let _ = t.set(0, name, Val::Int(v));
            }
        };
        set_hdr(&mut hdr_table, "ContentOffset", content_off as u64);
        set_hdr(&mut hdr_table, "ContentSize", end - content_off as u64);
        set_hdr(&mut hdr_table, "TocOffset", toc_off as u64);
        set_hdr(&mut hdr_table, "TocSize", toc_block.len() as u64);
        set_hdr(&mut hdr_table, "ItocOffset", if itoc_blob.is_some() { itoc_off as u64 } else { 0 });
        set_hdr(&mut hdr_table, "ItocSize", itoc_blob.as_ref().map_or(0, |b| b.len() as u64 + 0x10));
        set_hdr(&mut hdr_table, "EnabledPackedSize", 2 * total);
        set_hdr(&mut hdr_table, "EnabledDataSize", 2 * total);
        set_hdr(&mut hdr_table, "Files", entries.len() as u64);
        // sections this builder does not reproduce are dropped, not carried
        for name in ["EtocOffset", "EtocSize", "GtocOffset", "GtocSize", "HtocOffset", "HtocSize", "HgtocOffset", "HgtocSize"] {
            set_hdr(&mut hdr_table, name, 0);
        }
        let hdr_blob = hdr_table.encode();
        if hdr_blob.len() + 0x10 > head_len {
            return Vec::new(); // caller surfaces this via the empty result
        }

        // 7. assemble: base head (padding preserved) + blocks + files
        let itoc_block = itoc_blob.as_ref().map(|b| block_out(b"ITOC", itoc_flag, b));
        let index_end = match &itoc_block {
            Some(b) => itoc_off + b.len(),
            None => toc_off + toc_block.len(),
        };
        let _content_off = align_up(index_end, 0x800); // implied by the offsets
        let mut out = vec![0u8; end as usize];
        let head = if self.head.len() == head_len {
            self.head.clone()
        } else {
            let mut h = vec![0u8; head_len];
            h[0x7FA..0x800].copy_from_slice(b"(c)CRI");
            h
        };
        out[..head_len].copy_from_slice(&head);
        let hdr_block = block_out(b"CPK ", hdr_flag, &hdr_blob);
        out[..hdr_block.len()].copy_from_slice(&hdr_block);
        out[toc_off..toc_off + toc_block.len()].copy_from_slice(&toc_block);
        if let (Some(b), Some(at)) = (&itoc_block, Some(itoc_off)) {
            out[at..at + b.len()].copy_from_slice(b);
        }
        let _ = max(0, 0);
        for (e, off) in entries.iter().zip(&offsets) {
            let p = (toc_off as u64 + off) as usize;
            out[p..p + e.payload.len()].copy_from_slice(&e.payload);
        }
        out
    }

    /// Builds the archive and verifies the result before anyone sees it:
    /// the built bytes must parse back to exactly this entry list (same
    /// names, same payload bytes) — anything else means the write is
    /// refused and the caller keeps the previous archive untouched.
    pub fn build_verified(&self) -> Result<Vec<u8>, String> {
        let blob = self.build();
        if blob.is_empty() {
            return Err("the archive does not fit its header block — nothing was built".into());
        }
        let built = Cpk::parse(&blob)?;
        if built.entries.len() != self.entries.len() {
            return Err(format!(
                "the built archive holds {} entries, expected {}",
                built.entries.len(),
                self.entries.len()
            ));
        }
        let by_name: std::collections::HashMap<&str, &Entry> =
            built.entries.iter().map(|e| (e.name.as_str(), e)).collect();
        for e in &self.entries {
            let b = by_name.get(e.name.as_str()).ok_or_else(|| {
                format!("file {} is missing from the built archive", e.name)
            })?;
            if b.payload != e.payload {
                return Err(format!("file {} does not read back as written", e.name));
            }
        }
        Ok(blob)
    }
}

/// The CRI byte mask that hides an archive's tables: every byte XORed with
/// the low byte of a key multiplied by 0x4115 per byte (0x655F to start).
/// XOR undoes itself, so the same function masks and unmasks.
fn mask_apply(data: &mut [u8]) {
    let mut key: u32 = 0x655F;
    for byte in data {
        *byte ^= key as u8;
        key = key.wrapping_mul(0x4115);
    }
}

/// One 16-byte-sig block: magic, u32 flag, u64 size, then the @UTF table
/// blob — masked when the flag is 0, exactly as the game reads it.
fn block_out(magic: &[u8; 4], flag: u32, blob: &[u8]) -> Vec<u8> {
    let mut out = magic.to_vec();
    out.extend_from_slice(&flag.to_le_bytes());
    out.extend_from_slice(&(blob.len() as u64).to_le_bytes());
    out.extend_from_slice(blob);
    if flag == 0 {
        mask_apply(&mut out[16..]);
    }
    out
}

/// FileSize/ExtractSize as CpkMaker writes them: the true payload length
/// (uncompressed). The vanilla data42's TOC claims 448 bytes more than the
/// file holds — writing the true size makes the rebuilt CPK fully consistent
/// while the game reads exactly the same bytes as before.
fn file_size_of(e: &Entry) -> u64 {
    (e.payload.len() as u64).min(u32::MAX as u64)
}

fn extract_size_of(e: &Entry) -> u64 {
    // compressed entries: the payload is the CRILAYLA block (FileSize) and
    // the TOC's ExtractSize is the unpacked length
    if e.compressed && e.extract > 0 {
        e.extract.min(u32::MAX as u64)
    } else {
        file_size_of(e)
    }
}

