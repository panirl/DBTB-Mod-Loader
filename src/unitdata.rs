//! Merging of the three character-unit tables the game keeps:
//!
//! - `data/Common/UnitData/CharaPartsList.cptl` — the parts catalogue
//! - `data/Common/UnitData/CharaPartsMaterialPresetList.cpmp` — material presets
//! - `data/Common/UnitData/CharaPresetList.cpl` — per-character presets
//!
//! Each file is a table of entries (`data offset`, `u64 field count`, `name
//! offset`), a blob region (each blob holds `field count` little-endian u64
//! values) and a name pool of records made of NUL-terminated hex identifier
//! strings with small binary fields. Two mods that both touch one of these
//! files normally fight: the game loads only the winning mod's file, so the
//! losing mods' characters crash the game or lose their textures.
//!
//! The merger aligns every provider's entries against the game's own file by
//! record identity — the hex identifiers are stable even where a mod replaces
//! an entry's data — keeps one slot per identity with the highest-priority
//! provider's data in an edited slot, and appends every provider-only entry
//! at the end. Blob and record bytes are copied verbatim: nothing inside an
//! entry is re-serialized, so the game reads exactly the structures it wrote.
//!
//! Alignment walks both tables in parallel with a bounded lookahead, so a mod
//! that inserts a few new entries in the middle still matches slot-for-slot
//! after the insertion point. A reassignment that swaps an entry's reference
//! ids keeps the record's shape (same length) and its primary identifier, so
//! an aligned slot whose record carries the same primary identifier and the
//! same shape is matched as that slot's edit even where the smaller
//! identifiers changed — otherwise the rewritten entry would be appended next
//! to the original, which the game rejects.
//!
//! ## Reassignment mods
//!
//! A second kind of mod edits an EXISTING entry instead of adding one: a
//! survivor-skin preset is pointed at a different in-game model, swapping a
//! few reference ids and dropping or adding a reference — no new content.
//! Mod tools apply that rewrite in place (same record length, same hex
//! identifiers, new binary fields — matched by identity below), or by
//! REPLACING the entry: the rewritten copy keeps the entry's data blob,
//! carries a shortened or lengthened record, and is APPENDED at the end of
//! the file. Appending such a copy next to the entry it replaces leaves the
//! table with two records for one entry key, which stops the game from
//! booting. The merger therefore treats "same data blob + a record that
//! overlaps the slot's own record almost completely + a changed record
//! length" as the same entry rewritten: the copy replaces the slot's record
//! (highest priority wins when several mods reassign the same slot) instead
//! of being appended. A final guard drops any appended entry that still
//! duplicates an entry the table already carries, so a merged table can
//! never leave the merger with two records for one entry.
//!
//! `CharaPresetList.cpl` carries one special record of this kind whose
//! content is a list of pages (one per costume variant slot). Every
//! reassignment mod rewrites it, and two mods rewriting it independently
//! produce records that no entry-level matcher can unify — their page ids
//! differ and the record lengths may be EQUAL. For those the merger drops to
//! page level: the shared header, every mod's pages (highest priority
//! first), then the game's own pages — the exact shape of the game-proven
//! manual combine, and the only way every mod's reassignment stays active at
//! the same time.
//!
//! Layout fidelity matters as much as entry fidelity. The game's own writer
//! (and every mod tool observed) appends entries as **tail pairs**: after the
//! main record region each new entry is stored as its blob followed
//! immediately by its record (`off2 == off1 + fields * 8`). The vanilla
//! tables carry such pairs, and a rebuild that flattens them into the body
//! regions produces a layout the game has never written — the merged file
//! must reproduce the game's region order exactly:
//!
//! `[count][h2][entry table][body blobs][main records][tail pairs]`
//!
//! so entries the base kept in the tail stay tail pairs, and every entry a
//! merge appends becomes a tail pair, exactly like the game's own writer
//! (and the mod tools) do.

/// The three mergeable paths.
pub const UNIT_PATHS: [&str; 3] = [
    "data/Common/UnitData/CharaPartsList.cptl",
    "data/Common/UnitData/CharaPartsMaterialPresetList.cpmp",
    "data/Common/UnitData/CharaPresetList.cpl",
];

/// True when `resolved` is one of the mergeable unit-table paths.
pub fn is_unit_path(resolved: &str) -> bool {
    UNIT_PATHS.iter().any(|p| p.eq_ignore_ascii_case(resolved))
}

/// Largest run of unmatched provider entries tolerated between two matched
/// entries. Real mods insert a handful of entries; a bigger gap means the two
/// files disagree about the layout itself and slot matching stops.
const INSERT_GAP_CAP: usize = 64;

#[derive(Debug, Clone)]
pub struct UdEntry {
    /// data offset (into the file)
    pub off1: u32,
    /// number of u64 values in the blob
    pub fields: u32,
    /// name-record offset (into the file)
    pub off2: u32,
}

#[derive(Debug)]
pub struct UdFile {
    /// second header word (preserved verbatim on rebuild)
    pub h2: u32,
    pub entries: Vec<UdEntry>,
    /// raw file bytes — every offset indexes into this
    data: Vec<u8>,
    /// record pool: (start, end) per distinct record anchor
    records: Vec<(u32, u32)>,
    /// record anchor index per entry (entries can share one record)
    anchor: Vec<usize>,
    /// true for TAIL-PAIR entries: the entry's blob sits inside the record
    /// region and its record follows the blob immediately (`off2 == off1 +
    /// fields * 8`). The game's writer appends new entries this way, so a
    /// faithful rebuild must keep these entries out of the body regions.
    pub tail: Vec<bool>,
}

impl UdFile {
    /// Parse one unit-table file. Fails cleanly on anything that does not
    /// look like the format, so callers can fall back to whole-file rules.
    pub fn parse(data: Vec<u8>) -> Result<UdFile, String> {
        if data.len() < 8 {
            return Err("file too small".into());
        }
        let count = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let h2 = u32::from_le_bytes(data[4..8].try_into().unwrap());
        if count > 1_000_000 || h2 > 1_000_000 {
            return Err(format!("implausible header {count}/{h2}"));
        }
        let table_bytes = 8 + count as usize * 12;
        if table_bytes > data.len() {
            return Err(format!(
                "entry table ({table_bytes} bytes) exceeds the file ({})",
                data.len()
            ));
        }
        let mut entries = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let at = 8 + i * 12;
            let off1 = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
            let fields = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap());
            let off2 = u32::from_le_bytes(data[at + 8..at + 12].try_into().unwrap());
            entries.push(UdEntry { off1, fields, off2 });
        }
        let min_off2 = entries
            .iter()
            .map(|e| e.off2 as usize)
            .min()
            .unwrap_or(data.len());
        if min_off2 < table_bytes || min_off2 > data.len() {
            return Err(format!("record pool at {min_off2:#x} overlaps the table"));
        }
        for e in &entries {
            let end = e.off1 as usize + e.fields as usize * 8;
            if end > data.len() {
                return Err(format!("blob at {:#x} exceeds the file", e.off1));
            }
            if (e.off2 as usize) < min_off2 {
                return Err("record offset before the pool".into());
            }
        }
        // record anchors: every distinct off2. A record whose anchor lies
        // below the pool end ends at the next anchor (or where the pool
        // ends); anchors inside the tail region (some writers park the last
        // few blob+record units there, interleaved) end at the next tail
        // boundary (a tail blob start, a tail record start, or EOF).
        let tail_start = entries
            .iter()
            .filter(|e| e.fields > 0 && (e.off1 as usize) >= min_off2)
            .map(|e| e.off1 as usize)
            .min()
            .unwrap_or(data.len());
        let mut anchors: Vec<u32> = entries.iter().map(|e| e.off2).collect();
        anchors.sort_unstable();
        anchors.dedup();
        let mut tail_bounds: Vec<usize> = entries
            .iter()
            .filter(|e| e.fields > 0 && (e.off1 as usize) >= tail_start)
            .flat_map(|e| [e.off1 as usize, e.off2 as usize])
            .collect();
        tail_bounds.push(data.len());
        tail_bounds.sort_unstable();
        tail_bounds.dedup();
        let mut records: Vec<(u32, u32)> = Vec::with_capacity(anchors.len());
        for (k, &a) in anchors.iter().enumerate() {
            let a = a as usize;
            let end = if a >= tail_start {
                tail_bounds
                    .iter()
                    .copied()
                    .find(|b| *b > a)
                    .unwrap_or(data.len())
            } else if k + 1 < anchors.len() {
                (anchors[k + 1] as usize).min(tail_start)
            } else {
                tail_start
            };
            if end <= a {
                return Err(format!("empty record at {a:#x}"));
            }
            records.push((a as u32, end as u32));
        }
        let mut anchor = Vec::with_capacity(entries.len());
        for e in &entries {
            match anchors.binary_search(&e.off2) {
                Ok(i) => anchor.push(i),
                Err(_) => return Err(format!("record {:#x} not indexed", e.off2)),
            }
        }
        // tail-pair classification (see the module docs): a non-empty blob
        // inside the record region, or — for empty blobs — a record anchored
        // inside it
        let tail: Vec<bool> = entries
            .iter()
            .map(|e| {
                if e.fields > 0 {
                    (e.off1 as usize) >= tail_start
                } else {
                    (e.off2 as usize) >= tail_start
                }
            })
            .collect();
        Ok(UdFile { h2, entries, data, records, anchor, tail })
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn blob(&self, i: usize) -> &[u8] {
        let e = &self.entries[i];
        let s = e.off1 as usize;
        &self.data[s..s + e.fields as usize * 8]
    }

    pub fn record(&self, i: usize) -> &[u8] {
        let (s, e) = self.records[self.anchor[i]];
        &self.data[s as usize..e as usize]
    }

    /// The entry's identity: every hex identifier string in its record, in
    /// order. Stable across mods — a tool that replaces an entry's data keeps
    /// the record's identifiers, and a new entry carries new ones.
    pub fn identity(&self, i: usize) -> Vec<&[u8]> {
        let rec = self.record(i);
        let mut out = Vec::new();
        let mut run: Option<usize> = None;
        for (k, &b) in rec.iter().enumerate() {
            // the game's identifiers are upper-case hex; accept digits too —
            // all-digit names like "9999…99" are just as valid as "AAAA…AA"
            let hex = b.is_ascii_digit() || (b.is_ascii_hexdigit() && b.is_ascii_uppercase());
            if hex && run.is_none() {
                run = Some(k);
            }
            if (!hex || k + 1 == rec.len()) && run.is_some() {
                let s = run.take().unwrap();
                let e = if hex { k + 1 } else { k };
                if e - s >= 6 {
                    out.push(&rec[s..e]);
                }
            }
        }
        out
    }

    /// Compact identity key (joined runs) for comparisons and dedup maps.
    pub fn identity_key(&self, i: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for r in self.identity(i) {
            if !out.is_empty() {
                out.push(1);
            }
            out.extend_from_slice(r);
        }
        out
    }
}

