//! ResCSV — the game's own resource-table format (the tables inside the
//! archives that reference models, textures, sounds…). Replicated from the
//! shared tool source, byte-for-byte:
//!
//! ```text
//! u32 row_count, u32 column_count            (little-endian throughout)
//! per row, 12 bytes: u32 cell_table_offset (from file start),
//!                    u32 cell_count,
//!                    u32 data_offset        (from file start)
//! per cell, 8 bytes: u32 value_offset (from the row's data_offset),
//!                    u32 type
//! ```
//!
//! Types: 0 = text (AES-256-CBC/PKCS#7 with the game's table key, stored as
//! upper-case hex), 2 = u32, 3 = f32, 4 = i8, 5 = i16, 6 = u32 (id-like),
//! 1 and 7 = empty. Encoding rebuilds the file with fresh offsets so edits
//! of any size stay valid.

use crate::aesfile;

/// One decoded cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Text(String),
    UInt(u32),
    Float(f32),
    I8(i8),
    I16(i16),
    Id(u32),
    Empty,
}

impl Cell {
    pub fn type_id(&self) -> u32 {
        match self {
            Cell::Text(_) => 0,
            Cell::Empty => 1,
            Cell::UInt(_) => 2,
            Cell::Float(_) => 3,
            Cell::I8(_) => 4,
            Cell::I16(_) => 5,
            Cell::Id(_) => 6,
        }
    }
}

/// One row: its cells, plus the original ids when parsed.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
}

/// A parsed ResCSV table.
#[derive(Debug, Clone, Default)]
pub struct Table {
    pub rows: Vec<Row>,
    pub columns: usize,
}

fn u32le(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
        .ok_or_else(|| format!("ResCSV: read past end at {at:#x}"))
}

