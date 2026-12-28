//! CRILAYLA (CRI Layla) decompression — exact port of the reference decoder
//! (Sewer56/CriFsV2Lib, CriLayla.cs, MIT).
//!
//! Block layout (an entry's payload when `compressed` is set):
//! ```text
//! [CRILAYLA header 0x10][LZ stream ... uncompHeaderOffset bytes][0x100 raw]
//! ```
//! header: magic "CRILAYLA" + u32 LE uncomp_size_of_comp_data (+8)
//!         + u32 LE uncomp_header_offset (+12).
//! The LZ stream is read BACKWARDS (bytes walked from the raw block toward
//! the header, bits MSB-first within each byte) and the output is written
//! backwards from the end; the first 0x100 bytes of the output are the raw
//! tail copied verbatim.

pub const RAW_TAIL_SIZE: usize = 0x100;
const MIN_COPY_LENGTH: usize = 3;

/// Decompress a CRILAYLA block. `input` starts at the CRILAYLA header.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() < 0x10 {
        return Err("CRILAYLA block too short for header".into());
    }
    if &input[..8] != b"CRILAYLA" {
        return Err("not a CRILAYLA block".into());
    }
    let uncomp_size = u32::from_le_bytes(input[8..12].try_into().unwrap()) as usize;
    let uncomp_header_offset = u32::from_le_bytes(input[12..16].try_into().unwrap()) as usize;
    let raw_at = uncomp_header_offset
        .checked_add(0x10)
        .ok_or("CRILAYLA offset overflow")?;
    if raw_at + RAW_TAIL_SIZE > input.len() {
        return Err(format!(
            "CRILAYLA raw tail out of range (raw_at {raw_at:#x}, len {:#x})",
            input.len()
        ));
    }

    let mut out = vec![0u8; uncomp_size + RAW_TAIL_SIZE];
    out[..RAW_TAIL_SIZE].copy_from_slice(&input[raw_at..raw_at + RAW_TAIL_SIZE]);

    // backward bit-reader state: `pos` = index of the *current* byte in
    // `input`, `bits_left` = unconsumed bits in it (MSB-first per byte,
    // bytes walked backwards — identical to the C# pointer arithmetic)
    let mut pos = raw_at; // compressedDataPtr
    let mut bits_left: u32 = 0;

    // index of the next output slot (C# writePtr), writes go backwards
    let mut write: usize = uncomp_size + RAW_TAIL_SIZE - 1;
    let min = RAW_TAIL_SIZE;

    /// Read `n` bits MSB-first, moving backward through the stream —
    /// exactly the C# reference's GetNextBit/Read2/Read8/ReadMax8/Read13
    /// semantics (they are all this one primitive).
    macro_rules! read_bits {
        ($n:expr) => {{
            let mut n: u32 = $n as u32;
            let mut acc: u32 = 0;
            while n > 0 {
                if bits_left == 0 {
                    pos -= 1;
                    bits_left = 8;
                }
                let take = if n < bits_left { n } else { bits_left };
                let byte = input[pos] as u32;
                acc = (acc << take) | ((byte >> (bits_left - take)) & ((1u32 << take) - 1));
                bits_left -= take;
                n -= take;
            }
            acc
        }};
    }

    while write >= min {
        if read_bits!(1) != 0 {
            // back-reference: 13-bit offset (+3), fibonacci-grown length
            let offset = read_bits!(13) as usize + MIN_COPY_LENGTH;
            let mut length = MIN_COPY_LENGTH;
            let mut level = read_bits!(2);
            length += level as usize;
            if level == (1 << 2) - 1 {
                level = read_bits!(3);
                length += level as usize;
                if level == (1 << 3) - 1 {
                    level = read_bits!(5);
                    length += level as usize;
                    if level == (1 << 5) - 1 {
                        loop {
                            let b = read_bits!(8) as u8;
                            level = b as u32;
                            length += level as usize;
                            if b != u8::MAX {
                                break;
                            }
                        }
                    }
                }
            }
            // LZ77 copy backwards: out[write - i] = out[write - i + offset]
            for i in 0..length {
                let idx = write - i;
                out[idx] = out[idx + offset];
            }
            write -= length;
        } else {
            out[write] = read_bits!(8) as u8;
            write -= 1;
        }
    }
    Ok(out)
}

/// True when the payload looks like a CRILAYLA block.
pub fn is_compressed(payload: &[u8]) -> bool {
    payload.len() >= 0x10 && &payload[..8] == b"CRILAYLA"
}
