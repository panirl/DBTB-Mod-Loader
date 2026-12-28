//! Hash lab: candidate engine-name-hash schemes and a `crack` routine that
//! identifies the real scheme from (hashed name, known name) pairs.
//!
//! The DBTB engine hash is still unconfirmed from a single sample; run
//! `dbtb-mod-manager crack <hashed> <known-name> [...]` with two or three
//! pairs extracted from any CPK and this module finds the scheme, which then
//! feeds `names::Resolver` via the confirmed-hash cache.

use aes::Aes128;
use aes::Aes256;
use blake2::digest::consts::U32;
use blake2::digest::Mac as BMac;
use blake2::Blake2bMac;
use blake2::Blake2sMac;
use cbc::cipher::{BlockEncryptMut, KeyIvInit};
use sha2::{Digest, Sha256, Sha384, Sha512};
use sha3::{Keccak256, Sha3_256};

pub const KEY_HEX: &str = "6CAFB47A2FB34C4BBC3F64E7ED45EB190EEE0D7186474BF5A94F4C2CABD9698E";
pub const IV_HEX: &str = "F59288CF7F944A01A293C6418B81E0F2";

type EncAes256Cbc = cbc::Encryptor<Aes256>;
type EncAes128Cbc = cbc::Encryptor<Aes128>;

fn key32() -> [u8; 32] {
    let mut k = [0u8; 32];
    for i in 0..32 {
        k[i] = u8::from_str_radix(&KEY_HEX[i * 2..i * 2 + 2], 16).unwrap();
    }
    k
}
fn iv16() -> [u8; 16] {
    let mut v = [0u8; 16];
    for i in 0..16 {
        v[i] = u8::from_str_radix(&IV_HEX[i * 2..i * 2 + 2], 16).unwrap();
    }
    v
}
fn key_ascii() -> Vec<u8> {
    KEY_HEX.as_bytes().to_vec()
}

fn pad16(b: &[u8]) -> Vec<u8> {
    let mut v = b.to_vec();
    let p = 16 - v.len() % 16;
    v.extend(std::iter::repeat(p as u8).take(p));
    v
}

fn aes256_cbc(pt: &[u8]) -> Vec<u8> {
    let k = key32();
    let i = iv16();
    EncAes256Cbc::new(&k.into(), &i.into()).encrypt_padded_vec_mut::<cbc::cipher::block_padding::Pkcs7>(pt)
}
fn aes256_ecb(pt: &[u8]) -> Vec<u8> {
    use aes::cipher::BlockEncrypt;
    let k = key32();
    let cipher = <Aes256 as aes::cipher::KeyInit>::new(&k.into());
    let mut buf = pad16(pt);
    for chunk in buf.chunks_mut(16) {
        let block = aes::cipher::generic_array::GenericArray::from_mut_slice(chunk);
        cipher.encrypt_block(block);
    }
    buf
}
fn aes256_cbc_zero(pt: &[u8]) -> Vec<u8> {
    let k = key32();
    let z = [0u8; 16];
    EncAes256Cbc::new(&k.into(), (&z).into())
        .encrypt_padded_vec_mut::<cbc::cipher::block_padding::Pkcs7>(pt)
}
fn aes128_cbc_k1(pt: &[u8]) -> Vec<u8> {
    // key = KEY[:16], iv = IV
    let k: [u8; 16] = key32()[..16].try_into().unwrap();
    let i = iv16();
    EncAes128Cbc::new(&k.into(), &i.into()).encrypt_padded_vec_mut::<cbc::cipher::block_padding::Pkcs7>(pt)
}
fn aes128_cbc_k2(pt: &[u8]) -> Vec<u8> {
    // key = IV, iv = KEY[:16]
    let k = iv16();
    let i: [u8; 16] = key32()[..16].try_into().unwrap();
    EncAes128Cbc::new((&k).into(), (&i).into()).encrypt_padded_vec_mut::<cbc::cipher::block_padding::Pkcs7>(pt)
}
fn aes128_ecb(pt: &[u8]) -> Vec<u8> {
    use aes::cipher::BlockEncrypt;
    let k: [u8; 16] = key32()[..16].try_into().unwrap();
    let cipher = <Aes128 as aes::cipher::KeyInit>::new((&k).into());
    let mut buf = pad16(pt);
    for chunk in buf.chunks_mut(16) {
        let block = aes::cipher::generic_array::GenericArray::from_mut_slice(chunk);
        cipher.encrypt_block(block);
    }
    buf
}

