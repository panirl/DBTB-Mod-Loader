//! Reads the game's own copy of a file out of the numbered archives
//! (`data01.cpk` … ) — never out of `data42.cpk`, which is the mod layer.
//!
//! The vanilla unit tables (character parts, material presets, presets) are
//! the merge base for the unit-table merger; they must come from the game so
//! that disabling a mod can restore the original tables. Scanning is done
//! TOC-only: the archive is never read into memory in full.

use crate::layla;
use crate::utf::Utf;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// True for archives that must never be read as the game's own data:
/// `data42.cpk` (the mod layer mods are merged into) and every archive
/// numbered above it — the game ships `data01.cpk` … `data42.cpk`, so
/// anything beyond that number was put there by another tool (old
/// experiments, half-built packs) no matter how official the name looks.
fn is_user_layer(name: &str) -> bool {
    if name.eq_ignore_ascii_case("data42.cpk") {
        return true;
    }
    let stem = match name.strip_suffix(".cpk") {
        Some(s) => s,
        None => return true,
    };
    let lower = stem.to_ascii_lowercase();
    let rest = match lower.strip_prefix("data") {
        Some(r) => r,
        None => return true, // not a plain `dataNN` name — not one of the game's own
    };
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    let n: u64 = rest.parse().unwrap_or(0);
    n == 0 || n > 42
}

/// Numeric part of `dataNN.cpk`, highest first; non-numbered names last.
fn archive_order(name: &str) -> u64 {
    let stem = name.strip_suffix(".cpk").unwrap_or(name);
    let digits: String = stem.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    digits
        .chars()
        .rev()
        .collect::<String>()
        .parse::<u64>()
        .unwrap_or(0)
}

/// Read the game's own file for `game_path` out of the highest-numbered
/// archive that carries it. Returns `Ok(None)` when no archive has it (the
/// caller keeps its whole-file rules then); errors only on unusable setups.
pub fn find_vanilla(game_dir: &Path, game_path: &str) -> Result<Option<Vec<u8>>, String> {
    Ok(find_vanilla_candidates(game_dir, game_path)?
        .0
        .into_iter()
        .next()
        .map(|(_, bytes)| bytes))
}

/// Every game-owned archive (see [`is_user_layer`]) that carries `game_path`,
/// highest number first (the game's own load order), each with the file's
/// bytes — plus the names of user-layer archives that also carry it. The
/// candidate list is NOT filtered for trustworthiness beyond the layer rule,
/// so callers must still validate a candidate against the mods' own copies
/// before using it as the game's own file.
pub fn find_vanilla_candidates(
    game_dir: &Path,
    game_path: &str,
) -> Result<(Vec<(String, Vec<u8>)>, Vec<String>), String> {
    let stored = crate::names::hash_path(game_path);
    let cpk_dir = game_dir.join("cpk");
    let mut archives: Vec<std::path::PathBuf> = std::fs::read_dir(&cpk_dir)
        .map_err(|e| format!("cannot list {}: {e}", cpk_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .map(|e| e.to_string_lossy().to_lowercase() == "cpk")
                .unwrap_or(false)
        })
        .collect();
    archives.sort_by_key(|p| {
        let n = p.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        archive_order(&n)
    });
    archives.reverse(); // highest number first = the game's own load order
    let mut out = Vec::new();
    let mut user_layers = Vec::new();
    let mut last_err = String::new();
    for p in archives {
        let name = p
            .file_name()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_user_layer(&name) {
            // a tool-written layer above the game's own archives may carry the
            // same hashed names — report it, never trust it
            if extract_stored(&p, &stored)
                .unwrap_or(None)
                .is_some()
            {
                user_layers.push(name);
            }
            continue;
        }
        match extract_stored(&p, &stored) {
            Ok(Some(bytes)) => out.push((name, bytes)),
            Ok(None) => {}
            Err(e) => last_err = format!("{}: {e}", name),
        }
    }
    if out.is_empty() && !last_err.is_empty() {
        return Err(last_err);
    }
    Ok((out, user_layers))
}