/// Decodes one cell value from the data area.
fn decode_value(typ: u32, data: &[u8], value_off: usize) -> Result<Cell, String> {
    let at = value_off;
    match typ {
        1 | 7 => Ok(Cell::Empty),
        0 => {
            // upper-case hex of the AES-256-CBC ciphertext, NUL-terminated
            let end = data[at..]
                .iter()
                .position(|&b| b == 0)
                .map(|p| at + p)
                .ok_or("ResCSV: text has no NUL terminator")?;
            let hex = std::str::from_utf8(&data[at..end])
                .map_err(|_| "ResCSV: text is not ASCII hex")?;
            let ct = hex_decode(hex).ok_or("ResCSV: text is not valid hex")?;
            let pt = aesfile::decrypt_table_text(&ct)?;
            Ok(Cell::Text(String::from_utf8_lossy(&pt).into_owned()))
        }
        2 => Ok(Cell::UInt(u32le(data, at)?)),
        3 => {
            let w = data.get(at..at + 4).ok_or("ResCSV: float out of range")?;
            Ok(Cell::Float(f32::from_le_bytes([w[0], w[1], w[2], w[3]])))
        }
        4 => Ok(Cell::I8(data.get(at).copied().ok_or("ResCSV: i8 out of range")? as i8)),
        5 => {
            let w = data.get(at..at + 2).ok_or("ResCSV: i16 out of range")?;
            Ok(Cell::I16(i16::from_le_bytes([w[0], w[1]])))
        }
        6 => Ok(Cell::Id(u32le(data, at)?)),
        other => Err(format!("ResCSV: unknown cell type {other}")),
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || s.is_empty() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

impl Table {
    /// Parses a ResCSV blob. Cell values are decoded; text is decrypted.
    pub fn parse(blob: &[u8]) -> Result<Table, String> {
        if blob.len() < 8 {
            return Err("ResCSV: shorter than the header".into());
        }
        let rows = u32le(blob, 0)? as usize;
        let columns = u32le(blob, 4)? as usize;
        if rows > 1_000_000 || columns > 4096 {
            return Err(format!("ResCSV: implausible shape {rows}×{columns}"));
        }
        let mut table = Table { rows: Vec::with_capacity(rows), columns };
        for r in 0..rows {
            let head = 8 + r * 12;
            let cell_at = u32le(blob, head)? as usize;
            let cell_count = u32le(blob, head + 4)? as usize;
            let data_at = u32le(blob, head + 8)? as usize;
            if cell_at + cell_count * 8 > blob.len() {
                return Err(format!("ResCSV: row {r} cell table out of range"));
            }
            let mut cells = Vec::with_capacity(cell_count.min(columns.max(1)));
            for c in 0..cell_count {
                let e = cell_at + c * 8;
                let value_off = u32le(blob, e)? as usize;
                let typ = u32le(blob, e + 4)?;
                cells.push(decode_value(typ, blob, data_at + value_off)?);
            }
            table.rows.push(Row { cells });
        }
        Ok(table)
    }

    /// Encodes the table with fresh offsets. Text cells are encrypted with
    /// the game's table key and stored as upper-case hex.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        // pass 1: build the data area and every cell entry; sizes are
        // fixed-width so all absolute offsets are known before writing
        let mut data: Vec<u8> = Vec::new();
        let mut row_cells: Vec<Vec<(u32, u32)>> = Vec::new(); // value_off, type
        let mut row_data_starts: Vec<u32> = Vec::new();
        for row in &self.rows {
            let row_data_start = data.len() as u32;
            row_data_starts.push(row_data_start);
            let mut cells_here: Vec<(u32, u32)> = Vec::new();
            for cell in &row.cells {
                let (typ, blob) = match cell {
                    Cell::Empty => (1u32, Vec::new()),
                    Cell::UInt(v) => (2, v.to_le_bytes().to_vec()),
                    Cell::Float(f) => (3, f.to_le_bytes().to_vec()),
                    Cell::I8(v) => (4, vec![*v as u8]),
                    Cell::I16(v) => (5, v.to_le_bytes().to_vec()),
                    Cell::Id(v) => (6, v.to_le_bytes().to_vec()),
                    Cell::Text(s) => {
                        let pt = aesfile::encrypt_pkcs7(s.as_bytes());
                        let hexc = hex_encode(&pt);
                        let mut b = hexc.into_bytes();
                        b.push(0);
                        (0, b)
                    }
                };
                cells_here.push((data.len() as u32 - row_data_start, typ));
                data.extend_from_slice(&blob);
            }
            row_cells.push(cells_here);
        }

        // pass 2: emit with absolute offsets (from the start of the file)
        let cells_abs = (8 + self.rows.len() * 12) as u32;
        let data_abs = cells_abs
            + row_cells.iter().map(|c| c.len() as u32 * 8).sum::<u32>();
        let mut out = Vec::with_capacity(data_abs as usize + data.len());
        out.extend_from_slice(&(self.rows.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.columns as u32).to_le_bytes());
        let mut cursor = cells_abs;
        for (cells, start) in row_cells.iter().zip(&row_data_starts) {
            out.extend_from_slice(&cursor.to_le_bytes());
            out.extend_from_slice(&(cells.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data_abs + start).to_le_bytes());
            cursor += cells.len() as u32 * 8;
        }
        for cells in &row_cells {
            for (off, typ) in cells {
                out.extend_from_slice(&off.to_le_bytes());
                out.extend_from_slice(&typ.to_le_bytes());
            }
        }
        out.extend_from_slice(&data);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_types() {
        let mut t = Table { rows: Vec::new(), columns: 7 };
        t.rows.push(Row {
            cells: vec![
                Cell::Text("hello character table".into()),
                Cell::UInt(42),
                Cell::Float(1.5),
                Cell::I8(-3),
                Cell::I16(7000),
                Cell::Id(0xDEAD_BEEF),
                Cell::Empty,
            ],
        });
        t.rows.push(Row {
            cells: vec![Cell::Text("".into()), Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty],
        });
        let blob = t.encode().unwrap();
        let back = Table::parse(&blob).unwrap();
        assert_eq!(back.rows.len(), 2);
        assert_eq!(back.rows[0].cells[0], Cell::Text("hello character table".into()));
        assert_eq!(back.rows[0].cells[1], Cell::UInt(42));
        assert_eq!(back.rows[0].cells[2], Cell::Float(1.5));
        assert_eq!(back.rows[0].cells[3], Cell::I8(-3));
        assert_eq!(back.rows[0].cells[4], Cell::I16(7000));
        assert_eq!(back.rows[0].cells[5], Cell::Id(0xDEAD_BEEF));
        assert_eq!(back.rows[0].cells[6], Cell::Empty);
        assert_eq!(back.rows[1].cells[0], Cell::Text("".into()));
    }
}