/// (name, kind, fn) — kind: Full32 = compare 32B digest, Half16 = compare a
/// 16B half, Cmp32 = compare the 32B ciphertext (any truncation semantics).
pub type SchemeFn = Box<dyn Fn(&[u8]) -> Vec<u8>>;

pub fn schemes() -> Vec<(&'static str, &'static str, SchemeFn)> {
    let k32 = key32();
    let ka = key_ascii();
    let ka2 = ka.clone();
    vec![
        ("sha256", "full32", Box::new(move |v| Sha256::digest(v).to_vec())),
        ("sha3-256", "full32", Box::new(|v| Sha3_256::digest(v).to_vec())),
        ("keccak-256", "full32", Box::new(|v| Keccak256::digest(v).to_vec())),
        (
            "blake2s",
            "full32",
            Box::new(|v| {
                use blake2::Digest;
                let mut h = blake2::Blake2s::<U32>::new();
                h.update(v);
                h.finalize().to_vec()
            }),
        ),
        (
            "blake2s(key32)",
            "full32",
            Box::new(move |v| {
                let mut h = <Blake2sMac<U32> as BMac>::new_from_slice(&k32).unwrap();
                BMac::update(&mut h, v);
                h.finalize().into_bytes().to_vec()
            }),
        ),
        (
            "blake2b(key-ascii,32)",
            "full32",
            Box::new(move |v| {
                let mut h = <Blake2bMac<U32> as BMac>::new_from_slice(&ka).unwrap();
                BMac::update(&mut h, v);
                h.finalize().into_bytes().to_vec()
            }),
        ),
        ("md5", "half16", Box::new(|v| md5::Md5::digest(v).to_vec())),
        ("sha1[:16]", "half16", Box::new(|v| sha1::Sha1::digest(v).to_vec()[..16].to_vec())),
        ("sha256[:16]", "half16", Box::new(|v| Sha256::digest(v).to_vec()[..16].to_vec())),
        ("sha256[16:]", "half16", Box::new(|v| Sha256::digest(v).to_vec()[16..].to_vec())),
        ("sha512[:32]", "full32", Box::new(|v| Sha512::digest(v).to_vec()[..32].to_vec())),
        ("sha384[:32]", "full32", Box::new(|v| Sha384::digest(v).to_vec()[..32].to_vec())),
        (
            "hmac-sha256(key32)",
            "full32",
            Box::new(move |v| {
                type H = hmac::Hmac<Sha256>;
                let mut mac = <H as hmac::Mac>::new_from_slice(&k32).unwrap();
                hmac::Mac::update(&mut mac, v);
                mac.finalize().into_bytes().to_vec()
            }),
        ),
        (
            "hmac-sha256(key-ascii)",
            "full32",
            Box::new(move |v| {
                type H = hmac::Hmac<Sha256>;
                let mut mac = <H as hmac::Mac>::new_from_slice(&ka2).unwrap();
                hmac::Mac::update(&mut mac, v);
                mac.finalize().into_bytes().to_vec()
            }),
        ),
        (
            "hmac-sha256(key32+iv)",
            "full32",
            Box::new(move |v| {
                type H = hmac::Hmac<Sha256>;
                let mut key = key32().to_vec();
                key.extend_from_slice(&iv16());
                let mut mac = <H as hmac::Mac>::new_from_slice(&key).unwrap();
                hmac::Mac::update(&mut mac, v);
                mac.finalize().into_bytes().to_vec()
            }),
        ),
        (
            "hmac-md5(key32)",
            "half16",
            Box::new(move |v| {
                type H = hmac::Hmac<md5::Md5>;
                let mut mac = <H as hmac::Mac>::new_from_slice(&k32).unwrap();
                hmac::Mac::update(&mut mac, v);
                mac.finalize().into_bytes().to_vec()
            }),
        ),
        ("sha256(key32+v)", "full32", Box::new(move |v| {
            let mut d = Sha256::new();
            d.update(&key32());
            d.update(v);
            d.finalize().to_vec()
        })),
        ("sha256(v+key32)", "full32", Box::new(move |v| {
            let mut d = Sha256::new();
            d.update(v);
            d.update(&key32());
            d.finalize().to_vec()
        })),
        ("sha256(key-ascii+v)", "full32", Box::new(move |v| {
            let mut d = Sha256::new();
            d.update(key_ascii());
            d.update(v);
            d.finalize().to_vec()
        })),
        ("sha256(v+key-ascii)", "full32", Box::new(move |v| {
            let mut d = Sha256::new();
            d.update(v);
            d.update(key_ascii());
            d.finalize().to_vec()
        })),
        ("md5(key32+v)", "half16", Box::new(move |v| {
            let mut d = md5::Md5::new();
            d.update(&key32());
            d.update(v);
            d.finalize().to_vec()
        })),
        ("md5(v+key32)", "half16", Box::new(move |v| {
            let mut d = md5::Md5::new();
            d.update(v);
            d.update(&key32());
            d.finalize().to_vec()
        })),
        ("aes256-cbc-full", "cmp32", Box::new(|v| aes256_cbc(v))),
        ("aes256-ecb-full", "cmp32", Box::new(|v| aes256_ecb(v))),
        ("aes256-cbc-zero", "cmp32", Box::new(|v| aes256_cbc_zero(v))),
        ("aes256-cbc-first32", "cmp32", Box::new(|v| {
            let c = aes256_cbc(v);
            if c.len() >= 32 { c[..32].to_vec() } else { Vec::new() }
        })),
        ("aes256-cbc-last32", "cmp32", Box::new(|v| {
            let c = aes256_cbc(v);
            if c.len() >= 32 { c[c.len() - 32..].to_vec() } else { Vec::new() }
        })),
        ("aes256-ecb-first32", "cmp32", Box::new(|v| {
            let c = aes256_ecb(v);
            if c.len() >= 32 { c[..32].to_vec() } else { Vec::new() }
        })),
        ("aes256-cbc-fixed32", "cmp32", Box::new(|v| {
            let mut b = v.to_vec();
            b.resize(32, 0);
            aes256_cbc(&b)
        })),
        ("aes256-ecb-fixed32", "cmp32", Box::new(|v| {
            let mut b = v.to_vec();
            b.resize(32, 0);
            aes256_ecb(&b)
        })),
        ("aes128-cbc(k16,iv)", "cmp32", Box::new(|v| aes128_cbc_k1(v))),
        ("aes128-cbc(k=iv,iv=k16)", "cmp32", Box::new(|v| aes128_cbc_k2(v))),
        ("aes128-ecb", "cmp32", Box::new(|v| aes128_ecb(v))),
        ("sha256(aes256-cbc)", "full32", Box::new(|v| Sha256::digest(&aes256_cbc(v)).to_vec())),
        (
            "aes256-cbc(sha256digest)",
            "cmp32",
            Box::new(|v| {
                let k = key32();
                let i = iv16();
                let d = Sha256::digest(v);
                EncAes256Cbc::new(&k.into(), &i.into())
                    .encrypt_padded_vec_mut::<cbc::cipher::block_padding::NoPadding>(&d)
            }),
        ),
    ]
}