/// One provider of the same unit table, in ascending priority: the last
/// provider that carries a slot's identity wins that slot's data.
pub struct Provider<'a> {
    pub label: String,
    pub file: &'a UdFile,
}

#[derive(Default, Debug)]
pub struct MergeStats {
    /// per provider: slots whose data replaced the base's own
    pub edited: Vec<(String, usize)>,
    /// per provider: entries appended (identity unknown to everything before)
    pub added: Vec<(String, usize)>,
    /// provider entries skipped because their identity already existed
    pub duplicates: usize,
    /// per provider: appended entries dropped by the final duplicate guard —
    /// each one duplicated an entry the table already carries
    pub net_dropped: Vec<(String, usize)>,
    /// provider costume-list records combined into one page-level record
    /// (see the `costume-list records` section) instead of being appended or
    /// fighting over the slot
    pub costume_merged: usize,
}

/// (common prefix, common suffix) byte counts shared by two records.
fn record_overlap(a: &[u8], b: &[u8]) -> (usize, usize) {
    let m = a.len().min(b.len());
    let mut p = 0;
    while p < m && a[p] == b[p] {
        p += 1;
    }
    let mut s = 0;
    while s < m - p && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        s += 1;
    }
    (p, s)
}

/// Records shorter than this overlap by coincidence too easily for the
/// rewritten-entry test to mean anything.
const REWRITE_MIN_RECORD: usize = 64;
/// Fraction of the shorter record that must be shared (prefix + suffix) for
/// two records to count as the same entry rewritten.
const REWRITE_RATIO: f64 = 0.9;

/// True when two entries are the SAME entry with different bytes: identical
/// data blob and a record that overlaps the other's almost completely.
/// Vanilla carries near-identical record pairs (shared template ids), so the
/// blob-equality requirement is what makes the test meaningful — a rewrite
/// keeps the entry's data and changes only its record.
fn same_entry_bytes(rec_a: &[u8], blob_a: &[u8], rec_b: &[u8], blob_b: &[u8]) -> bool {
    if blob_a != blob_b {
        return false;
    }
    if rec_a == rec_b {
        return true;
    }
    let m = rec_a.len().min(rec_b.len());
    if m < REWRITE_MIN_RECORD {
        return false;
    }
    let (p, s) = record_overlap(rec_a, rec_b);
    (p + s) as f64 / m as f64 >= REWRITE_RATIO
}

/// The rewritten-entry test used while aligning: like [`same_entry_bytes`]
/// but requires the record LENGTH to change. An in-place edit keeps the
/// length and is matched by identity; a replacement tool write (truncated or
/// extended record appended at the end of the file) changes it. Vanilla's
/// own near-identical record pairs keep equal lengths, so this extra
/// condition keeps the test from matching two different vanilla entries.
fn is_rewrite(prov_rec: &[u8], prov_blob: &[u8], base_rec: &[u8], base_blob: &[u8]) -> bool {
    prov_rec.len() != base_rec.len()
        && same_entry_bytes(prov_rec, prov_blob, base_rec, base_blob)
}

// ---- costume-list records ------------------------------------------------
//
// `CharaPresetList.cpl` ends with one special entry whose record is a
// SCHEMA'D HEADER followed by PAGES. A page is
//
//     [36-byte hex id + 4 NULs][36-byte hex id + 4 NULs]
//     [k × little-endian u64 preset references]
//     [24 × 36-byte hex id + 4 NULs]
//
// (72 + 8k + 864 bytes) and the pages tile the record exactly. Every
// reassignment mod rewrites that one record — the page ids and the preset
// references are what the mod swaps. Two mods doing it independently produce
// records that entry-level matching cannot unify: the page ids differ, so
// identities differ, and the record lengths may be EQUAL, which defeats the
// length-change condition of [`is_rewrite`]. Appending both copies (what the
// generic machinery would do) leaves the table carrying the same entry twice
// — the game stops booting. The game-proven combine is page level: shared
// header, then every mod's pages, then the game's own pages, byte-identical
// pages kept once.

/// A record field start holding a 32-char upper-hex id followed by 4 NULs.
fn is_id_field(d: &[u8], at: usize) -> bool {
    at + 36 <= d.len()
        && d[at..at + 32]
            .iter()
            .all(|&b| b.is_ascii_digit() || (b.is_ascii_hexdigit() && b.is_ascii_uppercase()))
        && d[at + 32..at + 36] == [0, 0, 0, 0]
}

/// A small little-endian u64 field (preset reference): the high half is zero.
/// Real id strings never have a zero high half, and real references are far
/// below 2^32, so the two never confuse the parser.
fn is_small_u64(d: &[u8], at: usize) -> bool {
    at + 8 <= d.len() && d[at + 4..at + 8] == [0, 0, 0, 0]
}

/// Length of the page starting at `at`, when one does.
fn page_len_at(d: &[u8], at: usize) -> Option<usize> {
    if !is_id_field(d, at) || !is_id_field(d, at + 36) {
        return None;
    }
    let mut q = at + 72;
    while is_small_u64(d, q) {
        q += 8;
    }
    for k in 0..24 {
        if !is_id_field(d, q + k * 36) {
            return None;
        }
    }
    Some(q + 24 * 36 - at)
}

/// Parse a costume-list record into (header length, page byte ranges).
/// The pages must tile the record exactly — anything else is not one.
pub fn costume_pages(rec: &[u8]) -> Option<(usize, Vec<(usize, usize)>)> {
    if rec.len() < 64 + 936 {
        return None;
    }
    for h in 64..rec.len() - 936 + 1 {
        if !is_id_field(rec, h) {
            continue;
        }
        let mut pages = Vec::new();
        let mut p = h;
        while p < rec.len() {
            match page_len_at(rec, p) {
                Some(l) => {
                    pages.push((p, l));
                    p += l;
                }
                None => break,
            }
        }
        if p == rec.len() && !pages.is_empty() {
            return Some((h, pages));
        }
    }
    None
}

/// Combine costume-list records: the shared header, then every provider's
/// pages in ascending priority, then the game's own pages — the exact shape
/// of the game-proven manual combine, which repeats a mod's identical pages
/// (the costume list carries one page per variant slot, and the game counts
/// them). Every member must parse with the SAME header bytes; otherwise the
/// combine refuses (None) and the caller falls back.
pub fn costume_merge(prov_recs: &[&[u8]], base_rec: Option<&[u8]>) -> Option<Vec<u8>> {
    let mut header: Option<&[u8]> = None;
    let mut all: Vec<(&[u8], Vec<(usize, usize)>)> = Vec::new();
    for r in prov_recs.iter().chain(base_rec.iter()) {
        let (h, pages) = costume_pages(r)?;
        match header {
            None => header = Some(&r[..h]),
            Some(first) if &r[..h] == first => {}
            Some(_) => return None,
        }
        all.push((r, pages));
    }
    let header = header?;
    let mut out = header.to_vec();
    for (r, pages) in &all {
        for (start, len) in pages {
            out.extend_from_slice(&r[*start..*start + *len]);
        }
    }
    Some(out)
}

