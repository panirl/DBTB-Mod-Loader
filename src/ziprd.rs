//! Minimal ZIP reader for mod imports (stored + deflate entries), built on
//! flate2. Handles the two layouts mod authors use: files at the zip root or
//! one top-level folder containing them.

use flate2::read::DeflateDecoder;
use std::io::Read;
use std::path::PathBuf;

pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

pub fn read_zip(buf: &[u8]) -> Result<Vec<ZipEntry>, String> {
    // locate End Of Central Directory (scan back; zip comment can follow it)
    let eocd = buf
        .windows(22)
        .rposition(|w| w[..4] == [0x50, 0x4B, 0x05, 0x06] && cd_count(w) > 0)
        .ok_or("not a zip (no EOCD)")?;
    let n = cd_count(&buf[eocd..eocd + 22]) as usize;
    let cd_off = u32::from_le_bytes(buf[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    let mut p = cd_off;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        if buf[p..p + 4] != [0x50, 0x4B, 0x01, 0x02] {
            return Err("bad central directory".into());
        }
        let method = u16::from_le_bytes(buf[p + 10..p + 12].try_into().unwrap());
        let csize = u32::from_le_bytes(buf[p + 20..p + 24].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes(buf[p + 28..p + 30].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(buf[p + 30..p + 32].try_into().unwrap()) as usize;
        let cmt_len = u16::from_le_bytes(buf[p + 32..p + 34].try_into().unwrap()) as usize;
        let lho = u32::from_le_bytes(buf[p + 42..p + 46].try_into().unwrap()) as usize;
        let name = String::from_utf8_lossy(&buf[p + 46..p + 46 + name_len]).into_owned();
        p += 46 + name_len + extra_len + cmt_len;
        // local header: read the actual compressed size from it (central-dir
        // values can be 0 with data descriptors)
        if buf[lho..lho + 4] != [0x50, 0x4B, 0x03, 0x04] {
            return Err(format!("bad local header for {name}"));
        }
        let l_name = u16::from_le_bytes(buf[lho + 26..lho + 28].try_into().unwrap()) as usize;
        let l_extra = u16::from_le_bytes(buf[lho + 28..lho + 30].try_into().unwrap()) as usize;
        let data_start = lho + 30 + l_name + l_extra;
        let data = &buf[data_start..data_start + csize];
        let raw = match method {
            0 => data.to_vec(),
            8 => {
                let mut d = Vec::new();
                DeflateDecoder::new(data)
                    .read_to_end(&mut d)
                    .map_err(|e| format!("deflate {name}: {e}"))?;
                d
            }
            m => return Err(format!("unsupported zip method {m} for {name}")),
        };
        out.push(ZipEntry { name, data: raw });
    }
    Ok(out)
}

fn cd_count(w: &[u8]) -> u16 {
    u16::from_le_bytes([w[10], w[11]])
}

/// A mod package's contents, as picked from a zip: the manifest text (if any),
/// the archive payload and every metadata image (splash art + screenshots).
/// The archive may be .cpk or .pak; the manifest txt is optional (an empty
/// string means "auto-generate one"). Works whether the files sit at the zip
/// root or inside one top-level folder.
pub struct ModPackage {
    /// mod.txt content, when the package carries one
    pub txt: Option<String>,
    /// the .cpk/.pak payload
    pub arch: Vec<u8>,
    /// file stem of the payload (fallback mod name)
    pub stem: String,
    /// metadata images: (file name, bytes) — splash.png plus screenshots
    pub images: Vec<(String, Vec<u8>)>,
}

fn is_image_name(n: &str) -> bool {
    let l = n.to_lowercase();
    let img = l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg");
    img && (l.starts_with("splash") || l.starts_with("screenshot") || l.contains("screenshots/"))
}

/// Import payload from raw zip entries.
pub fn pick_mod_members(entries: &[ZipEntry]) -> Result<ModPackage, String> {
    let is_arch = |n: &str| {
        let l = n.to_lowercase();
        l.ends_with(".cpk") || l.ends_with(".pak")
    };
    let txts: Vec<_> = entries
        .iter()
        .filter(|e| e.name.to_lowercase().ends_with(".txt"))
        .collect();
    let archs: Vec<_> = entries.iter().filter(|e| is_arch(&e.name)).collect();
    if archs.len() != 1 {
        return Err(format!(
            "expected exactly one .cpk or .pak in the package, found {}",
            archs.len()
        ));
    }
    let txt = txts
        .first()
        .map(|t| String::from_utf8_lossy(&t.data).into_owned());
    let stem = PathBuf::from(&archs[0].name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mod".into());
    // keep the mod.txt itself out of the image list; images carry their name
    // (splash.png / screenshot1.jpg / screenshots/2.png …) and bytes verbatim
    let images: Vec<(String, Vec<u8>)> = entries
        .iter()
        .filter(|e| is_image_name(&e.name))
        .map(|e| {
            let name = e.name.rsplit('/').next().unwrap_or(&e.name).to_string();
            (name, e.data.clone())
        })
        .collect();
    Ok(ModPackage { txt, arch: archs[0].data.clone(), stem, images })
}

/// Move an imported mod layout up if the zip wrapped everything in one folder.
pub fn strip_top_folder(entries: Vec<ZipEntry>) -> Vec<ZipEntry> {
    let mut top: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for e in &entries {
        if let Some(t) = e.name.split('/').next() {
            if !t.is_empty() {
                top.insert(t.to_string());
            }
        }
    }
    if top.len() == 1 {
        let t = top.into_iter().next().unwrap();
        return entries
            .into_iter()
            .map(|mut e| {
                if let Some(rest) = e.name.strip_prefix(&format!("{t}/")) {
                    e.name = rest.to_string();
                }
                e
            })
            .filter(|e| !e.name.is_empty())
            .collect();
    }
    entries
}

// ------------------------------------------------------------------ writer

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

/// Write a minimal stored (uncompressed) ZIP. Perfectly readable by every
/// unzip implementation; mod payloads are already compressed archives.
pub fn write_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in entries {
        let n = name.as_bytes();
        let crc = crc32(data);
        let off = out.len() as u32;
        // local file header
        out.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mtime
        out.extend_from_slice(&0u16.to_le_bytes()); // mdate
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(n.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(n);
        out.extend_from_slice(data);
        // central directory entry
        central.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02]);
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // method
        central.extend_from_slice(&0u16.to_le_bytes()); // mtime
        central.extend_from_slice(&0u16.to_le_bytes()); // mdate
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(n.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(n);
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    // EOCD: sig + disk + cd_start_disk + entries_on_disk + entries_total
    //       + cd_size + cd_offset + comment_len = 22 bytes
    out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
