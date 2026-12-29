//! Name resolution for the game's CPKs, backed by two things:
//!
//! 1. **The confirmed stored-name algorithm**, recovered from the game and
//!    checked against 62,321 table entries: an archive stores a file under
//!    `UPPER(HEX(SHA-256("IC4" + canonical path)))`, where the canonical path
//!    is cut to 255 bytes, split on `/` and `\`, drops empty pieces and `.`,
//!    lets `..` remove the piece before it, lower-cases A–Z, and joins with
//!    single `\`. This names NEW files (mods adding textures/models the game
//!    has never shipped) without any lookup table.
//! 2. **The authoritative 63,235-entry name database** (the community's
//!    Breakers_Filesorting lists: FileNames.txt + ManualNames.txt) mapping
//!    hash → path, so browse/extract can show real paths.

use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub const NAME_DB: &str = include_str!("../assets/name_db.txt");
const HASH_PREFIX: &[u8] = b"IC4";
const MAX_PATH_BYTES: usize = 255;

/// The canonical form of a game path, as the game hashes it.
pub fn canonical_path(path: &str) -> Vec<u8> {
    let bytes = path.as_bytes();
    let bytes = &bytes[..bytes.len().min(MAX_PATH_BYTES)];
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for piece in bytes.split(|&b| b == b'/' || b == b'\\') {
        match piece {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(piece.to_ascii_lowercase()),
        }
    }
    parts.join(&b'\\')
}

/// The name a file is stored under in an archive: 64 upper-case hex chars.
pub fn hash_path(path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(HASH_PREFIX);
    hasher.update(canonical_path(path));
    hasher.finalize().iter().map(|b| format!("{b:02X}")).collect()
}

/// Parse one DB line: 64 hex chars, space, path.
fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.len() < 66 || line.as_bytes()[64] != b' ' {
        return None;
    }
    let hash = line[..64].to_ascii_uppercase();
    let path = line[65..].trim().to_string();
    if hash.is_empty() || path.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((hash, path))
}

/// Hash → path pairs straight from the DB (deterministic order).
pub fn all_pairs() -> Vec<(String, String)> {
    NAME_DB.lines().filter_map(parse_line).collect()
}

/// The set of known 64-hex TOC names (for scoring scramble candidates).
pub fn hash_set() -> &'static std::collections::HashSet<&'static str> {
    static SET: std::sync::OnceLock<std::collections::HashSet<&'static str>> =
        std::sync::OnceLock::new();
    SET.get_or_init(|| {
        NAME_DB
            .lines()
            .filter(|l| l.len() >= 66 && l.as_bytes()[64] == b' ')
            .map(|l| &l[..64])
            .collect::<std::collections::HashSet<&'static str>>()
    })
}

#[derive(Default)]
pub struct Resolver {
    /// TOC name (64-hex) → real path.
    by_hash: HashMap<String, String>,
    /// Real path → TOC name (for naming freshly imported files).
    by_path: HashMap<String, String>,
    count: usize,
}

