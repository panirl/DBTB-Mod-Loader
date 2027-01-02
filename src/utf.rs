//! CRI-style @UTF table parse/build for the DBTB (Dimps) CPK variant.
//!
//! The exact scramble convention of the game's own archives is not fully
//! pinned down (verified against real tool-produced archives that load in
//! the game and against the official data14.cpk, which are
//! NOT an official file). The parser therefore tries several conventions per
//! table, deeply validates each candidate and records the winner so rebuilds
//! mirror what was read:
//!
//! * Plain           - no scramble at all
//! * WholeCont       - whole table XORed, keystream phase counted from 0x10
//!                     (byte distance; sigs/gaps advance the phase)
//! * WholeRestart    - whole table XORed, keystream restarted at the table
//! * BodyCont        - "@UTF" magic kept plaintext, body XORed with the
//!                     continuous-from-0x10 stream
//! * BodyRestart     - magic plaintext, body XORed restarting at magic end
//! * FixedCont       - fixed 0x20 header fields plaintext, schema+rows+pool
//!                     XORed with the continuous stream
//! * FixedRestart    - same, restarting at the schema
//!
//! Verified facts that hold for every candidate (all observed archives):
//! * section sigs are 16 bytes, plaintext, sizes little-endian at +8
//!   (magic + u32(0) + u32LE(8+table) + u32(0)); "CPK ", "TOC ", "ITOC"
//! * storage flags: 0x5x/0x6x = per row; 0x0x/0x1x/0x2x = absent; 0x3x =
//!   constant inline in the schema
//! * rows_off/str_off/data_off are relative to table_start + 8
//! * the pool starts with "<NULL>\0" + the table name; empty strings point
//!   at a bare empty pool entry

pub const M0: u32 = 0x0000_655F;
pub const T0: u32 = 0x0000_4115;