pub struct MergeOut {
    pub bytes: Vec<u8>,
    pub stats: MergeStats,
}

/// Merge the base file (the game's own — or, when the game file cannot be
/// read, the highest-priority provider) with every provider in ascending
/// priority. Base slots keep their positions; only the data of an edited slot
/// and the appended entries differ from the base.
pub fn merge(base: &UdFile, providers: &[Provider]) -> Result<MergeOut, String> {
    merge_with_mode(base, providers, true)
}

/// Additions-only merge: provider entries are matched against the base as
/// usual, but NO base slot is ever replaced — providers only contribute
/// entries the base does not have yet. Used when the game's own copy of the
/// table is unavailable: without it, an untouched provider slot cannot be
/// told apart from a deliberate edit, and letting providers overwrite slots
/// would let one mod silently erase another mod's changes.
pub fn merge_additions_only(base: &UdFile, providers: &[Provider]) -> Result<MergeOut, String> {
    merge_with_mode(base, providers, false)
}

fn merge_with_mode(base: &UdFile, providers: &[Provider], allow_edits: bool) -> Result<MergeOut, String> {
    let mut stats = MergeStats {
        edited: providers.iter().map(|p| (p.label.clone(), 0)).collect(),
        added: providers.iter().map(|p| (p.label.clone(), 0)).collect(),
        duplicates: 0,
        net_dropped: providers.iter().map(|p| (p.label.clone(), 0)).collect(),
        costume_merged: 0,
    };

    // slot_match[pi][i] = provider entry index matching base slot i
    let mut slot_match: Vec<Vec<Option<usize>>> = Vec::with_capacity(providers.len());
    // additions in order: (provider, entry) — deduped by record bytes. Two
    // providers may append the same entry with different data: providers are
    // in ascending priority, so the LATER (higher-priority) one replaces the
    // earlier addition.
    let mut additions: Vec<(usize, usize)> = Vec::new();
    let mut seen: std::collections::HashMap<Vec<u8>, usize> = std::collections::HashMap::new();
    for i in 0..base.count() {
        seen.insert(base.record(i).to_vec(), usize::MAX); // the base itself
    }
    // push a provider entry as an addition, unless it is really one of:
    //   1. the exact record of the base or a previous addition — skipped,
    //      or (different data, higher priority) replaces the earlier
    //      addition;
    //   2. a REWRITTEN copy of an unclaimed base slot (same blob, record
    //      almost fully overlapping, different length — see [`is_rewrite`]):
    //      the slot's record is replaced in place. Appending it instead
    //      would leave the original AND the copy in the table, which the
    //      game rejects;
    //   3. a rewritten copy of a previous addition (two mods reassigning
    //      the same entry): the higher-priority copy replaces the earlier.
    // Everything else is appended as a genuinely new entry.
    let push_addition = |pi: usize,
                         a: usize,
                         match_row: &mut [Option<usize>],
                         additions: &mut Vec<(usize, usize)>,
                         stats: &mut MergeStats,
                         seen: &mut std::collections::HashMap<Vec<u8>, usize>| {
        let rec = providers[pi].file.record(a).to_vec();
        let blob = providers[pi].file.blob(a);
        // 1. exact record already known?
        match seen.get(&rec).copied() {
            Some(prev) if prev != usize::MAX => {
                let (prev_pi, prev_a) = additions[prev];
                let same_data = providers[pi].file.blob(a) == providers[prev_pi].file.blob(prev_a);
                if !same_data && pi > prev_pi {
                    additions[prev] = (pi, a);
                    stats.added[prev_pi].1 = stats.added[prev_pi].1.saturating_sub(1);
                    stats.added[pi].1 += 1;
                    stats.duplicates += 1;
                } else {
                    stats.duplicates += 1;
                }
                return;
            }
            Some(_) => {
                stats.duplicates += 1;
                return;
            }
            None => {}
        }
        // 2. rewritten copy of an unclaimed base slot? Scan from the end:
        //    tools append the rewritten copy at the end of the file, so its
        //    target usually sits near the end too.
        for i in (0..base.count()).rev() {
            if match_row[i].is_none()
                && is_rewrite(&rec, blob, base.record(i), base.blob(i))
            {
                match_row[i] = Some(a);
                return;
            }
        }
        // 3. rewritten copy of an earlier addition?
        if let Some(pos) = additions.iter().position(|&(pp, pa)| {
            is_rewrite(
                &rec,
                blob,
                providers[pp].file.record(pa),
                providers[pp].file.blob(pa),
            )
        }) {
            let (prev_pi, prev_a) = additions[pos];
            let same_data = blob == providers[prev_pi].file.blob(prev_a);
            if !same_data && pi > prev_pi {
                additions[pos] = (pi, a);
                stats.added[prev_pi].1 = stats.added[prev_pi].1.saturating_sub(1);
                stats.added[pi].1 += 1;
                stats.duplicates += 1;
            } else {
                stats.duplicates += 1;
            }
            return;
        }
        // 4. plain addition
        additions.push((pi, a));
        stats.added[pi].1 += 1;
        seen.insert(rec, additions.len() - 1);
    };
    for (pi, p) in providers.iter().enumerate() {
        let mut match_row = vec![None; base.count()];
        let mut j = 0usize;
        // entries of this provider consumed as additions so far; the aligned
        // fallback below only fires while j - i still equals that count
        // (no unexplained drift between the two tables)
        let mut ins = 0usize;
        for i in 0..base.count() {
            if j >= p.file.count() {
                continue;
            }
            // 1. strong identity: the whole record matches byte for byte
            if p.file.record(j) == base.record(i) {
                    match_row[i] = Some(j);
                j += 1;
                continue;
            }
            // 2. look ahead for this base record in the provider (a bounded
            //    run of new entries may sit between the aligned slots)
            let mut found = None;
            for k in (j + 1)..(j + 1 + INSERT_GAP_CAP).min(p.file.count()) {
                if p.file.record(k) == base.record(i) {
                    found = Some(k);
                    break;
                }
            }
            if let Some(k) = found {
                for a in j..k {
                    push_addition(pi, a, &mut match_row, &mut additions, &mut stats, &mut seen);
                }
                ins += k - j;
                match_row[i] = Some(k);
                j = k + 1;
                continue;
            }
            // 3. aligned fallback: a tool can edit an entry's record in place
            //    (same identifier strings, new binary fields — and sometimes a
            //    different record LENGTH, e.g. a preset that gained or lost a
            //    reference list). When the tables are still aligned and both
            //    records carry the same identifier strings, this is the same
            //    entry — matching it keeps one slot per identity. Treating it
            //    as an unknown entry instead would append a SECOND copy of the
            //    same identity at the end of the table, which the game rejects.
            let aligned = j == i + ins;
            if aligned && p.file.identity_key(j) == base.identity_key(i) {
                match_row[i] = Some(j);
                j += 1;
                continue;
            }
            // 3.5 aligned same-shape edit: a reassignment that swaps an
            //    entry's reference ids rewrites the record but keeps its
            //    SHAPE (same length) and its primary identifier, so the
            //    identity fallback above can miss it — and the generic
            //    machinery would append the rewritten entry next to the
            //    original (the game stops booting over the duplicate).
            //    While the tables are slot-for-slot aligned, the provider
            //    entry at the aligned position IS this slot's entry
            //    rewritten: match it as the slot's edit. Requirements that
            //    keep a genuinely NEW entry from stealing the slot: the
            //    record length is unchanged and the entry's primary
            //    identifier string is preserved (every real reassignment
            //    keeps it; a new entry carries a new one). An entry that is
            //    merely the NEIGHBOR's record is excluded — that shape means
            //    the provider deleted this slot, and the walk must fall
            //    through to "the provider lacks this base entry" so the
            //    tables can re-align.
            let first_run = p.file.identity(j).first().map(|r| r.to_vec());
            if allow_edits
                && aligned
                && first_run.is_some()
                && first_run == base.identity(i).first().map(|r| r.to_vec())
                && p.file.record(j).len() == base.record(i).len()
                && (i + 1 >= base.count() || p.file.record(j) != base.record(i + 1))
            {
                match_row[i] = Some(j);
                j += 1;
                continue;
            }
            // 4. rewritten entry: the tool REPLACED this slot's entry — same
            //    data blob, record rewritten to a different length (reference
            //    ids swapped, references added or removed), copy sometimes
            //    appended at the end of the file. Search the same bounded
            //    window the insertion scan uses; entries before the match are
            //    genuinely new and are pushed as additions.
            let mut rewritten = None;
            for k in j..(j + INSERT_GAP_CAP).min(p.file.count()) {
                if is_rewrite(
                    p.file.record(k),
                    p.file.blob(k),
                    base.record(i),
                    base.blob(i),
                ) {
                    rewritten = Some(k);
                    break;
                }
            }
            if let Some(k) = rewritten {
                for a in j..k {
                    push_addition(pi, a, &mut match_row, &mut additions, &mut stats, &mut seen);
                }
                ins += k - j;
                match_row[i] = Some(k);
                j = k + 1;
                continue;
            }
            // not matched: the provider lacks this base entry — keep it
        }
        for a in j..p.file.count() {
            push_addition(pi, a, &mut match_row, &mut additions, &mut stats, &mut seen);
        }
        slot_match.push(match_row);
    }

    // ---- costume-list page combine ------------------------------------
    // Reassignment mods all rewrite the same costume-list record (see the
    // `costume-list records` section). Left to the machinery above, two such
    // mods each end up appended — the table carries the same entry twice and
    // the game stops booting. When costume-shaped records that share the
    // entry's data blob collide, combine them at page level instead: the
    // shared header + every provider's pages + the game's own pages, with
    // byte-identical pages kept once. The combined record takes over the
    // slot; the appended copies are consumed.
    let mut slot_custom: std::collections::HashMap<usize, Vec<u8>> = Default::default();
    let mut add_custom: std::collections::HashMap<(usize, usize), Vec<u8>> = Default::default();
    let mut costume_by_provider: Vec<usize> = vec![0; providers.len()];
    {
        // provider records shaped as costume lists, grouped by their data blob
        let mut by_blob: std::collections::HashMap<&[u8], Vec<(usize, usize)>> = Default::default();
        for (pi, p) in providers.iter().enumerate() {
            for a in 0..p.file.count() {
                if costume_pages(p.file.record(a)).is_some() {
                    by_blob.entry(p.file.blob(a)).or_default().push((pi, a));
                }
            }
        }
        for (blob, mut members) in by_blob {
            // the game's own costume-list slot: same blob, costume-shaped
            // record — and unambiguous (at most one such slot)
            let mut base_slot: Option<usize> = None;
            let mut ambiguous = false;
            for i in 0..base.count() {
                if base.blob(i) == blob && costume_pages(base.record(i)).is_some() {
                    if base_slot.is_some() {
                        ambiguous = true;
                        break;
                    }
                    base_slot = Some(i);
                }
            }
            if ambiguous {
                continue;
            }
            // engage when two or more providers rewrite the record, or when
            // a single provider's rewrite was going to be APPENDED (its copy
            // failed the rewrite match against the game's own record) — in
            // that case the copy's pages join the game's own pages in the
            // slot instead of piling a second copy of the entry onto the
            // table. A single provider that already replaced the slot in
            // place (the game-proven rewrite path) is left untouched.
            let multi = members
                .iter()
                .map(|&(pi, _)| pi)
                .collect::<std::collections::HashSet<_>>()
                .len()
                >= 2;
            let single_appended = members.len() == 1
                && base_slot.is_some()
                && !slot_match[members[0].0].iter().any(|&m| m == Some(members[0].1));
            if !(multi || single_appended) {
                continue;
            }
            // page order: highest-priority provider first, the game's own
            // pages last — the exact order of the game-proven manual combine
            members.sort_by_key(|&(pi, a)| (pi, a));
            members.reverse();
            let prov_recs: Vec<&[u8]> = members
                .iter()
                .map(|&(pi, a)| providers[pi].file.record(a))
                .collect();
            let base_rec = base_slot.map(|i| base.record(i));
            let merged = match costume_merge(&prov_recs, base_rec) {
                Some(m) => m,
                None => continue,
            };
            if let Some(i) = base_slot {
                slot_custom.insert(i, merged.clone());
            }
            // consume the members: appended copies are removed (when no
            // base slot exists the first member carries the combined record
            // instead — as a kept addition with overridden bytes, or as the
            // slot it already rewrote), in-place matches release their slot
            // for the combined record
            let mut carried = false;
            for &(pi, a) in &members {
                if let Some(pos) = additions.iter().position(|&(pp, aa)| pp == pi && aa == a) {
                    if base_slot.is_none() && !carried {
                        add_custom.insert((pi, a), merged.clone());
                        carried = true;
                        costume_by_provider[pi] += 1;
                        stats.costume_merged += 1;
                        continue;
                    }
                    additions.remove(pos);
                    stats.added[pi].1 = stats.added[pi].1.saturating_sub(1);
                } else if let Some(j) = slot_match[pi].iter().position(|&m| m == Some(a)) {
                    slot_match[pi][j] = None;
                    if base_slot.is_none() && !carried {
                        slot_custom.insert(j, merged.clone());
                        carried = true;
                    }
                }
                costume_by_provider[pi] += 1;
                stats.costume_merged += 1;
            }
        }
    }

    // winner per base slot: among the providers whose data actually DIFFERS
    // from the base's own, the highest priority (last) wins. A provider that
    // carries unchanged base content at a slot does not compete — otherwise
    // a newer mod that simply does not touch a slot would erase an older
    // mod's edit of that same slot. In additions-only mode no slot is ever
    // replaced (see merge_additions_only).
    let mut slot_src: Vec<Option<(usize, usize)>> = vec![None; base.count()];
    if allow_edits {
        for (pi, row) in slot_match.iter().enumerate() {
            for (i, m) in row.iter().enumerate() {
                if let Some(j) = *m {
                    let differs = providers[pi].file.blob(j) != base.blob(i)
                        || providers[pi].file.record(j) != base.record(i);
                    if differs {
                        slot_src[i] = Some((pi, j));
                    }
                }
            }
        }
    }
    for (pi, _) in providers.iter().enumerate() {
        stats.edited[pi].1 = slot_src.iter().filter(|s| matches!(s, Some((p, _)) if *p == pi)).count();
        // combined costume-list records count as this provider's edits too
        stats.edited[pi].1 += costume_by_provider[pi];
    }

    // ---- rebuild ------------------------------------------------------
    // Region-faithful layout: [count][h2][table][body blobs][main records]
    // [tail pairs]. Base slots keep the region they came from; entries the
    // merge appends become tail pairs, exactly how the game's own writer and
    // the mod tools store newly added entries.
    let _total_capacity = base.count() + additions.len();
    // blob + record sources per output slot
    #[derive(Clone)]
    enum Src {
        Base(usize),
        /// provider entry that MATCHED a base slot (edit)
        Edit(usize, usize, usize),
        /// provider-only appended entry
        Add(usize, usize),
    }
    let mut srcs: Vec<Src> = Vec::with_capacity(_total_capacity);
    let mut blobs: Vec<&[u8]> = Vec::with_capacity(_total_capacity);
    for i in 0..base.count() {
        let s = match slot_src[i] {
            Some((pi, j)) => Src::Edit(pi, j, i),
            None => Src::Base(i),
        };
        blobs.push(match &s {
            Src::Base(i) => base.blob(*i),
            Src::Edit(pi, j, _) | Src::Add(pi, j) => providers[*pi].file.blob(*j),
        });
        srcs.push(s);
    }
    for (pi, j) in &additions {
        blobs.push(providers[*pi].file.blob(*j));
        srcs.push(Src::Add(*pi, *j));
    }
    // ---- final duplicate guard ----------------------------------------
    // Nothing appended may be a REWRITTEN copy of an entry the table already
    // carries (same data blob, record almost fully overlapping, different
    // length — the reassignment-replacement pattern). Every matcher above
    // funnels those into in-place replacements; a copy can still slip
    // through when its slot was claimed by another provider first, and the
    // game rejects a table that holds the same entry twice. The copy is
    // dropped — the table already holds that entry, nothing is lost. Two
    // entries that merely SHARE a blob (vanilla does this heavily; mods add
    // whole families of presets on one shared blob) or an entry id stay in:
    // only the length-change makes the pair "one entry written twice".
    let mut out_recs: Vec<&[u8]> = Vec::with_capacity(srcs.len());
    for s in &srcs {
        // a combined costume-list record overrides the plain record bytes
        let custom = match s {
            Src::Base(i) | Src::Edit(_, _, i) => {
                slot_custom.get(i).map(|v| v.as_slice())
            }
            Src::Add(pi, j) => add_custom.get(&(*pi, *j)).map(|v| v.as_slice()),
        };
        if let Some(c) = custom {
            out_recs.push(c);
            continue;
        }
        out_recs.push(match s {
            Src::Base(i) => base.record(*i),
            Src::Edit(pi, j, bi) => {
                let pr = providers[*pi].file.record(*j);
                if base.record(*bi) == pr {
                    base.record(*bi)
                } else {
                    pr
                }
            }
            Src::Add(pi, j) => providers[*pi].file.record(*j),
        });
    }
    let mut dropped = vec![false; srcs.len()];
    for k in 0..srcs.len() {
        let Src::Add(pi, _) = srcs[k] else { continue };
        if dropped[k] {
            continue;
        }
        // rewritten copy of a kept (non-appended) slot → drop the copy
        let mut dup_of_kept = false;
        for m in 0..srcs.len() {
            if m == k || dropped[m] || matches!(srcs[m], Src::Add(_, _)) {
                continue;
            }
            if is_rewrite(out_recs[k], blobs[k], out_recs[m], blobs[m]) {
                dup_of_kept = true;
                break;
            }
        }
        if dup_of_kept {
            dropped[k] = true;
            stats.net_dropped[pi].1 += 1;
            stats.duplicates += 1;
            stats.added[pi].1 = stats.added[pi].1.saturating_sub(1);
            continue;
        }
        // rewritten copy of an earlier addition from ANOTHER provider → the
        // later (higher-priority) copy wins; the earlier slot takes over
        // this copy's source. A provider's own additions are its content —
        // families of entries sharing a blob are normal and stay.
        for m in 0..k {
            if dropped[m] || !matches!(srcs[m], Src::Add(_, _)) {
                continue;
            }
            let Src::Add(prev_pi, _) = srcs[m] else { continue };
            if prev_pi == pi {
                continue;
            }
            if is_rewrite(out_recs[k], blobs[k], out_recs[m], blobs[m]) {
                srcs[m] = srcs[k].clone();
                blobs[m] = blobs[k];
                out_recs[m] = out_recs[k];
                dropped[k] = true;
                // the earlier copy's bytes no longer make it into the table
                stats.net_dropped[prev_pi].1 += 1;
                stats.duplicates += 1;
                stats.added[prev_pi].1 = stats.added[prev_pi].1.saturating_sub(1);
                break;
            }
        }
    }
    // compact: dropped slots leave the table entirely
    let mut kept: Vec<Src> = Vec::with_capacity(srcs.len());
    let mut kept_blobs: Vec<&[u8]> = Vec::with_capacity(srcs.len());
    for k in 0..srcs.len() {
        if !dropped[k] {
            kept.push(srcs[k].clone());
            kept_blobs.push(blobs[k]);
        }
    }
    let srcs = kept;
    let blobs = kept_blobs;
    // region membership per output slot: base slots keep theirs, additions
    // land in the tail
    let tails: Vec<bool> = srcs
        .iter()
        .map(|s| match s {
            Src::Base(i) | Src::Edit(_, _, i) => base.tail[*i],
            Src::Add(_, _) => true,
        })
        .collect();
    // main record pool: emit each distinct BODY slot record once, in
    // first-use order. A provider record identical to its slot's base record
    // reuses the base copy so nothing is duplicated. Tail slots carry their
    // record inside their own pair instead.
    let mut records: Vec<&[u8]> = Vec::new();
    // dedup key: 0 = base record anchor, 1 = provider record anchor
    let mut anchor_idx: std::collections::HashMap<(u8, usize, usize), usize> = Default::default();
    let mut slot_rec: Vec<Option<usize>> = Vec::with_capacity(_total_capacity);
    let mut tail_records: Vec<&[u8]> = Vec::new();
    for (k, s) in srcs.iter().enumerate() {
        // a combined costume-list record overrides the plain record bytes
        let custom = match s {
            Src::Base(i) | Src::Edit(_, _, i) => {
                slot_custom.get(i).map(|v| v.as_slice())
            }
            Src::Add(pi, j) => add_custom.get(&(*pi, *j)).map(|v| v.as_slice()),
        };
        let (rec, key) = if let Some(c) = custom {
            // key type 2: one distinct combined record per output slot
            (c, (2u8, k, 0usize))
        } else {
            match s {
                Src::Base(i) => (base.record(*i), (0u8, 0usize, base.anchor[*i])),
                Src::Edit(pi, j, base_i) => {
                    let prov_rec = providers[*pi].file.record(*j);
                    if base.record(*base_i) == prov_rec {
                        (base.record(*base_i), (0u8, 0usize, base.anchor[*base_i]))
                    } else {
                        (prov_rec, (1u8, *pi, providers[*pi].file.anchor[*j]))
                    }
                }
                Src::Add(pi, j) => (
                    providers[*pi].file.record(*j),
                    (1u8, *pi, providers[*pi].file.anchor[*j]),
                ),
            }
        };
        if tails[k] {
            // tail slot: its record is stored inside the pair, never pooled
            tail_records.push(rec);
            slot_rec.push(None);
            continue;
        }
        let idx = match anchor_idx.get(&key) {
            Some(i) => *i,
            None => {
                records.push(rec);
                anchor_idx.insert(key, records.len() - 1);
                records.len() - 1
            }
        };
        slot_rec.push(Some(idx));
    }
    // entries with off2 carrying the pool record index (tail entries get
    // their pair offsets from build_raw)
    let mut entries: Vec<UdEntry> = Vec::with_capacity(_total_capacity);
    for (k, s) in srcs.iter().enumerate() {
        let fields = match s {
            Src::Base(i) => base.entries[*i].fields,
            Src::Edit(pi, j, _) | Src::Add(pi, j) => providers[*pi].file.entries[*j].fields,
        };
        entries.push(UdEntry { off1: 0, fields, off2: slot_rec[k].unwrap_or(0) as u32 });
    }
    // the duplicate guard may have dropped appended slots — the emitted
    // count is the compacted slot list's length, not the pre-guard total
    let bytes = UdFile::build_raw(srcs.len(), base.h2, &entries, &blobs, &records, &tails, &tail_records);
    Ok(MergeOut { bytes, stats })

}

