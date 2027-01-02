//! CRI-canonical CPK build: replicate the exact structure CpkMaker writes.
//!
//! Reference: the CpkMaker-built archives that load in the game and open
//! in YACpkTool (and the official data14.cpk). Their decoded schema:
//! * CpkHeader — 44 columns in CRI order; u64 offsets/sizes (0x56), u32
//!   counts (0x54), u8 version fields (0x52), Tvers string (0x5a), absent
//!   columns for unused sections (FileSize, TocCrc, Htoc*, Etoc*, ItocCrc,
//!   Gtoc*, Hgtoc*, TotalDataSize, Tocs, TotalFiles, Directories, Updates,
//!   Comment)
//! * CpkTocInfo — DirName(0x5a) FileName(0x5a) FileSize(0x54)
//!   ExtractSize(0x54) FileOffset(0x56) ID(0x54) + absent UserString(0x1a)
//! * CpkExtendId (ITOC) — ID(s32 0x55) TocIndex(s32 0x55)
//! * layout: header table @0x10 (section size LE at +8), "(c)CRI" @0x7FA,
//!   TOC @0x800, ITOC @ align_up(0x800+TocSize, 0x40), content @
//!   align_up(ITOC end, 0x800), per-entry payload alignment = Align
//!
//! Building merged data42 in this exact shape is what makes the result open
//! in YACpkTool (CriCpkMaker.AnalyzeCpkFile) and load in the game.

/// CpkHeader per-column store flags in CRI order. Absent-store flags
/// (0x0x/0x1x/0x2x) mark columns that exist in the schema but carry no
/// per-row value (unused sections / empty strings).
pub const HEADER_FIXED: &[(&str, u8)] = &[
    ("UpdateDateTime", 0x56),
    ("FileSize", 0x16), // absent
    ("ContentOffset", 0x56),
    ("ContentSize", 0x56),
    ("TocOffset", 0x56),
    ("TocSize", 0x56),
    ("TocCrc", 0x14), // absent
    ("HtocOffset", 0x16),
    ("HtocSize", 0x16),
    ("EtocOffset", 0x16),
    ("EtocSize", 0x16),
    ("ItocOffset", 0x56),
    ("ItocSize", 0x56),
    ("ItocCrc", 0x14),
    ("GtocOffset", 0x16),
    ("GtocSize", 0x16),
    ("GtocCrc", 0x14),
    ("HgtocOffset", 0x16),
    ("HgtocSize", 0x16),
    ("EnabledPackedSize", 0x56),
    ("EnabledDataSize", 0x56),
    ("TotalDataSize", 0x16),
    ("Tocs", 0x14),
    ("Files", 0x54),
    ("Groups", 0x54),
    ("Attrs", 0x54),
    ("TotalFiles", 0x14),
    ("Directories", 0x14),
    ("Updates", 0x14),
    ("Version", 0x52),
    ("Revision", 0x52),
    ("Align", 0x52),
    ("Sorted", 0x52),
    ("EnableFileName", 0x52),
    ("EID", 0x52),
    ("CpkMode", 0x54),
    ("Tvers", 0x5a),
    ("Comment", 0x1a),
    ("Codec", 0x54),
    ("DpkItoc", 0x54),
    ("EnableTocCrc", 0x52),
    ("EnableFileCrc", 0x52),
    ("CrcMode", 0x54),
    ("CrcTable", 0x5b),
];

/// The Tvers string CpkMaker stamps into every CPK it builds.
pub const CPK_TVERS: &str = "CPKMC2.49.32, DLL3.24.00";

/// CpkTocInfo columns in CRI order (UserString is an absent column).
pub const TOC_FIXED: &[(&str, u8)] = &[
    ("DirName", 0x5a),
    ("FileName", 0x5a),
    ("FileSize", 0x54),
    ("ExtractSize", 0x54),
    ("FileOffset", 0x56),
    ("ID", 0x54),
    ("UserString", 0x1a), // absent
];

/// CpkExtendId (ITOC) columns — CRI stores them as s32.
pub const ITOC_FIXED: &[(&str, u8)] = &[("ID", 0x55), ("TocIndex", 0x55)];

pub fn align_up(v: usize, a: usize) -> usize {
    if a == 0 || v % a == 0 {
        v
    } else {
        v + a - (v % a)
    }
}