/// Extract one file (by its stored 64-hex name) from an archive, reading
/// only the header, the TOC and the file's own byte range.
pub fn extract_stored(archive: &Path, stored: &str) -> Result<Option<Vec<u8>>, String> {
    let mut f = std::fs::File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let len = f.metadata().map_err(|e| e.to_string())?.len() as usize;
    if len < 0x40 {
        return Err("archive too small".into());
    }
    // header table sits inside the first 0x800 bytes
    let mut head = vec![0u8; 0x800.min(len)];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let hdr_cands = Utf::parse_table_all(&head, 0x10);
    let (hdr, _, _) = hdr_cands
        .into_iter()
        .max_by_key(|(h, total, _)| {
            let r = &h.rows[0];
            let t = Utf::get_i(r, "TocOffset") as usize;
            (if t > 0 && t < len { 2 } else { 0 }) * 1_000_000 + *total
        })
        .ok_or("no CPK header table")?;
    let row = hdr.rows.first().ok_or("empty CPK header")?;
    let toc_off = Utf::get_i(row, "TocOffset") as usize;
    let content_off = Utf::get_i(row, "ContentOffset") as usize;
    if toc_off == 0 || toc_off + 0x30 > len {
        return Ok(None);
    }
    let toc = read_table(&mut f, toc_off + 0x10, len)?;
    // the target row
    let mut hit: Option<(usize, usize, usize)> = None; // (file_off, size, extract)
    for r in &toc.rows {
        let name = Utf::get_s(r, "FileName");
        if name.eq_ignore_ascii_case(stored) {
            hit = Some((
                Utf::get_i(r, "FileOffset") as usize,
                Utf::get_i(r, "FileSize") as usize,
                Utf::get_i(r, "ExtractSize") as usize,
            ));
            break;
        }
    }
    let (fo, fs, es) = match hit {
        Some(x) => x,
        None => return Ok(None),
    };
    if fs == 0 {
        return Ok(Some(Vec::new()));
    }
    // FileOffset base: TocOffset-relative (official) or ContentOffset-relative
    // (community writers) — pick the base whose payload lands in the file and
    // starts with the CRILAYLA magic when the entry is compressed
    let abs = |base: usize| base.checked_add(fo);
    let mut candidate = |base: usize| -> Option<(usize, bool)> {
        let a = abs(base)?;
        if a < 0x10 || a.checked_add(fs)? > len {
            return None;
        }
        let compressed = es != fs;
        if compressed {
            let mut magic = [0u8; 8];
            f.seek(SeekFrom::Start(a as u64)).ok()?;
            f.read_exact(&mut magic).ok()?;
            if &magic != b"CRILAYLA" {
                return None;
            }
            Some((a, true))
        } else {
            Some((a, false))
        }
    };
    let (abs, compressed) = if toc_off == content_off {
        match candidate(toc_off) {
            Some(x) => x,
            None => return Ok(None),
        }
    } else {
        // both bases plausible: the CRILAYLA check in `candidate` filters
        // compressed entries; for plain entries prefer the official
        // TocOffset-relative convention
        match candidate(toc_off) {
            Some(x) => x,
            None => match candidate(content_off) {
                Some(x) => x,
                None => return Ok(None),
            },
        }
    };
    f.seek(SeekFrom::Start(abs as u64)).map_err(|e| e.to_string())?;
    let mut payload = vec![0u8; fs];
    f.read_exact(&mut payload).map_err(|e| e.to_string())?;
    if compressed {
        let out = layla::decompress(&payload)?;
        Ok(Some(out))
    } else {
        Ok(Some(payload))
    }
}

/// Read one @UTF table of unknown length: probe the header for the size,
/// then read exactly that many bytes.
fn read_table(f: &mut std::fs::File, tb: usize, len: usize) -> Result<Utf, String> {
    if tb + 0x40 > len {
        return Err(format!("table at {tb:#x} outside the archive"));
    }
    f.seek(SeekFrom::Start(tb as u64)).map_err(|e| e.to_string())?;
    let mut probe = vec![0u8; 0x40];
    f.read_exact(&mut probe).map_err(|e| e.to_string())?;
    let mut size: Option<usize> = None;
    for mode in crate::utf::ALL_SCRAMBLE.iter() {
        let head = crate::utf::descramble_copy(&probe, tb as u64, *mode);
        if &head[..4] != b"@UTF" {
            continue;
        }
        if let Ok(s) = u32be(&head, 4) {
            let s = s as usize;
            if s >= 0x18 && tb + 8 + s <= len {
                size = Some(s);
                break;
            }
        }
    }
    let size = size.ok_or(format!("no @UTF table at {tb:#x}"))?;
    f.seek(SeekFrom::Start(tb as u64)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 8 + size];
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    let cands = Utf::parse_table_all(&buf, 0);
    cands
        .into_iter()
        .max_by_key(|(t, total, _)| {
            // prefer tables whose file names hit the game's name database
            let db = crate::names::hash_set();
            let hits = t
                .rows
                .iter()
                .map(|r| Utf::get_s(r, "FileName"))
                .filter(|n| {
                    n.len() == 64
                        && n.bytes().all(|b| b.is_ascii_hexdigit())
                        && db.contains(n.to_ascii_uppercase().as_str())
                })
                .count();
            hits * 1_000_000 + *total
        })
        .map(|(t, _, s)| {
            let _ = s;
            t
        })
        .ok_or_else(|| format!("@UTF table at {tb:#x} does not validate"))
}

fn u32be(buf: &[u8], at: usize) -> Result<u32, String> {
    if at + 4 > buf.len() {
        return Err("short read".into());
    }
    Ok(u32::from_be_bytes(buf[at..at + 4].try_into().unwrap()))
}