/// How much of `base` the provider also carries: the number of base slots the
/// provider matches (same greedy rules the merger uses) — `matched` out of
/// `base.count()`. The game's own table is contained in every tool-built
/// provider, so the real base aligns essentially completely; a stale or
/// foreign copy with its own additions does not.
pub fn alignment_coverage(base: &UdFile, prov: &UdFile) -> usize {
    let mut j = 0usize;
    let mut ins = 0usize;
    let mut matched = 0usize;
    for i in 0..base.count() {
        if j >= prov.count() {
            break;
        }
        if prov.record(j) == base.record(i) {
            matched += 1;
            j += 1;
            continue;
        }
        let mut found = None;
        for k in (j + 1)..(j + 1 + INSERT_GAP_CAP).min(prov.count()) {
            if prov.record(k) == base.record(i) {
                found = Some(k);
                break;
            }
        }
        if let Some(k) = found {
            matched += 1;
            ins += k - j;
            j = k + 1;
            continue;
        }
        let aligned = j == i + ins;
        if aligned && prov.identity_key(j) == base.identity_key(i) {
            matched += 1;
            j += 1;
        }
    }
    matched
}

impl UdFile {
    /// Serialize the game's own region order:
    /// `[count][h2][entry table][body blobs][main records][tail pairs]`.
    ///
    /// `entries[k].off2` carries the record index into `records` for BODY
    /// slots and is ignored for tail slots; `tails[k]` marks tail-pair slots,
    /// whose record comes from `tail_records` (one per tail slot, in slot
    /// order) and whose `off2` is recomputed as `off1 + fields * 8` — exactly
    /// how the game's writer stores appended entries.
    pub(crate) fn build_raw(
        count: usize,
        h2: u32,
        entries: &[UdEntry],
        blobs: &[&[u8]],
        records: &[&[u8]],
        tails: &[bool],
        tail_records: &[&[u8]],
    ) -> Vec<u8> {
        let table_bytes = 8 + count * 12;
        // pass 1: assign every slot its blob offset and record offset
        let mut blob_off: Vec<u32> = Vec::with_capacity(count);
        let mut rec_at: Vec<u32> = Vec::with_capacity(count);
        let mut body_blob_off = table_bytes as u32;
        let body_blob_bytes: usize = blobs
            .iter()
            .zip(tails)
            .filter(|(_, t)| !**t)
            .map(|(b, _)| b.len())
            .sum();
        let mut rec_off = table_bytes as u32 + body_blob_bytes as u32;
        let mut anchor_off: Vec<u32> = Vec::with_capacity(records.len());
        for r in records {
            anchor_off.push(rec_off);
            rec_off += r.len() as u32;
        }
        let mut tail_off = rec_off;
        let mut t = 0usize; // tail-order index: tail_records is one per tail slot
        for (k, e) in entries.iter().enumerate() {
            if tails[k] {
                blob_off.push(tail_off);
                tail_off += blobs[k].len() as u32;
                // the pair's own record follows the blob immediately
                rec_at.push(tail_off);
                tail_off += tail_records.get(t).map(|r| r.len()).unwrap_or(0) as u32;
                t += 1;
            } else {
                blob_off.push(body_blob_off);
                body_blob_off += e.fields * 8;
                rec_at.push(anchor_off[e.off2 as usize]);
            }
        }
        // pass 2: emit
        let mut out = Vec::with_capacity(tail_off as usize);
        out.extend_from_slice(&(count as u32).to_le_bytes());
        out.extend_from_slice(&h2.to_le_bytes());
        for k in 0..count {
            out.extend_from_slice(&blob_off[k].to_le_bytes());
            out.extend_from_slice(&entries[k].fields.to_le_bytes());
            out.extend_from_slice(&rec_at[k].to_le_bytes());
        }
        for (k, b) in blobs.iter().enumerate() {
            if !tails[k] {
                out.extend_from_slice(b);
            }
        }
        for r in records {
            out.extend_from_slice(r);
        }
        let mut t = 0usize; // tail-order index again, pairs in slot order
        for (k, b) in blobs.iter().enumerate() {
            if tails[k] {
                out.extend_from_slice(b);
                if let Some(r) = tail_records.get(t) {
                    out.extend_from_slice(r);
                }
                t += 1;
            }
        }
        out
    }
}