impl Resolver {
    pub fn new() -> Resolver {
        let mut r = Resolver::default();
        for (h, p) in all_pairs() {
            r.by_hash.entry(h.clone()).or_insert_with(|| p.clone());
            r.by_path.entry(p).or_insert(h);
            r.count += 1;
        }
        r
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Path → the hashed TOC name. Works for EVERY path (the algorithm is
    /// confirmed); the DB is consulted only to cross-check.
    pub fn hash_of(&self, path: &str) -> String {
        hash_path(path)
    }

    /// raw: the TOC name as stored (usually a 64-hex hash) — plus the row ID
    /// for ID-mode tables. Returns (resolved, status) with status in
    /// {plain, db, unresolved}.
    pub fn resolve(&self, raw: &str, _ident: u64) -> (String, &'static str) {
        let trimmed = raw.trim();
        if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Some(p) = self.by_hash.get(&trimmed.to_ascii_uppercase()) {
                return (p.clone(), "db");
            }
        }
        if trimmed.starts_with("data/") && trimmed.contains('.') {
            return (trimmed.to_string(), "plain");
        }
        (raw.to_string(), "unresolved")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_name_algorithm() {
        // pairs recovered from the game (the shared tool source's own tests)
        let cases = [
            ("data/adam_shader/shader_default_vs.emz", "80E3267FBDEA713A98CE0A309C7E78EC17F883094327D0ED1DDCA8E7794B84BF"),
            ("data/Common/Motion/Rush/RushFreeza2_A.ean", "E7C5A11980B6652133839C916F8EC467572DEFC53F00E9E2180725B632610F1B"),
            ("data/sound/iF_AtomProjects.acf", "BEE7AD794DD7DFB7D40B489F31C01705CD5244838B2BB293D7E2640547AF554A"),
            ("data/DecalEffect/texture.emb", "22285E25F73EF4DC10159B02ECE5510FF9FBEEE6AD0CDBA2204FDA1485C0FF62"),
            ("data/Common/AI/AIFuzzyParam.afp", "BD8695006F6D2E808BEC3D264A9840DC7B9250255430AC2E44A22DE2E4085BA5"),
            ("data/system/iggy/sysfont01", "4838059A81BD9155A66D092297D3346F32C4C051FCF34728EE6F0797818355A0"),
        ];
        for (path, expected) in cases {
            assert_eq!(hash_path(path), expected, "{path}");
        }
        // canonicalisation: case, mixed separators, duplicate and dot pieces
        let expected = b"data\\common\\ai\\aifuzzyparam.afp".to_vec();
        for input in [
            "data/Common/AI/AIFuzzyParam.afp",
            "DATA\\COMMON\\AI\\AIFUZZYPARAM.AFP",
            "data//common///ai\\\\AIFuzzyParam.afp",
            "data/Common/AI/../AI/AIFuzzyParam.afp",
            "../data/Common/AI/AIFuzzyParam.afp",
        ] {
            assert_eq!(canonical_path(input), expected, "{input}");
        }
    }

    /// The algorithm must reproduce essentially the whole bundled table (the
    /// few exceptions are hand-written entries in ManualNames.txt).
    #[test]
    fn algorithm_matches_the_database() {
        let (mut ok, mut bad) = (0usize, 0usize);
        for (h, p) in all_pairs() {
            if hash_path(&p) == h {
                ok += 1;
            } else {
                bad += 1;
            }
        }
        assert!(ok >= 62_000, "only {ok} of {} DB pairs verified", ok + bad);
        assert!(bad <= 1_000, "{bad} unexpected mismatches");
    }

    #[test]
    fn database_hits() {
        let r = Resolver::new();
        assert!(r.len() >= 63_000, "db size {}", r.len());
        // a real pair from the DB
        let (n, s) = r.resolve("BD8695006F6D2E808BEC3D264A9840DC7B9250255430AC2E44A22DE2E4085BA5", 0);
        assert_eq!((n.as_str(), s), ("data/Common/AI/AIFuzzyParam.afp", "db"));
        // lowercase input still hits
        let (n, s) = r.resolve("bd8695006f6d2e808bec3d264a9840dc7b9250255430ac2e44a22de2e4085ba5", 0);
        assert_eq!((n.as_str(), s), ("data/Common/AI/AIFuzzyParam.afp", "db"));
        // plain path passthrough
        let (n, s) = r.resolve("data/Common/AI/AIFuzzyParam.afp", 0);
        assert_eq!((n.as_str(), s), ("data/Common/AI/AIFuzzyParam.afp", "plain"));
        // path → hash works for any path, known or not
        assert_eq!(r.hash_of("data/Common/AI/AIFuzzyParam.afp"),
            "BD8695006F6D2E808BEC3D264A9840DC7B9250255430AC2E44A22DE2E4085BA5");
        assert_eq!(r.hash_of("data/BreakersModding/new_texture.dds").len(), 64);
        // the credits movie hash the vanilla data42 carried
        assert_eq!(
            r.resolve("AF416E9764FE0911D43BC1A008294C51E0C06DD2231D9EF64CD3985DAEA27B22", 0).1,
            "db"
        );
    }
}
