//! CRILAYLA decompression (CRI LZ codec used inside CPK entries).
//! Algorithm pinned from CriPakTools' reference implementation: 16-byte
//! header ("CRILAYLA" + uncomp_size + header_offset), backward MSB-first
//! bit reader, 13-bit distance (+3), literal flag, VLE length groups
//! {2,3,5,8} with 255 continuation, 0x100-byte uncompressed header prefix.

const VLE: [u32; 4] = [2, 3, 5, 8];

struct BitRd<'a> {
    inp: &'a [u8],
    pos: usize,
    pool: u8,
    left: u32,
}

impl<'a> BitRd<'a> {
    fn new(inp: &'a [u8]) -> Self {
        BitRd { inp, pos: inp.len() - 1, pool: 0, left: 0 }
    }
    fn bits(&mut self, mut n: u32) -> u32 {
        let mut v = 0u32;
        while n > 0 {
            if self.left == 0 {
                self.pool = self.inp[self.pos];
                if self.pos == 0 {
                    self.pos = usize::MAX; // guard: next call would panic
                } else {
                    self.pos -= 1;
                }
                self.left = 8;
            }
            let take = n.min(self.left);
            v = (v << take)
                | ((self.pool >> (self.left - take)) as u32 & ((1u32 << take) - 1));
            self.left -= take;
            n -= take;
        }
        v
    }
}

pub fn decompress(sec: &[u8]) -> Vec<u8> {
    assert_eq!(&sec[..8], b"CRILAYLA", "bad CRILAYLA magic");
    let uncomp_size = u32::from_be_bytes(sec[8..12].try_into().unwrap()) as usize;
    let hdr_off = u32::from_be_bytes(sec[12..16].try_into().unwrap()) as usize;
    let mut out = vec![0u8; uncomp_size + 0x100];
    out[..0x100].copy_from_slice(&sec[hdr_off + 0x10..hdr_off + 0x10 + 0x100]);
    let out_end = 0x100 + uncomp_size - 1;
    let inp = &sec[..sec.len() - 0x100];
    let mut rd = BitRd::new(inp);
    let mut outp = 0usize;
    while outp < uncomp_size {
        let wpos = out_end - outp;
        if rd.bits(1) == 0 {
            out[wpos] = rd.bits(8) as u8;
            outp += 1;
        } else {
            let dist = rd.bits(13) as usize + 3;
            let mut length = 3usize;
            let mut escalated = true;
            for w in VLE {
                let g = rd.bits(w) as usize;
                length += g;
                if g != (1usize << w) - 1 {
                    escalated = false;
                    break;
                }
            }
            if escalated {
                loop {
                    let g = rd.bits(8) as usize;
                    length += g;
                    if g != 255 {
                        break;
                    }
                }
            }
            let mut wpos = wpos;
            let mut src = wpos + dist;
            for _ in 0..length {
                out[wpos] = out[src];
                wpos -= 1;
                src -= 1;
            }
            outp += length;
        }
    }
    out
}

/// Pack (width, value) tuples MSB-first and reverse the byte array, matching
/// the backward bit reader. Used by the fixture generator (Python) and tests.
pub fn pack_ops(ops: &[(u32, u32)]) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::new();
    for &(w, v) in ops {
        for i in (0..w).rev() {
            bits.push((v >> i) & 1 == 1);
        }
    }
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut b = vec![0u8; bits.len() / 8];
    for (i, bit) in bits.iter().enumerate() {
        if *bit {
            b[i / 8] |= 1 << (7 - (i % 8));
        }
    }
    b.reverse();
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(nblocks: usize) -> Vec<u8> {
        let mut ops: Vec<(u32, u32)> = Vec::new();
        for v in [0x57u32, 0x5A, 0x59, 0x58] {
            ops.push((1, 0));
            ops.push((8, v));
        }
        for _ in 1..nblocks {
            ops.extend_from_slice(&[(1, 1), (13, 1), (2, 1)]);
        }
        let stream = pack_ops(&ops);
        let mut sec: Vec<u8> = b"CRILAYLA".to_vec();
        sec.extend_from_slice(&(nblocks as u32 * 4).to_be_bytes());
        sec.extend_from_slice(&(stream.len() as u32).to_be_bytes());
        sec.extend_from_slice(&stream);
        sec.extend_from_slice(&[0xABu8; 0x100]);
        sec
    }

    #[test]
    fn pattern_round_trip() {
        let sec = fixture(1024);
        let out = decompress(&sec);
        assert_eq!(out.len(), 4096 + 0x100);
        assert!(out[..0x100].iter().all(|&b| b == 0xAB));
        let body = &out[0x100..];
        assert!(body.chunks(4).all(|c| c == b"XYZW"));
    }
}