// ------------------------------------------------------------------ tests
#[cfg(test)]
mod tests {
    use super::*;

    /// Build a unit-table file in the real layout: [count][h2][table]
    /// [blobs][records], records shaped like the game's (`u16 0`, a 32-hex
    /// identifier, NUL + pad, a u32 tag).
    fn make_file(h2: u32, rows: &[(&str, u32)]) -> Vec<u8> {
        let count = rows.len();
        let table_bytes = 8 + count * 12;
        // record bytes
        let mut records: Vec<Vec<u8>> = Vec::new();
        let mut rec_anchor: Vec<u32> = Vec::new();
        let mut at = (table_bytes + rows.iter().map(|(_, f)| *f as usize * 8).sum::<usize>()) as u32;
        for (hex, tag) in rows {
            let mut rec = Vec::new();
            rec.extend_from_slice(&[0u8, 0u8]);
            rec.extend_from_slice(hex.as_bytes());
            rec.push(0);
            while rec.len() % 4 != 0 {
                rec.push(0);
            }
            rec.extend_from_slice(&tag.to_le_bytes());
            rec_anchor.push(at);
            at += rec.len() as u32;
            records.push(rec);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&(count as u32).to_le_bytes());
        out.extend_from_slice(&h2.to_le_bytes());
        let mut off1 = table_bytes as u32;
        for (i, (hex, _)) in rows.iter().enumerate() {
            let fields = rows[i].1;
            let _ = hex;
            out.extend_from_slice(&off1.to_le_bytes());
            out.extend_from_slice(&fields.to_le_bytes());
            out.extend_from_slice(&rec_anchor[i].to_le_bytes());
            off1 += fields * 8;
        }
        for (i, (_, tag)) in rows.iter().enumerate() {
            for v in 0..rows[i].1 as u64 {
                out.extend_from_slice(&(v as u32).to_le_bytes());
                out.extend_from_slice(&tag.to_le_bytes());
            }
        }
        for r in &records {
            out.extend_from_slice(r);
        }
        out
    }

