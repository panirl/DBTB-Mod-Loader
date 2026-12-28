//! Per-file content layer: AES-256-CBC + PKCS7 with the game's table-text
//! key (provided by the user). Extract: decrypt when the payload carries
//! valid padding and parses; otherwise pass through unchanged.
//! Merge: encrypt plaintext payloads (toggleable, default ON — the game's
//! own archives store encrypted content, matching the manual YACpkTool flow).

use aes::Aes256;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};

pub const KEY_HEX: &str = "6CAFB47A2FB34C4BBC3F64E7ED45EB190EEE0D7186474BF5A94F4C2CABD9698E";
pub const IV_HEX: &str = "F59288CF7F944A01A293C6418B81E0F2";

type Enc = cbc::Encryptor<Aes256>;
type Dec = cbc::Decryptor<Aes256>;

fn key() -> [u8; 32] {
    hex32(KEY_HEX)
}
fn iv() -> [u8; 16] {
    let mut out = [0u8; 16];
    for i in 0..IV_HEX.len() / 2 {
        out[i] = u8::from_str_radix(&IV_HEX[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}
fn hex32(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for i in 0..s.len() / 2 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

pub fn encrypt(data: &[u8]) -> Vec<u8> {
    use cbc::cipher::block_padding::Pkcs7;
    let key = key();
    let iv = iv();
    Enc::new(&key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(data)
}

fn looks_plain(pt: &[u8]) -> bool {
    let head = pt.get(0..4);
    let magic_ok = matches!(
        head,
        Some(b"CRIL") | Some(b"\x89PNG") | Some(b"RIFF") | Some(b"OggS")
    );
    let sample = &pt[..pt.len().min(4096)];
    let printable = sample
        .iter()
        .filter(|&&b| (32..127).contains(&b) || b == 9 || b == 10 || b == 13)
        .count();
    magic_ok || printable * 20 >= sample.len() * 17
}

/// Encrypts with the game's table key: AES-256-CBC + PKCS#7 — the inverse
/// of what `decrypt_maybe` undoes (used for ResCSV text cells).
pub fn encrypt_pkcs7(data: &[u8]) -> Vec<u8> {
    encrypt(data)
}

/// Decrypts ResCSV text cells: in the tables the ciphertext is ALWAYS the
/// game's key (no "maybe" heuristic — an empty string decrypts to a valid
/// PKCS#7 block that the heuristic would refuse).
pub fn decrypt_table_text(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() || data.len() % 16 != 0 {
        return Err(format!("ResCSV: text ciphertext is {} bytes, not a block multiple", data.len()));
    }
    use cbc::cipher::block_padding::Pkcs7;
    let key = key();
    let iv = iv();
    Dec::new(&key.into(), &iv.into())
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|e| format!("ResCSV: text did not decrypt: {e}"))
}

/// Returns (payload, was_encrypted).
pub fn decrypt_maybe(data: &[u8]) -> (Vec<u8>, bool) {
    if data.is_empty() || data.len() % 16 != 0 || data.len() > (1 << 30) {
        return (data.to_vec(), false);
    }
    let key = key();
    let iv = iv();
    let pt = Dec::new(&key.into(), &iv.into())
        .decrypt_padded_vec_mut::<cbc::cipher::block_padding::Pkcs7>(data);
    match pt {
        Ok(pt) if !pt.is_empty() && looks_plain(&pt) => (pt, true),
        _ => (data.to_vec(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let msg = b"hello table text\n";
        let enc = encrypt(msg);
        let (pt, was) = decrypt_maybe(&enc);
        assert_eq!(pt, msg);
        assert!(was);
    }

    #[test]
    fn passthrough() {
        let raw = b"plain data, not aligned!";
        let (pt, was) = decrypt_maybe(raw);
        assert!(!was);
        assert_eq!(pt, raw);
    }

    #[test]
    fn matches_python_reference() {
        // fixture produced by scripts/ref_cpk.py (pycryptodome AES-256-CBC)
        let fx = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/aes_enc.bin"
        );
        let enc = std::fs::read(fx).unwrap();
        let (pt, was) = decrypt_maybe(&enc);
        assert!(was);
        assert_eq!(pt, b"hello table text\n");
    }
}