/// Stream multiplier state `m` after `pos` bytes from a 0x655F start
/// (m = 0x655F * 0x4115^pos mod 2^32 — exact, no iteration cost).
pub fn m_at(pos: u64) -> u32 {
    let (mut e, mut r, mut b) = (pos, 1u64, T0 as u64);
    while e > 0 {
        if e & 1 == 1 {
            r = (r * b) & 0xFFFF_FFFF;
        }
        b = (b * b) & 0xFFFF_FFFF;
        e >>= 1;
    }
    ((M0 as u64 * r) & 0xFFFF_FFFF) as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scramble {
    Plain,
    WholeCont,
    WholeRestart,
    BodyCont,
    BodyRestart,
    FixedCont,
    FixedRestart,
}

pub const ALL_SCRAMBLE: [Scramble; 7] = [
    Scramble::Plain,
    Scramble::WholeCont,
    Scramble::WholeRestart,
    Scramble::BodyCont,
    Scramble::BodyRestart,
    Scramble::FixedCont,
    Scramble::FixedRestart,
];

/// XOR `buf` in place, advancing the keystream from multiplier `m`.
fn xor_from(buf: &mut [u8], mut m: u32) {
    for b in buf.iter_mut() {
        *b ^= m as u8;
        m = m.wrapping_mul(T0);
    }
}

/// Apply the descramble mode to a copy of the table bytes whose absolute
/// file offset is `abs`. Symmetric with `scramble_mode_in_place`.
pub(crate) fn descramble_copy(buf: &[u8], abs: u64, mode: Scramble) -> Vec<u8> {
    let mut out = buf.to_vec();
    let phase_cont = m_at(abs.saturating_sub(0x10));
    match mode {
        Scramble::Plain => {}
        Scramble::WholeCont => xor_from(&mut out, phase_cont),
        Scramble::WholeRestart => xor_from(&mut out, M0),
        Scramble::BodyCont => {
            if out.len() > 4 {
                xor_from(&mut out[4..], m_at(abs.saturating_sub(0x10) + 4));
            }
        }
        Scramble::BodyRestart => {
            if out.len() > 4 {
                xor_from(&mut out[4..], M0);
            }
        }
        Scramble::FixedCont => {
            if out.len() > 0x20 {
                xor_from(&mut out[0x20..], m_at(abs.saturating_sub(0x10) + 0x20));
            }
        }
        Scramble::FixedRestart => {
            if out.len() > 0x20 {
                xor_from(&mut out[0x20..], M0);
            }
        }
    }
    out
}

/// Scramble the table at `abs` (length `table_len` = 8 + @UTF size) inside
/// `out` according to `mode`. Symmetric with `descramble_copy`.
pub fn scramble_mode_in_place(out: &mut [u8], abs: usize, table_len: usize, mode: Scramble) {
    let end = (abs + table_len).min(out.len());
    if end <= abs {
        return;
    }
    let phase_cont = m_at(abs.saturating_sub(0x10) as u64);
    match mode {
        Scramble::Plain => {}
        Scramble::WholeCont => xor_from(&mut out[abs..end], phase_cont),
        Scramble::WholeRestart => xor_from(&mut out[abs..end], M0),
        Scramble::BodyCont => {
            if end > abs + 4 {
                xor_from(&mut out[abs + 4..end], m_at(abs.saturating_sub(0x10) as u64 + 4));
            }
        }
        Scramble::BodyRestart => {
            if end > abs + 4 {
                xor_from(&mut out[abs + 4..end], M0);
            }
        }
        Scramble::FixedCont => {
            if end > abs + 0x20 {
                xor_from(&mut out[abs + 0x20..end], m_at(abs.saturating_sub(0x10) as u64 + 0x20));
            }
        }
        Scramble::FixedRestart => {
            if end > abs + 0x20 {
                xor_from(&mut out[abs + 0x20..end], M0);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Int(u64),
    Str(String),
    Data(Vec<u8>),
}

impl Val {
    fn zero(typ: u8) -> Val {
        match typ {
            0x0A => Val::Str(String::new()),
            0x0B => Val::Data(Vec::new()),
            _ => Val::Int(0),
        }
    }
    pub fn typ(&self) -> u8 {
        match self {
            Val::Str(_) => 0x0A,
            Val::Data(_) => 0x0B,
            Val::Int(v) => {
                if *v < 0x100 {
                    0x00
                } else if *v < 0x1_0000 {
                    0x02
                } else if *v < 0x1_0000_0000 {
                    0x04
                } else {
                    0x06
                }
            }
        }
    }
    pub fn type_width(typ: u8) -> usize {
        match typ {
            0x00 | 0x01 => 1,
            0x02 | 0x03 => 2,
            0x04 | 0x05 | 0x08 | 0x0A => 4,
            _ => 8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Utf {
    /// the table's own name from its string pool ("CpkHeader", "CpkTocInfo"…)
    pub name: String,
    /// column name + full flag byte (store<<4 | typ), schema order
    pub cols: Vec<(String, u8)>,
    pub rows: Vec<Vec<(String, Val)>>,
}

fn u32be(b: &[u8], i: usize) -> Result<u32, String> {
    b.get(i..i + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("@UTF: read past end at +{i}"))
}

/// Parse the fully-descrambled table bytes `work` (the table only, starting
/// at the @UTF magic) whose absolute file offset is `tb`.
fn parse_work(work: &[u8], tb: usize) -> Result<(Utf, usize), String> {
    let size = u32be(work, 4)? as usize;
    if size < 0x18 || size > work.len().saturating_sub(8) {
        return Err(format!("@UTF at {tb:#x}: implausible size {size}"));
    }
    let rows_off = u32be(work, 8)? as usize;
    let str_off = u32be(work, 12)? as usize;
    let data_off = u32be(work, 16)? as usize;
    let ncols = u16::from_be_bytes([work[0x18], work[0x19]]) as usize;
    let roww = u16::from_be_bytes([work[0x1A], work[0x1B]]) as usize;
    let nrows = u32be(work, 0x1C)? as usize;
    if ncols == 0 || ncols > 4096 || nrows > 4_000_000 || roww == 0 || roww > 65535 {
        return Err(format!(
            "@UTF at {tb:#x}: implausible shape (cols={ncols} rows={nrows} roww={roww})"
        ));
    }
    let base = 8usize; // offsets are relative to work[8..]
    let table_name = {
        let name_off = u32be(work, 0x14)? as usize;
        let at = base + str_off + name_off;
        let end = work[at..]
            .iter()
            .position(|&b| b == 0)
            .map(|p| at + p)
            .ok_or("@UTF: table name has no end")?;
        String::from_utf8_lossy(&work[at..end]).into_owned()
    };
    let pool = base + str_off;
    let data = base + data_off;
    if pool > work.len() || data > work.len() {
        return Err(format!("@UTF at {tb:#x}: pool/data out of range"));
    }
    if base + rows_off + roww.saturating_mul(nrows) > work.len() {
        return Err(format!("@UTF at {tb:#x}: rows region out of range"));
    }

    let mut p = 0x20usize;
    let mut cols: Vec<(String, u8)> = Vec::with_capacity(ncols);
    for _ in 0..ncols {
        if p + 5 > work.len() {
            return Err("@UTF: schema truncated".into());
        }
        let flag = work[p];
        let name_off = u32be(work, p + 1)? as usize;
        p += 5;
        let store = flag >> 4;
        let typ = flag & 0x0F;
        if !matches!(typ, 0..=8 | 0x0A | 0x0B) {
            return Err(format!("@UTF: bad column type {typ:#x}"));
        }
        if !matches!(store, 0 | 1 | 2 | 3 | 5 | 6) {
            return Err(format!("@UTF: unknown storage {store:#x}"));
        }
        let cname = pool_str(work, pool + name_off)?;
        if cname.is_empty() || cname.len() > 64 || !cname.chars().all(|c| c.is_ascii_graphic()) {
            return Err(format!("@UTF: implausible column name '{cname}'"));
        }
        if store == 3 {
            p += Val::type_width(typ);
        }
        cols.push((cname, flag));
    }

    // constant values (store 3) read from the schema tail we skipped
    let mut consts: Vec<(String, Val)> = Vec::new();
    let mut q = 0x20usize;
    for (cname, flag) in &cols {
        let store = flag >> 4;
        let typ = flag & 0x0F;
        q += 5;
        if store == 3 {
            let v = read_typed(work, &mut q, typ, pool, data)?;
            consts.push((cname.clone(), v));
        }
    }

    let mut rows = Vec::with_capacity(nrows);
    for i in 0..nrows {
        let mut rp = base + rows_off + i * roww;
        if rp + roww > work.len() {
            return Err(format!("@UTF: row {i} out of range"));
        }
        let mut row = Vec::with_capacity(cols.len());
        for (cname, flag) in &cols {
            let store = flag >> 4;
            let typ = flag & 0x0F;
            let v = match store {
                0 | 1 | 2 => Val::zero(typ),
                3 => consts
                    .iter()
                    .find(|(k, _)| k == cname)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| Val::zero(typ)),
                _ => read_typed(work, &mut rp, typ, pool, data)?,
            };
            row.push((cname.clone(), v));
        }
        rows.push(row);
    }
    Ok((Utf { name: table_name, cols, rows }, 8 + size))
}

impl Utf {
    /// Parse the @UTF table whose absolute file offset is `tb` (the "@UTF"
    /// magic position, right after a 16-byte section sig). `buf` is the whole
    /// file. Tries every known scramble convention, deep-validates each
    /// candidate and returns the table, its total byte length (8 + size) and
    /// the scramble convention that matched (rebuilds must reuse it).
    pub fn parse_table(buf: &[u8], tb: usize) -> Result<(Utf, usize, Scramble), String> {
        match Self::parse_table_all(buf, tb).into_iter().next() {
            Some(r) => Ok(r),
            None => Self::parse_table_err(buf, tb),
        }
    }

    /// Try every scramble convention and return ALL tables that deeply
    /// validate, in `ALL_SCRAMBLE` order. Callers score the candidates when
    /// the right convention is ambiguous (official vs community writers).
    pub fn parse_table_all(buf: &[u8], tb: usize) -> Vec<(Utf, usize, Scramble)> {
        let mut out = Vec::new();
        if tb + 0x20 > buf.len() {
            return out;
        }
        for &mode in ALL_SCRAMBLE.iter() {
            let window_len = (buf.len() - tb).min(0x40);
            let head = descramble_copy(&buf[tb..tb + window_len], tb as u64, mode);
            if &head[..4] != b"@UTF" {
                continue;
            }
            let size = match u32be(&head, 4) {
                Ok(s) => s as usize,
                Err(_) => continue,
            };
            if size < 0x18 || size > buf.len().saturating_sub(tb + 8) {
                continue;
            }
            let total = 8 + size;
            let work = descramble_copy(&buf[tb..tb + total], tb as u64, mode);
            if let Ok(r) = parse_work(&work, tb) {
                out.push((r.0, r.1, mode));
            }
        }
        out
    }

    fn parse_table_err(buf: &[u8], tb: usize) -> Result<(Utf, usize, Scramble), String> {
        if tb + 0x20 > buf.len() {
            return Err(format!("@UTF at {tb:#x}: truncated header"));
        }
        let mut last_err = String::new();
        for &mode in ALL_SCRAMBLE.iter() {
            let window_len = (buf.len() - tb).min(0x40);
            let head = descramble_copy(&buf[tb..tb + window_len], tb as u64, mode);
            if &head[..4] != b"@UTF" {
                continue;
            }
            let size = match u32be(&head, 4) {
                Ok(s) => s as usize,
                Err(_) => continue,
            };
            if size < 0x18 || size > buf.len().saturating_sub(tb + 8) {
                continue;
            }
            let total = 8 + size;
            let work = descramble_copy(&buf[tb..tb + total], tb as u64, mode);
            match parse_work(&work, tb) {
                Ok(r) => return Ok((r.0, r.1, mode)),
                Err(e) => last_err = e,
            }
        }
        if last_err.is_empty() {
            Err(format!(
                "@UTF at {tb:#x}: no scramble convention matched (magic not found plain or descrambled)"
            ))
        } else {
            Err(format!("@UTF at {tb:#x}: {last_err}"))
        }
    }

    pub fn get(row: &[(String, Val)], name: &str) -> Val {
        row.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| Val::Int(0))
    }
    /// Sets one cell by row index and column name.
    pub fn set(&mut self, row: usize, column: &str, value: Val) {
        if let (Some(r), Some(c)) = (self.rows.get_mut(row), self.cols.iter().position(|(k, _)| k == column)) {
            r[c].1 = value;
        }
    }

    /// A new row for this table: every column present, constants copied from
    /// the first row, in-row cells zeroed — the same idea as cpk_patch.py's
    /// `Table.blank_row`, keyed by column name.
    pub fn blank_row(&self) -> Vec<(String, Val)> {
        let first = self.rows.first();
        self.cols
            .iter()
            .map(|(name, flag)| {
                let store = flag >> 4;
                let typ = flag & 0x0F;
                if store == 3 {
                    // constant: the value every row shares (typed zero when
                    // the template has no rows yet)
                    let v = first.map(|r| Utf::get(r, name)).unwrap_or(match typ {
                        0x0A => Val::Str(String::new()),
                        _ => Val::Int(0),
                    });
                    (name.clone(), v)
                } else if store == 5 {
                    // in-row: zero by type
                    let v = match typ {
                        0x0A => Val::Str(String::new()),
                        0x0B => Val::Data(Vec::new()),
                        _ => Val::Int(0),
                    };
                    (name.clone(), v)
                } else {
                    // absent: kept for round-tripping, not written per-row
                    (name.clone(), Val::Int(0))
                }
            })
            .collect()
    }

    /// The stored name of the file this entry's key denotes — helper for
    /// callers that display or hash paths.
    /// Re-encodes this parsed table (same column set and flags; constants
    /// come from the rows) — the in-place-edit path for real archives.
    pub fn encode(&self) -> Vec<u8> {
        let fixed: Vec<(&str, u8)> =
            self.cols.iter().map(|(n, f)| (n.as_str(), *f)).collect();
        Utf::build_fixed(&self.name, &self.rows, &[], &fixed)
    }

    pub fn get_i(row: &[(String, Val)], name: &str) -> u64 {
        match Utf::get(row, name) {
            Val::Int(v) => v,
            _ => 0,
        }
    }
    pub fn get_s(row: &[(String, Val)], name: &str) -> String {
        match Utf::get(row, name) {
            Val::Str(s) => s,
            _ => String::new(),
        }
    }

    /// Build a per-row-storage @UTF table. Columns present in `rows` are
    /// stored per row (flag 0x5x); `absent` columns are emitted with flag
    /// 0x1x and no row bytes (matches the real game tables, e.g. UserString).
    /// The pool starts with "<NULL>\0<name>\0" like the real files, and the
    /// header's name field points at the table name.
    pub fn build(name: &str, rows: &[Vec<(String, Val)>], absent: &[(String, u8)]) -> Vec<u8> {
        Self::build_fixed::<&str>(name, rows, absent, &[])
    }

    /// Build with per-column fixed store flags. `fixed` entries are
    /// `(column, flag)` where flag = 0x50|type for per-row columns (the value
    /// width is then FIXED instead of derived from the value — CpkMaker
    /// always writes u64 offsets / u32 sizes regardless of magnitude) or an
    /// absent-store flag (0x0x/0x1x/0x2x) to add an absent column. The column
    /// ORDER follows `fixed` first (matching CRI's schema order), then any
    /// remaining row columns.
    pub fn build_fixed<N: AsRef<str>>(
        name: &str,
        rows: &[Vec<(String, Val)>],
        absent: &[(String, u8)],
        fixed: &[(N, u8)],
    ) -> Vec<u8> {
        // Column list: `fixed` entries in their exact order (per-row AND
        // absent interleaved — this preserves CRI's schema order), then any
        // row-discovered columns, then extra absent columns.
        let mut cols: Vec<(String, u8)> = Vec::new();
        for (k, f) in fixed {
            cols.push((k.as_ref().to_string(), *f));
        }
        for r in rows {
            for (k, _) in r {
                if !cols.iter().any(|(c, _)| c == k) {
                    let t = Utf::get(r, k).typ();
                    cols.push((k.clone(), 0x50 | t));
                }
            }
        }
        for (k, f) in absent {
            if !cols.iter().any(|(c, _)| c == k) {
                cols.push((k.clone(), *f));
            }
        }
        // widen non-fixed row columns to the widest value seen
        for r in rows {
            for (k, _) in r {
                if let Some((_, f)) = cols.iter_mut().find(|(c, _)| c == k) {
                    if *f >> 4 == 5 && !fixed.iter().any(|(n, _)| n.as_ref() == k) {
                        let t = Utf::get(r, k).typ();
                        if t > (*f & 0x0F) {
                            *f = 0x50 | t;
                        }
                    }
                }
            }
        }
        let mut pool: Vec<u8> = Vec::new();
        let mut refs: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        pool.extend_from_slice(b"<NULL>\0");
        refs.insert("<NULL>".into(), 0);
        pool.extend_from_slice(name.as_bytes());
        pool.push(0);
        let name_off = 7u32;
        for (k, _) in &cols {
            if k != "<NULL>" && !refs.contains_key(k) {
                refs.insert(k.clone(), pool.len() as u32);
                pool.extend_from_slice(k.as_bytes());
                pool.push(0);
            }
        }
        for r in rows {
            for (k, f) in &cols {
                let is_str = (*f & 0x0F) == 0x0A;
                if is_str && (*f >> 4 == 5 || *f >> 4 == 3) {
                    if let Val::Str(s) = &Utf::get(r, k) {
                        if !refs.contains_key(s) {
                            refs.insert(s.clone(), pool.len() as u32);
                            pool.extend_from_slice(s.as_bytes());
                            pool.push(0);
                        }
                    }
                }
            }
        }

        // schema + row width; const columns (store 3) carry their value
        // inline right after the 5-byte entry (data14 TOC layout)
        let mut schema: Vec<u8> = Vec::new();
        let mut roww = 0usize;
        for (k, f) in &cols {
            let typ = f & 0x0F;
            schema.push(*f);
            schema.extend_from_slice(&refs[k].to_be_bytes());
            if f >> 4 == 5 {
                roww += Val::type_width(typ);
            } else if f >> 4 == 3 {
                // inline const value from the first row (zero/NULL when the
                // table has no rows yet)
                let v = rows.first().map(|r| Utf::get(r, k));
                match v {
                    Some(Val::Str(sv)) if !sv.is_empty() => {
                        schema.extend_from_slice(&refs[sv.as_str()].to_be_bytes())
                    }
                    Some(Val::Int(iv)) => match typ {
                        0x00 | 0x01 => schema.push(iv as u8),
                        0x02 | 0x03 => schema.extend_from_slice(&(iv as u16).to_be_bytes()),
                        0x04 | 0x05 => schema.extend_from_slice(&(iv as u32).to_be_bytes()),
                        0x0A => schema.extend_from_slice(&0u32.to_be_bytes()),
                        _ => schema.extend_from_slice(&iv.to_be_bytes()),
                    },
                    _ => match typ {
                        0x0A => schema.extend_from_slice(&0u32.to_be_bytes()),
                        0x00 | 0x01 => schema.push(0),
                        0x02 | 0x03 => schema.extend_from_slice(&0u16.to_be_bytes()),
                        _ => schema.extend_from_slice(&0u32.to_be_bytes()),
                    },
                }
            }
        }
        let mut rows_blob: Vec<u8> = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        for r in rows {
            for (k, f) in &cols {
                if f >> 4 != 5 {
                    continue;
                }
                let typ = f & 0x0F;
                let v = Utf::get(r, k);
                match (&v, typ) {
                    (Val::Str(s), _) => {
                        rows_blob.extend_from_slice(&refs[s].to_be_bytes());
                    }
                    (Val::Data(dd), 0x0B) => {
                        rows_blob.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        rows_blob.extend_from_slice(&(dd.len() as u32).to_be_bytes());
                        data.extend_from_slice(dd);
                    }
                    (Val::Data(dd), _) => {
                        let n = Val::type_width(typ).max(8);
                        let mut b = [0u8; 8];
                        for (i, x) in dd.iter().take(8).enumerate() {
                            b[i] = *x;
                        }
                        rows_blob.extend_from_slice(&b[..n]);
                    }
                    (Val::Int(v), 0x00 | 0x01) => rows_blob.push(*v as u8),
                    (Val::Int(v), 0x02 | 0x03) => {
                        rows_blob.extend_from_slice(&(*v as u16).to_be_bytes())
                    }
                    (Val::Int(v), 0x04 | 0x05 | 0x08 | 0x0A) => {
                        rows_blob.extend_from_slice(&(*v as u32).to_be_bytes())
                    }
                    (Val::Int(v), _) => rows_blob.extend_from_slice(&v.to_be_bytes()),
                }
            }
        }
        let hdr_size = 0x20 + schema.len();
        let rows_off = hdr_size - 8;
        let str_off = rows_off + rows_blob.len();
        let data_off = str_off + pool.len();
        // payload padded to a multiple of 8 (CpkMaker's table alignment);
        // the size field counts the padded payload (total = 8 + size)
        let size = align8(data_off + data.len());
        let mut t: Vec<u8> = Vec::new();
        t.extend_from_slice(b"@UTF");
        t.extend_from_slice(&(size as u32).to_be_bytes());
        t.extend_from_slice(&(rows_off as u32).to_be_bytes());
        t.extend_from_slice(&(str_off as u32).to_be_bytes());
        t.extend_from_slice(&(data_off as u32).to_be_bytes());
        t.extend_from_slice(&name_off.to_be_bytes());
        t.extend_from_slice(&(cols.len() as u16).to_be_bytes());
        t.extend_from_slice(&(roww as u16).to_be_bytes());
        t.extend_from_slice(&(rows.len() as u32).to_be_bytes());
        t.extend_from_slice(&schema);
        t.extend_from_slice(&rows_blob);
        t.extend_from_slice(&pool);
        t.extend_from_slice(&data);
        t.resize(8 + size, 0); // pad to the declared size
        t
    }
}

/// Pad to a multiple of 8 (CpkMaker's table alignment).
fn align8(v: usize) -> usize {
    if v % 8 == 0 {
        v
    } else {
        v + 8 - (v % 8)
    }
}

fn pool_str(work: &[u8], pos: usize) -> Result<String, String> {
    if pos >= work.len() {
        return Err(format!("@UTF: string offset {pos:#x} out of range"));
    }
    let end = work[pos..]
        .iter()
        .position(|&b| b == 0)
        .map(|i| pos + i)
        .ok_or_else(|| format!("@UTF: unterminated string at {pos:#x}"))?;
    Ok(String::from_utf8_lossy(&work[pos..end]).into_owned())
}

fn read_typed(buf: &[u8], p: &mut usize, typ: u8, pool: usize, data: usize) -> Result<Val, String> {
    let need = |n: usize| -> Result<(), String> {
        if *p + n > buf.len() {
            Err("@UTF: value read past end".into())
        } else {
            Ok(())
        }
    };
    match typ {
        0x00 | 0x01 => {
            need(1)?;
            let v = buf[*p];
            *p += 1;
            Ok(Val::Int(v as u64))
        }
        0x02 | 0x03 => {
            need(2)?;
            let v = u16::from_be_bytes([buf[*p], buf[*p + 1]]) as u64;
            *p += 2;
            Ok(Val::Int(v))
        }
        0x04 | 0x05 | 0x08 => {
            need(4)?;
            let v = u32be(buf, *p)? as u64;
            *p += 4;
            Ok(Val::Int(v))
        }
        0x06 | 0x07 => {
            need(8)?;
            let mut b = [0u8; 8];
            b.copy_from_slice(&buf[*p..*p + 8]);
            let v = u64::from_be_bytes(b);
            *p += 8;
            Ok(Val::Int(v))
        }
        0x0A => {
            need(4)?;
            let so = u32be(buf, *p)? as usize;
            *p += 4;
            // offset 0 is the "<NULL>" placeholder = an empty value
            if so == 0 {
                return Ok(Val::Str(String::new()));
            }
            Ok(Val::Str(pool_str(buf, pool + so)?))
        }
        0x0B => {
            need(8)?;
            let o = u32be(buf, *p)? as usize;
            let s = u32be(buf, *p + 4)? as usize;
            *p += 8;
            if data + o + s > buf.len() {
                return Err("@UTF: data blob out of range".into());
            }
            Ok(Val::Data(buf[data + o..data + o + s].to_vec()))
        }
        t => Err(format!("@UTF: unsupported type {t:#x}")),
    }
}

/// How the 16-byte section sig stores its size field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigStyle {
    /// magic + u32(0) + u32LE(8+table) + u32(0) — observed on tool-built archives
    LeAt8,
    /// magic + u32(0) + u32BE(8+table) + u32(0)
    BeAt8,
    /// magic + u32BE(8+table) + u64(0) — classic CRI
    BeAt4,
    /// magic + u32LE(8+table) + u64(0)
    LeAt4,
}

/// 16-byte plaintext section sig in the requested style + table.
pub fn utf_section_styled(sig: &[u8; 4], table: &[u8], style: SigStyle) -> Vec<u8> {
    let total = (table.len() + 8) as u32;
    let mut v = sig.to_vec();
    match style {
        SigStyle::LeAt8 => {
            // YACpkTool writes 0xFF in the padding word (official files have
            // 0 — both parse the same; mirror YACpkTool for byte parity)
            v.extend_from_slice(&0xFFu32.to_le_bytes());
            v.extend_from_slice(&total.to_le_bytes());
            v.extend_from_slice(&0u32.to_be_bytes());
        }
        SigStyle::BeAt8 => {
            v.extend_from_slice(&0u32.to_be_bytes());
            v.extend_from_slice(&total.to_be_bytes());
            v.extend_from_slice(&0u32.to_be_bytes());
        }
        SigStyle::BeAt4 => {
            v.extend_from_slice(&total.to_be_bytes());
            v.extend_from_slice(&0u64.to_be_bytes());
        }
        SigStyle::LeAt4 => {
            v.extend_from_slice(&total.to_le_bytes());
            v.extend_from_slice(&0u64.to_be_bytes());
        }
    }
    v.extend_from_slice(table);
    v
}

/// 16-byte section sig, CpkMaker-style (LE size at +8).
pub fn utf_section(sig: &[u8; 4], table: &[u8]) -> Vec<u8> {
    utf_section_styled(sig, table, SigStyle::LeAt8)
}

/// Scramble a plain table in place inside `out` (table's absolute offset
/// `abs`), CpkMaker-style: whole table, continuous phase from 0x10.
pub fn scramble_in_place(out: &mut [u8], abs: usize) {
    if abs + 8 > out.len() {
        return;
    }
    let size = u32::from_be_bytes([out[abs + 4], out[abs + 5], out[abs + 6], out[abs + 7]]) as usize;
    scramble_mode_in_place(out, abs, 8 + size, Scramble::WholeCont);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf_round_trip_with_absent_column() {
        let rows = vec![
            vec![
                ("DirName".into(), Val::Str("".into())),
                ("FileName".into(), Val::Str("a.bin".into())),
                ("FileSize".into(), Val::Int(5)),
                ("FileOffset".into(), Val::Int(0x1234)),
            ],
            vec![
                ("DirName".into(), Val::Str("".into())),
                ("FileName".into(), Val::Str("b.bin".into())),
                ("FileSize".into(), Val::Int(3)),
                ("FileOffset".into(), Val::Int(0x2000)),
            ],
        ];
        let absent = vec![("UserString".to_string(), 0x1A_u8)];
        let table = Utf::build("TOC", &rows, &absent);
        // a real-file-shaped buffer: TOC section at 0x800, table at 0x810
        let mut file = vec![0u8; 0x1000];
        let sec = utf_section(b"TOC ", &table);
        file[0x800..0x800 + sec.len()].copy_from_slice(&sec);
        scramble_in_place(&mut file, 0x810);
        assert_ne!(&file[0x810..0x814], b"@UTF");
        let (p, total, mode) = Utf::parse_table(&file, 0x810).expect("parse");
        assert_eq!(mode, Scramble::WholeCont);
        assert_eq!(total, table.len());
        assert_eq!(p.rows.len(), 2);
        assert_eq!(Utf::get_s(&p.rows[0], "FileName"), "a.bin");
        assert_eq!(Utf::get_i(&p.rows[1], "FileOffset"), 0x2000);
        assert_eq!(Utf::get_s(&p.rows[0], "UserString"), ""); // absent
        assert!(p.cols.iter().any(|(n, f)| n == "UserString" && *f == 0x1A));
    }

    #[test]
    fn every_scramble_mode_round_trips() {
        let rows = vec![vec![
            ("FileName".into(), Val::Str("x.bin".into())),
            ("FileSize".into(), Val::Int(2322)),
        ]];
        for mode in ALL_SCRAMBLE {
            let table = Utf::build("CpkTocInfo", &rows, &[]);
            let mut file = vec![0u8; 0x2000];
            let sec = utf_section(b"TOC ", &table);
            file[0x800..0x800 + sec.len()].copy_from_slice(&sec);
            scramble_mode_in_place(&mut file, 0x810, table.len(), mode);
            let (p, _, detected) = Utf::parse_table(&file, 0x810)
                .unwrap_or_else(|e| panic!("{mode:?}: {e}"));
            // The XOR stream is the LOW BYTE of m, whose period is 32. At
            // phases ≡ 0 (mod 32) — e.g. a table at 0x810 — WholeCont and
            // WholeRestart produce identical streams, so the parser may
            // report either canonical representative. Same for the Fixed
            // pair. The rebuild stays byte-identical either way.
            let equivalent = |a: Scramble, b: Scramble| -> bool {
                matches!(
                    (a, b),
                    (Scramble::WholeCont, Scramble::WholeRestart)
                        | (Scramble::WholeRestart, Scramble::WholeCont)
                        | (Scramble::FixedCont, Scramble::FixedRestart)
                        | (Scramble::FixedRestart, Scramble::FixedCont)
                )
            };
            assert!(
                detected == mode || equivalent(detected, mode),
                "{mode:?} detected as {detected:?}"
            );
            assert_eq!(Utf::get_s(&p.rows[0], "FileName"), "x.bin");
            assert_eq!(Utf::get_i(&p.rows[0], "FileSize"), 2322);
        }
    }

    #[test]
    fn plain_table_parses_without_scramble() {
        let rows = vec![vec![("A".into(), Val::Int(1))]];
        let table = Utf::build("X", &rows, &[]);
        let mut file = vec![0u8; 0x1000];
        let sec = utf_section(b"TOC ", &table);
        file[0x800..0x800 + sec.len()].copy_from_slice(&sec);
        let (p, _, mode) = Utf::parse_table(&file, 0x810).expect("plain parse");
        assert_eq!(mode, Scramble::Plain);
        assert_eq!(Utf::get_i(&p.rows[0], "A"), 1);
    }

    #[test]
    fn string_type_takes_max_width() {
        let rows = vec![
            vec![("FileSize".into(), Val::Int(5))],
            vec![("FileSize".into(), Val::Int(2322))],
        ];
        let table = Utf::build("TOC", &rows, &[]);
        let mut sec = utf_section(b"TOC ", &table);
        scramble_in_place(&mut sec, 0x10);
        let (p, _, _) = Utf::parse_table(&sec, 0x10).expect("parse");
        assert_eq!(Utf::get_i(&p.rows[1], "FileSize"), 2322);
    }

    #[test]
    fn parse_rejects_truncated_table() {
        let table = Utf::build("TOC", &[vec![("A".into(), Val::Int(1))]], &[]);
        let sec = utf_section(b"TOC ", &table);
        assert!(Utf::parse_table(&sec[..10], 0x10).is_err());
        assert!(Utf::parse_table(&sec[..0x18], 0x10).is_err());
    }

    #[test]
    fn no_panic_on_garbage() {
        let junk: Vec<u8> = (0..64u8).collect();
        assert!(Utf::parse_table(&junk, 0x10).is_err());
        let mut z = vec![0u8; 0x40];
        assert!(Utf::parse_table(&z, 0x10).is_err());
        z[0x10..0x14].copy_from_slice(b"@UTF");
        assert!(Utf::parse_table(&z, 0x10).is_err());
    }

    #[test]
    fn sig_styles_round_trip() {
        let table = Utf::build("X", &[vec![("A".into(), Val::Int(1))]], &[]);
        for style in [
            SigStyle::LeAt8,
            SigStyle::BeAt8,
            SigStyle::BeAt4,
            SigStyle::LeAt4,
        ] {
            let sec = utf_section_styled(b"TOC ", &table, style);
            // table starts right after the 16-byte sig in every style
            assert_eq!(&sec[0x10..0x14], b"@UTF");
            assert_eq!(sec.len(), 0x10 + table.len());
        }
    }
}