pub fn encodings() -> Vec<(&'static str, Box<dyn Fn(&str) -> Vec<u8>>)> {
    vec![
        ("utf-8", Box::new(|s| s.as_bytes().to_vec())),
        ("utf-16-le", Box::new(|s| s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect())),
        ("utf-16-be", Box::new(|s| s.encode_utf16().flat_map(|c| c.to_be_bytes()).collect())),
    ]
}

/// Path-form variants (same family the Python sweeps used).
pub fn variants(n: &str) -> Vec<String> {
    let mut forms: Vec<String> = vec![n.to_string()];
    if let Some(s) = n.strip_prefix("data/") {
        forms.push(s.to_string());
    }
    let base = n.rsplit('/').next().unwrap_or(n).to_string();
    forms.push(base.clone());
    if let Some(stem) = base.rsplit_once('.').map(|(s, _)| s.to_string()) {
        forms.push(stem);
    }
    if n.contains(".hashed.") {
        forms.push(n.replace(".hashed.", "."));
        forms.push(n.split(".hashed.").next().unwrap_or("").to_string());
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for f in &forms {
        for sep in ["/", "\\"] {
            let s = if std::ptr::eq(f, &base) { f.clone() } else { f.replace('/', sep) };
            for case in [s.clone(), s.to_lowercase(), s.to_uppercase()] {
                for pre in ["", "/", "data42/", "data42\\"] {
                    for term in ["", "\0"] {
                        let v = format!("{pre}{case}{term}");
                        if seen.insert(v.clone()) {
                            out.push(v);
                        }
                    }
                }
            }
        }
    }
    out
}

pub struct Hit {
    pub scheme: &'static str,
    pub encoding: &'static str,
    pub value: String,
    pub kind: &'static str,
}

/// Try every scheme/encoding/variant against the target.
pub fn crack(target_hex: &str, known: &str) -> Option<Hit> {
    let t = hex_to_bytes(target_hex)?;
    let full: std::collections::HashSet<Vec<u8>> =
        [t.clone(), t.iter().rev().cloned().collect()].into_iter().collect();
    let half: std::collections::HashSet<Vec<u8>> = [
        t[..16].to_vec(),
        t[16..].to_vec(),
        t[..16].iter().rev().cloned().collect(),
        t[16..].iter().rev().cloned().collect(),
    ]
    .into_iter()
    .collect();
    for v in variants(known) {
        for (ek, ef) in encodings() {
            let b = ef(&v);
            for (tag, kind, f) in schemes() {
                let d = f(&b);
                let ok = match kind {
                    "full32" => full.contains(&d),
                    "half16" => half.contains(&d),
                    _ => full.contains(&d) && d.len() == 32,
                };
                if ok {
                    return Some(Hit { scheme: tag, encoding: ek, value: v, kind });
                }
            }
        }
    }
    None
}

/// Every candidate hash of one name (for the `hashlab` report).
pub fn hash_all(name: &str) -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    for v in variants(name) {
        for (ek, ef) in encodings() {
            let b = ef(&v);
            for (tag, kind, f) in schemes() {
                let d = f(&b);
                let hex: String = d.iter().map(|x| format!("{x:02X}")).collect();
                out.push((tag, ek, format!("{v}\t{hex}\t{kind}")));
            }
        }
    }
    out
}