    /// Append one TAIL PAIR entry (blob + its own record after the main
    /// record region, `off2 == off1 + fields * 8`) to a file built by
    /// [`make_file`] — the layout the game's writer and mod tools produce
    /// for newly added entries.
    fn with_tail_pair(raw: &mut Vec<u8>, hex: &str, fields: u32, tag: u32) {
        let count = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
        let blob = {
            let mut b = Vec::new();
            for v in 0..fields as u64 {
                b.extend_from_slice(&(v as u32).to_le_bytes());
                b.extend_from_slice(&tag.to_le_bytes());
            }
            b
        };
        let mut rec = Vec::new();
        rec.extend_from_slice(&[0u8, 0u8]);
        rec.extend_from_slice(hex.as_bytes());
        rec.push(0);
        while rec.len() % 4 != 0 {
            rec.push(0);
        }
        rec.extend_from_slice(&tag.to_le_bytes());
        // the new table row shifts every existing offset by 12 bytes
        let off1 = (raw.len() + 12) as u32;
        let off2 = off1 + blob.len() as u32;
        let mut out = Vec::with_capacity(raw.len() + 12 + blob.len() + rec.len());
        out.extend_from_slice(&((count + 1) as u32).to_le_bytes());
        out.extend_from_slice(&raw[4..8]); // h2 verbatim
        for i in 0..count {
            let at = 8 + i * 12;
            let mut row = raw[at..at + 12].to_vec();
            let o1 = u32::from_le_bytes(row[0..4].try_into().unwrap()) + 12;
            let o2 = u32::from_le_bytes(row[8..12].try_into().unwrap()) + 12;
            row[0..4].copy_from_slice(&o1.to_le_bytes());
            row[8..12].copy_from_slice(&o2.to_le_bytes());
            out.extend_from_slice(&row);
        }
        out.extend_from_slice(&off1.to_le_bytes());
        out.extend_from_slice(&fields.to_le_bytes());
        out.extend_from_slice(&off2.to_le_bytes());
        out.extend_from_slice(&raw[8 + count * 12..]); // body blobs + records
        out.extend_from_slice(&blob); // the pair: blob first …
        out.extend_from_slice(&rec); // … its own record right after
        *raw = out;
    }

    fn id_of(f: &UdFile, i: usize) -> String {
        String::from_utf8_lossy(&f.identity_key(i)).into_owned()
    }

    /// Append one TAIL PAIR entry with fully custom blob and record bytes —
    /// same layout rules as [`with_tail_pair`].
    fn with_tail_pair_custom(raw: &mut Vec<u8>, blob: &[u8], rec: &[u8], fields: u32) {
        let count = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
        let off1 = (raw.len() + 12) as u32;
        let off2 = off1 + blob.len() as u32;
        let mut out = Vec::with_capacity(raw.len() + 12 + blob.len() + rec.len());
        out.extend_from_slice(&((count + 1) as u32).to_le_bytes());
        out.extend_from_slice(&raw[4..8]);
        for i in 0..count {
            let at = 8 + i * 12;
            let mut row = raw[at..at + 12].to_vec();
            let o1 = u32::from_le_bytes(row[0..4].try_into().unwrap()) + 12;
            let o2 = u32::from_le_bytes(row[8..12].try_into().unwrap()) + 12;
            row[0..4].copy_from_slice(&o1.to_le_bytes());
            row[8..12].copy_from_slice(&o2.to_le_bytes());
            out.extend_from_slice(&row);
        }
        out.extend_from_slice(&off1.to_le_bytes());
        out.extend_from_slice(&fields.to_le_bytes());
        out.extend_from_slice(&off2.to_le_bytes());
        out.extend_from_slice(&raw[8 + count * 12..]);
        out.extend_from_slice(blob);
        out.extend_from_slice(rec);
        *raw = out;
    }

    fn parse(bytes: Vec<u8>) -> UdFile {
        UdFile::parse(bytes).expect("synthetic file must parse")
    }

    const H2: u32 = 7;