fn hex_to_bytes(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crack_finds_plain_sha256() {
        let name = "data/adam_shader/shader_age_cs.emz";
        let h: String = Sha256::digest(name.as_bytes()).iter().map(|x| format!("{x:02X}")).collect();
        let hit = crack(&h, name).expect("sha256 scheme should be identified");
        assert_eq!(hit.scheme, "sha256");
        assert_eq!(hit.encoding, "utf-8");
        assert_eq!(hit.value, name);
    }

    #[test]
    fn crack_finds_md5_half() {
        let name = "data/shaders/char.emb";
        let h: String = md5::Md5::digest(name.as_bytes()).iter().map(|x| format!("{x:02X}")).collect();
        // md5 half: only matches when the target contains that half — simulate
        // a full target whose halves include this md5
        let mut t = h.clone();
        t.push_str(&"00112233445566778899AABBCCDDEEFF");
        let hit = crack(&t, name).expect("md5 half scheme should be identified");
        assert_eq!(hit.scheme, "md5");
    }

    #[test]
    fn crack_no_false_positive() {
        let hit = crack(
            "DEADBEEFDEADBEEFDEADBEEFDEADBEEFDEADBEEFDEADBEEFDEADBEEFDEADBEEFDEADBEEF",
            "data/x.bin",
        );
        assert!(hit.is_none());
    }
}