    #[test]
    fn parse_and_roundtrip() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let b = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let c = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
        let raw = make_file(H2, &[(a, 1), (b, 2), (c, 0)]);
        let f = parse(raw.clone());
        assert_eq!(f.count(), 3);
        assert_eq!(f.h2, H2);
        assert_eq!(id_of(&f, 0), a);
        assert_eq!(id_of(&f, 1), b);
        // zero-field entry: empty blob, identity still the record's hex
        assert_eq!(f.blob(2).len(), 0);
        // semantic round-trip: same entries after rebuild + reparse
        // (build_raw expects off2 = record index, body-only file)
        let entries: Vec<UdEntry> = f
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| UdEntry { off1: e.off1, fields: e.fields, off2: i as u32 })
            .collect();
        let blobs: Vec<&[u8]> = (0..f.count()).map(|i| f.blob(i)).collect();
        let recs: Vec<&[u8]> = (0..f.count()).map(|i| f.record(i)).collect();
        let no_tail = vec![false; f.count()];
        let rebuilt = UdFile::build_raw(f.count(), f.h2, &entries, &blobs, &recs, &no_tail, &[]);
        let g = parse(rebuilt);
        assert_eq!(g.count(), f.count());
        for i in 0..f.count() {
            assert_eq!(g.entries[i].fields, f.entries[i].fields);
            assert_eq!(g.blob(i), f.blob(i));
            assert_eq!(g.record(i), f.record(i));
            assert_eq!(g.identity_key(i), f.identity_key(i));
        }
    }

    #[test]
    fn tail_pairs_survive_a_noop_merge_byte_for_byte() {
        // the game's own layout: body entries + one appended tail pair
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let n = "99999999999999999999999999999999";
        let mut raw = make_file(H2, &[(a, 1), (a, 2)]);
        with_tail_pair(&mut raw, n, 4, 7);
        let f = parse(raw.clone());
        assert_eq!(
            f.tail.iter().filter(|t| **t).count(),
            1,
            "the appended entry is classified as a tail pair"
        );
        let out = merge(&f, &[]).unwrap();
        assert_eq!(
            out.bytes, raw,
            "a merge with no providers reproduces the file byte for byte"
        );
    }

    #[test]
    fn additions_become_tail_pairs_and_base_tail_stays() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let n = "99999999999999999999999999999999";
        let m = "88888888888888888888888888888888";
        // base: body entry + tail-pair entry (the game's own layout)
        let mut base_raw = make_file(H2, &[(a, 1)]);
        with_tail_pair(&mut base_raw, n, 4, 7);
        let base = parse(base_raw.clone());
        // provider: the same file plus one more entry appended as a tail pair
        let mut prov_raw = base_raw.clone();
        with_tail_pair(&mut prov_raw, m, 2, 9);
        let prov = parse(prov_raw);
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 3);
        assert!(!g.tail[0], "the body slot stays in the body");
        assert_eq!(g.blob(0), base.blob(0));
        assert!(g.tail[1], "the base's tail slot stays a tail pair");
        assert_eq!(g.blob(1), base.blob(1), "unchanged tail slot keeps its bytes");
        assert_eq!(g.record(1), base.record(1));
        assert!(g.tail[2], "the addition is appended as a tail pair");
        assert_eq!(g.blob(2), prov.blob(2));
        assert_eq!(g.record(2), prov.record(2));
        // the pair layout invariant: off2 == off1 + fields * 8
        for k in 1..3 {
            assert_eq!(
                g.entries[k].off2,
                g.entries[k].off1 + g.entries[k].fields * 8,
                "slot {k} is a blob+record pair"
            );
        }
    }

    #[test]
    fn an_edit_keeps_every_other_byte_in_place() {
        // an edit with the same field count must change ONLY the edited
        // slot's blob bytes — everything else, tail pairs included, stays at
        // its original absolute position
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let n = "99999999999999999999999999999999";
        let mut base_raw = make_file(H2, &[(a, 2)]);
        with_tail_pair(&mut base_raw, n, 4, 7);
        let base = parse(base_raw.clone());
        // provider edits slot 0's blob in place (same shape, all 4 bytes differ)
        let mut prov_raw = base_raw.clone();
        let s = base.entries[0].off1 as usize;
        prov_raw[s..s + 4].copy_from_slice(&0x11223344u32.to_le_bytes());
        let prov = parse(prov_raw);
        assert_ne!(prov.blob(0), base.blob(0));
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        assert_eq!(out.bytes.len(), base_raw.len(), "same-shape edit: same length");
        // exactly the four edited bytes differ
        let diffs: Vec<usize> = out
            .bytes
            .iter()
            .zip(base_raw.iter())
            .enumerate()
            .filter(|(_, (x, y))| x != y)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(diffs, (s..s + 4).collect::<Vec<_>>(), "only the edited blob bytes differ");
    }

    #[test]
    fn merge_without_providers_rebuilds_the_base() {
        let raw = make_file(H2, &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 2)]);
        let base = parse(raw.clone());
        let out = merge(&base, &[]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 1);
        assert_eq!(g.blob(0), base.blob(0));
        assert_eq!(g.record(0), base.record(0));
        assert_eq!(out.stats.added.len(), 0);
    }

    #[test]
    fn edited_slot_takes_the_provider_data() {
        let hexes = ["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"];
        let base = parse(make_file(H2, &[(hexes[0], 2), (hexes[1], 2)]));
        // provider edits slot 1 (different field values), keeps slot 0
        let mut prov_bytes = make_file(H2, &[(hexes[0], 2), (hexes[1], 3)]);
        // rewrite the provider's slot-1 blob values so they differ
        {
            let mut f = parse(prov_bytes.clone());
            let e = f.entries[1].clone();
            let s = e.off1 as usize;
            for k in 0..e.fields as usize {
                prov_bytes[s + k * 8..s + k * 8 + 4].copy_from_slice(&(100u32 + k as u32).to_le_bytes());
            }
            f = parse(prov_bytes.clone());
            assert_ne!(f.blob(1), base.blob(1));
            assert_eq!(f.blob(0), base.blob(0));
        }
        let prov = parse(prov_bytes);
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 2);
        assert_eq!(g.blob(0), base.blob(0), "untouched slot keeps the base data");
        assert_ne!(g.blob(1), base.blob(1), "edited slot takes the provider data");
        assert_eq!(g.blob(1), prov.blob(1));
        assert_eq!(out.stats.edited[0].1, 1);
        assert_eq!(out.stats.added[0].1, 0);
    }

    #[test]
    fn provider_only_entries_are_appended() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let n = "99999999999999999999999999999999";
        let base = parse(make_file(H2, &[(a, 1)]));
        let prov = parse(make_file(H2, &[(a, 1), (n, 4)]));
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 2);
        assert_eq!(id_of(&g, 0), a);
        assert_eq!(id_of(&g, 1), n);
        assert_eq!(g.blob(1), prov.blob(1));
        assert_eq!(out.stats.added[0].1, 1);
    }

    #[test]
    fn insertion_in_the_middle_keeps_slots_aligned() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let b = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let c = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
        let n = "99999999999999999999999999999999";
        let base = parse(make_file(H2, &[(a, 1), (b, 1), (c, 1)]));
        // provider: the game layout with a new entry inserted between A and B
        // — the walk must still match B to B and C to C after the insertion,
        // and the new entry is appended AFTER every base slot so no vanilla
        // position ever shifts (the game's tables reference slots by index)
        let prov = parse(make_file(H2, &[(a, 1), (n, 5), (b, 1), (c, 1)]));
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 4);
        assert_eq!(id_of(&g, 0), a);
        assert_eq!(id_of(&g, 1), b);
        assert_eq!(id_of(&g, 2), c);
        assert_eq!(id_of(&g, 3), n, "the inserted entry is appended at the end");
        assert_eq!(g.blob(1), base.blob(1), "B keeps its base data");
        assert_eq!(g.blob(2), base.blob(2));
        assert_eq!(out.stats.added[0].1, 1);
    }

    #[test]
    fn higher_priority_wins_an_edited_slot() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let base = parse(make_file(H2, &[(a, 1)]));
        let low = {
            let mut b = make_file(H2, &[(a, 2)]);
            let s = parse(b.clone()).entries[0].off1 as usize;
            b[s..s + 4].copy_from_slice(&10u32.to_le_bytes());
            parse(b)
        };
        let high = {
            let mut b = make_file(H2, &[(a, 2)]);
            let s = parse(b.clone()).entries[0].off1 as usize;
            b[s..s + 4].copy_from_slice(&20u32.to_le_bytes());
            parse(b)
        };
        assert_ne!(low.blob(0), high.blob(0));
        let out = merge(
            &base,
            &[
                Provider { label: "low".into(), file: &low },
                Provider { label: "high".into(), file: &high },
            ],
        )
        .unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.blob(0), high.blob(0), "the last provider wins");
        assert_eq!(out.stats.edited[1].1, 1);
        assert_eq!(out.stats.edited[0].1, 0, "the lower provider's edit is overridden");
    }

    #[test]
    fn duplicate_additions_are_deduped() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let n = "99999999999999999999999999999999";
        let base = parse(make_file(H2, &[(a, 1)]));
        let p1 = parse(make_file(H2, &[(a, 1), (n, 1)]));
        let p2 = parse(make_file(H2, &[(a, 1), (n, 1)]));
        let out = merge(
            &base,
            &[
                Provider { label: "p1".into(), file: &p1 },
                Provider { label: "p2".into(), file: &p2 },
            ],
        )
        .unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 2, "the same new identity appears once");
        assert_eq!(out.stats.added[0].1, 1);
        assert_eq!(out.stats.added[1].1, 0);
        assert_eq!(out.stats.duplicates, 1);
    }

    #[test]
    fn identical_provider_changes_nothing() {
        let raw = make_file(H2, &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 2), ("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB", 0)]);
        let base = parse(raw.clone());
        let prov = parse(raw.clone());
        let out = merge(&base, &[Provider { label: "same".into(), file: &prov }]).unwrap();
        assert_eq!(out.stats.edited[0].1, 0);
        assert_eq!(out.stats.added[0].1, 0);
        let g = parse(out.bytes);
        for i in 0..base.count() {
            assert_eq!(g.blob(i), base.blob(i));
            assert_eq!(g.record(i), base.record(i));
        }
    }

    #[test]
    fn provider_without_a_base_entry_keeps_the_base() {
        // provider built on an older game version: it lacks base slot 1
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let b = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let base = parse(make_file(H2, &[(a, 1), (b, 1)]));
        let prov = parse(make_file(H2, &[(a, 1)]));
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 2);
        assert_eq!(g.blob(1), base.blob(1));
    }

    /// A tool can rewrite an entry's record with a different LENGTH while
    /// keeping its identifier strings (a preset that gained or lost a
    /// reference list). That is an edit of the same entry: one slot in the
    /// output, never a second copy of the identity.
    #[test]
    fn reshaped_record_is_an_edit_not_a_duplicate() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let b = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let raw = make_file(H2, &[(a, 1), (b, 2)]);
        let base = parse(raw.clone());
        // the provider's B record loses its trailing tag (4 bytes): same ids,
        // shorter record
        let prov = parse(raw[..raw.len() - 4].to_vec());
        assert_ne!(prov.record(1).len(), base.record(1).len());
        assert_eq!(prov.identity_key(1), base.identity_key(1));
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 2, "the reshaped entry is not duplicated");
        assert_eq!(g.record(1), prov.record(1), "the reshaped record wins");
        assert_eq!(g.blob(1), base.blob(1), "the blob is carried over");
        assert_eq!(out.stats.added[0].1, 0, "nothing was appended");
        assert_eq!(out.stats.edited[0].1, 1);
    }

    /// Two providers where one reshapes a record and the other adds an entry:
    /// the output keeps ONE entry per identity.
    #[test]
    fn reshaped_record_and_a_second_provider_stay_unique() {
        let a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let b = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let c = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
        let raw = make_file(H2, &[(a, 1), (b, 2)]);
        let base = parse(raw.clone());
        let p1 = parse(raw[..raw.len() - 4].to_vec()); // B's record reshaped
        let mut p2_raw = raw.clone();
        with_tail_pair(&mut p2_raw, c, 1, 9);
        let p2 = parse(p2_raw);
        let out = merge(
            &base,
            &[
                Provider { label: "P1".into(), file: &p1 },
                Provider { label: "P2".into(), file: &p2 },
            ],
        )
        .unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 3, "A, B (reshaped) and C — no duplicates");
        assert_eq!(g.record(1), p1.record(1), "B carries the reshaped record");
        assert_eq!(g.blob(2), p2.blob(2), "C is appended with its blob");
        let mut seen = std::collections::HashSet::new();
        for i in 0..g.count() {
            assert!(seen.insert(g.identity_key(i)), "duplicate identity at slot {i}");
        }
    }

    #[test]
    fn garbage_is_rejected_cleanly() {
        assert!(UdFile::parse(Vec::new()).is_err());
        assert!(UdFile::parse(vec![0u8; 4]).is_err());
        // a huge count with a tiny file
        let mut bad = Vec::new();
        bad.extend_from_slice(&1_000_000u32.to_le_bytes());
        bad.extend_from_slice(&0u32.to_le_bytes());
        assert!(UdFile::parse(bad).is_err());
    }

    // ---- reassignment mods ---------------------------------------------

    const LONG: usize = 96;

    fn long_id(ch: char) -> String {
        std::iter::repeat(ch).take(LONG).collect()
    }

    /// A tool reassigning an entry replaces it: the entry's data blob is
    /// kept, its record is rewritten (here: truncated), and the copy is
    /// APPENDED at the end of the file next to a genuinely new entry. The
    /// merger must turn the appended copy into an in-place replacement —
    /// appending it next to the original stops the game from booting.
    #[test]
    fn reassigned_entry_appended_as_tail_replaces_the_original() {
        let (a, b, c) = (long_id('A'), long_id('B'), long_id('C'));
        let base_raw = make_file(H2, &[(&a, 2), (&b, 3)]);
        let base = parse(base_raw.clone());
        let b_blob = base.blob(1).to_vec();
        let b_rec = base.record(1).to_vec();
        let rewritten = &b_rec[..b_rec.len() - 20];
        // provider: A unchanged, new entry C, B rewritten as a tail pair
        let mut prov_raw = make_file(H2, &[(&a, 2), (&c, 3)]);
        with_tail_pair_custom(&mut prov_raw, &b_blob, rewritten, 3);
        let prov = parse(prov_raw);
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 3, "A + B (rewritten in place) + C — no duplicate");
        assert_eq!(g.record(1), rewritten, "B carries the rewritten record");
        assert_eq!(g.blob(1), base.blob(1), "B keeps its data blob");
        assert!(g.tail[2], "C is appended as a tail pair");
        assert_eq!(g.identity_key(0), base.identity_key(0));
        assert_eq!(out.stats.added[0].1, 1, "only C is new");
        assert_eq!(out.stats.edited[0].1, 1, "B's rewrite is an in-place edit");
        assert_eq!(out.stats.net_dropped[0].1, 0);
    }

    /// Two mods reassigning the SAME entry: the higher-priority provider's
    /// rewrite wins, and the table still holds the entry exactly once.
    #[test]
    fn two_mods_reassigning_one_entry_highest_priority_wins() {
        let (a, b, c) = (long_id('A'), long_id('B'), long_id('C'));
        let base_raw = make_file(H2, &[(&a, 2), (&b, 3)]);
        let base = parse(base_raw.clone());
        let b_blob = base.blob(1).to_vec();
        let b_rec = base.record(1).to_vec();
        let low = b_rec[..b_rec.len() - 8].to_vec();
        let high = b_rec[..b_rec.len() - 20].to_vec();
        let mut p1_raw = make_file(H2, &[(&a, 2), (&c, 3)]);
        with_tail_pair_custom(&mut p1_raw, &b_blob, &low, 3);
        let mut p2_raw = make_file(H2, &[(&a, 2), (&c, 3)]);
        with_tail_pair_custom(&mut p2_raw, &b_blob, &high, 3);
        let p1 = parse(p1_raw);
        let p2 = parse(p2_raw);
        let out = merge(
            &base,
            &[
                Provider { label: "low".into(), file: &p1 },
                Provider { label: "high".into(), file: &p2 },
            ],
        )
        .unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 3);
        assert_eq!(g.record(1), high, "the higher-priority rewrite wins");
        assert_eq!(g.blob(1), base.blob(1));
    }

    /// A rewritten copy of a slot another provider already matched is
    /// dropped by the final guard instead of being appended next to the
    /// original.
    #[test]
    fn net_drops_a_rewrite_of_an_already_claimed_slot() {
        let (a, b) = (long_id('A'), long_id('B'));
        let base_raw = make_file(H2, &[(&a, 2), (&b, 3)]);
        let base = parse(base_raw.clone());
        let b_blob = base.blob(1).to_vec();
        let b_rec = base.record(1).to_vec();
        // provider 1: the base as-is (claims every slot)
        let p1 = parse(base_raw.clone());
        // provider 2: the base + B's truncated copy appended as a tail pair
        let mut p2_raw = base_raw.clone();
        with_tail_pair_custom(&mut p2_raw, &b_blob, &b_rec[..b_rec.len() - 8], 3);
        let p2 = parse(p2_raw);
        let out = merge(
            &base,
            &[
                Provider { label: "one".into(), file: &p1 },
                Provider { label: "two".into(), file: &p2 },
            ],
        )
        .unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 2, "the duplicate rewrite never reaches the table");
        assert_eq!(out.stats.net_dropped[1].1, 1);
        assert_eq!(out.stats.added[1].1, 0);
        assert_eq!(g.record(1), base.record(1), "B keeps the base record");
    }

    /// A family of additions sharing ONE blob (records differing only in a
    /// small field, equal length — the material-preset pattern) is normal
    /// content and must survive the guard untouched.
    #[test]
    fn a_familys_shared_blob_additions_stay() {
        let (a, d) = (long_id('A'), long_id('D'));
        let base_raw = make_file(H2, &[(&a, 2)]);
        let base = parse(base_raw.clone());
        let mut prov_raw = base_raw.clone();
        for tag in 0..3u32 {
            let mut rec = Vec::new();
            rec.extend_from_slice(&[0u8, 0u8]);
            rec.extend_from_slice(d.as_bytes());
            rec.push(0);
            while rec.len() % 4 != 0 {
                rec.push(0);
            }
            rec.extend_from_slice(&tag.to_le_bytes());
            let mut blob = Vec::new();
            for v in 0..3u64 {
                blob.extend_from_slice(&(v as u32).to_le_bytes());
                blob.extend_from_slice(&7u32.to_le_bytes());
            }
            with_tail_pair_custom(&mut prov_raw, &blob, &rec, 3);
        }
        let prov = parse(prov_raw);
        let out = merge(&base, &[Provider { label: "P".into(), file: &prov }]).unwrap();
        let g = parse(out.bytes);
        assert_eq!(g.count(), 4, "all three family members are kept");
        assert_eq!(out.stats.net_dropped[0].1, 0);
        assert_eq!(out.stats.added[0].1, 3);
        let tails = g.tail.iter().filter(|t| **t).count();
        assert_eq!(tails, 3);
    }
}
