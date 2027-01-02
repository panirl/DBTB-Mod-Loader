#!/usr/bin/env python3
"""DBTB Mod Manager - Python reference implementation of the core layers.

Mirrors what the Rust app implements; runs the same fixtures so Rust tests
and these tests assert byte-identical behavior. Layers:
  utf      - CRI @UTF table parse/build (big-endian, packed schema, XOR variant)
  cpk      - CPK container: header/TOC/ITOC parse, extract, rebuild (merge)
  crilayla - CRILAYLA codec (decompress; handcrafted-stream round trips)
  aesfile  - per-file AES-256-CBC/PKCS7 content layer (key from the user)
  names    - name resolution: plaintext / AES / dictionary by engine-hash
             candidates (hash function pluggable until a real sample locks it)
  mods     - mod import, conflict diff, priority resolution, merge planning
Run: python ref_cpk.py            -> builds fixtures + runs all tests
"""
import hashlib
import io
import json
import os
import struct
import sys

# ---------------------------------------------------------------- utf tables
M0, T0 = 0x0000655F, 0x00004115          # @UTF header scrambler constants


def utf_xor_stream(n, first=0):
    """Byte stream used to de/encrypt an @UTF table (per CriPakTools)."""
    m = (M0 + first) & 0xFFFFFFFF
    out = bytearray(n)
    for i in range(n):
        out[i] = m & 0xFF
        m = (m * T0) & 0xFFFFFFFF
    return bytes(out)


class Utf:
    """One @UTF table: schema + rows. Values: int/str/bytes."""

    def __init__(self, name, rows, columns=None):
        self.name = name
        self.rows = rows
        self.columns = columns  # optional [(name, type_hint)] in order

    @staticmethod
    def parse(buf, offset=0):
        """buf: bytes of the whole section (signature area + table)."""
        base = offset + 0x10                     # @UTF magic after section hdr
        magic = buf[base:base + 4]
        scrambled = magic != b"@UTF"
        if scrambled:
            stream = utf_xor_stream(len(buf) - base)
            buf = (buf[:base] + bytes(a ^ b for a, b in
                                      zip(buf[base:], stream)))
            magic = buf[base:base + 4]
        assert magic == b"@UTF", f"bad @UTF magic {magic!r}"
        size, rows_off, str_off, data_off = struct.unpack_from(">4I", buf, base + 4)
        _tname, ncols, roww, nrows = struct.unpack_from(
            ">IHHI", buf, base + 0x14)
        end = base + 8 + size
        # schema
        p = base + 0x20
        cols = []
        for _ in range(ncols):
            flag = buf[p]
            cname_off, = struct.unpack_from(">I", buf, p + 1)
            p += 5
            cname = Utf._pool_str(buf, base + 8 + str_off + cname_off)
            const_val = None
            store, typ = flag >> 4, flag & 0x0F
            if store == 3:                        # constant
                const_val, p = Utf._read_typed(buf, p, typ)
            cols.append((cname, store, typ, const_val))
        # rows
        rows = []
        for i in range(nrows):
            rp = base + 8 + rows_off + i * roww
            row = {}
            for cname, store, typ, cval in cols:
                if store == 0:
                    row[cname] = Utf._zero(typ)
                elif store == 3:
                    row[cname] = cval
                else:
                    val, rp = Utf._read_typed(buf, rp, typ, buf_full=buf,
                                              pool=base + 8 + str_off,
                                              data=base + 8 + data_off)
                    row[cname] = val
            rows.append(row)
        return Utf("", rows), scrambled

    @staticmethod
    def _pool_str(buf, pos):
        e = buf.index(b"\x00", pos)
        return buf[pos:e].decode("utf-8", "replace")

    @staticmethod
    def _zero(typ):
        if typ == 0x0A:
            return ""
        if typ == 0x0B:
            return b""
        return 0

    @staticmethod
    def _read_typed(buf, p, typ, buf_full=None, pool=0, data=0):
        if typ <= 0x01:
            v = buf[p]; p += 1
        elif typ <= 0x03:
            v = struct.unpack_from(">H", buf, p)[0]; p += 2
        elif typ <= 0x05:
            v = struct.unpack_from(">I", buf, p)[0]; p += 4
        elif typ <= 0x07:
            v = struct.unpack_from(">Q", buf, p)[0]; p += 8
        elif typ == 0x08:
            v = struct.unpack_from(">f", buf, p)[0]; p += 4
        elif typ == 0x0A:
            so, = struct.unpack_from(">I", buf, p); p += 4
            v = Utf._pool_str(buf_full or buf, pool + so)
        elif typ == 0x0B:
            do, ds = struct.unpack_from(">II", buf, p); p += 8
            v = (buf_full or buf)[data + do:data + do + ds]
        else:
            raise ValueError(f"type {typ:#x}")
        return v, p

    @staticmethod
    def _typ(v):
        if isinstance(v, str):
            return 0x0A
        if isinstance(v, (bytes, bytearray)):
            return 0x0B
        if isinstance(v, bool):
            return 0x00
        if 0 <= v < 0x100:
            return 0x00
        if 0 <= v < 0x10000:
            return 0x02
        if 0 <= v < 0x100000000:
            return 0x04
        return 0x06


def build_utf_table(name, rows):
    """Full @UTF table builder used by the CPK writer (per-row storage)."""
    cols = []
    for r in rows:
        for k in r:
            if k not in [c[0] for c in cols]:
                typ = max(Utf._typ(r[k]) for r in rows if k in r)
                cols.append((k, typ))
    pool = bytearray()
    refs = {}
    for k, _ in cols:
        refs.setdefault(k, len(pool))
        pool += k.encode() + b"\x00"
    for r in rows:
        for k, typ in cols:
            v = r.get(k, Utf._zero(typ))
            if typ == 0x0A and v not in refs:
                refs[v] = len(pool)
                pool += v.encode() + b"\x00"
    schema = bytearray()
    for k, typ in cols:
        schema += struct.pack(">BI", 0x50 | typ, refs[k])
    ncols = len(cols)
    roww = sum({0: 1, 2: 2, 4: 4, 6: 8, 8: 4, 0x0A: 4}.get(t, 8) for _, t in cols)
    # data blob for 0x0B columns (bytes appended after rows area? keep none:
    # store small bytes inline via data section appended after rows)
    data = bytearray()
    rows_blob = bytearray()
    for r in rows:
        for k, typ in cols:
            v = r.get(k, Utf._zero(typ))
            if typ == 0x0A:
                rows_blob += struct.pack(">I", refs[v])
            elif typ == 0x0B:
                rows_blob += struct.pack(">II", len(data), len(v))
                data += v
            else:
                w = {0: 1, 2: 2, 4: 4, 6: 8, 8: 4}[typ]
                rows_blob += int(v).to_bytes(w, "big")
    hdr_size = 0x20 + len(schema)
    rows_off = hdr_size - 8
    str_off = rows_off + len(rows_blob)
    data_off = str_off + len(pool)
    size = data_off + len(data)
    t = bytearray()
    t += b"@UTF" + struct.pack(">IIIIIHHI", size, rows_off, str_off,
                               data_off, refs.get(name, 0), ncols,
                               roww, len(rows))
    t += schema + rows_blob + pool + data
    return bytes(t)


def utf_section(sig, table):
    """16-byte section header ('TOC ', ...) + @UTF table."""
    return sig + struct.pack(">I", len(table)) + b"\x00" * 8 + table


# ---------------------------------------------------------------- crilayla
VLE = (2, 3, 5, 8)


def crilayla_decompress(sec):
    assert sec[:8] == b"CRILAYLA", "bad CRILAYLA magic"
    uncomp_size, hdr_off = struct.unpack_from(">iI", sec, 8)
    out = bytearray(uncomp_size + 0x100)
    out[0:0x100] = sec[hdr_off + 0x10:hdr_off + 0x10 + 0x100]
    out_end = 0x100 + uncomp_size - 1
    inp = sec[:len(sec) - 0x100]
    pos = len(inp) - 1
    pool = bits_left = 0
    outp = 0

    def bits(n):
        nonlocal pool, bits_left, pos
        v = 0
        while n > 0:
            if bits_left == 0:
                pool = inp[pos]; pos -= 1; bits_left = 8
            take = min(n, bits_left)
            v = (v << take) | ((pool >> (bits_left - take)) & ((1 << take) - 1))
            bits_left -= take
            n -= take
        return v

    while outp < uncomp_size:
        wpos = out_end - outp
        if bits(1) == 0:
            out[wpos] = bits(8)
            outp += 1
        else:
            dist = bits(13) + 3
            length = 3
            for w in VLE:
                g = bits(w)
                length += g
                if g != (1 << w) - 1:
                    break
            else:
                while True:
                    g = bits(8)
                    length += g
                    if g != 255:
                        break
            src = wpos + dist
            for _ in range(length):
                out[wpos] = out[src]
                wpos -= 1
                src -= 1
            outp += length
    return bytes(out)


def crilayla_pack_ops(ops, pad_bits=0):
    """Encode (width, value) tuples MSB-first, then reverse bytes
    (the decoder walks input backwards)."""
    bits = []
    for w, v in ops:
        for i in range(w - 1, -1, -1):
            bits.append((v >> i) & 1)
    bits += [0] * ((-len(bits)) % 8) if pad_bits else []
    bits += [0] * ((-len(bits)) % 8)
    b = bytearray(len(bits) // 8)
    for i, bit in enumerate(bits):
        if bit:
            b[i // 8] |= 1 << (7 - (i % 8))
    return bytes(reversed(b))


def crilayla_compress_pattern(nblocks, hdr):
    """Craft a section whose body is b'XYZW' * nblocks (nblocks >= 256 so the
    stream truly compresses below the raw size and the CPK compression flag
    fires, matching how real CPKs behave). Decode order is backward: 4
    literals, then (nblocks-1) overlapping matches at forward distance 4."""
    ops = [(1, 0), (8, 0x57), (1, 0), (8, 0x5A),
           (1, 0), (8, 0x59), (1, 0), (8, 0x58)]   # flags + W Z Y X (backward)
    for _ in range(nblocks - 1):
        ops += [(1, 1), (13, 1), (2, 1)]           # fwd dist 4, len 4
    stream = crilayla_pack_ops(ops)
    hdr = bytes(hdr)
    assert len(hdr) == 0x100
    sec = b"CRILAYLA" + struct.pack(">iI", nblocks * 4, len(stream))
    return sec + stream + hdr


# ---------------------------------------------------------------- cpk layer
CRI_ALIGN = 0x800


class CpkEntry:
    def __init__(self, dirn, fname, payload, compressed=False, extract=None,
                 ident=None):
        self.dir = dirn or ""
        self.name = fname or ""
        self.payload = payload                # as stored (compressed bytes if compressed)
        self.compressed = compressed
        self.extract = extract if extract is not None else len(payload)
        self.ident = ident
        self.source = None                    # mod name if from a mod


class Cpk:
    """Minimal CPK: header + TOC (+ optional ITOC passthrough not needed)."""

    def __init__(self, align=0x800):
        self.align = align
        self.entries = []
        self.header_extra = {}                # raw extra fields passthrough

    # ---- parse ----
    @staticmethod
    def load(path):
        c = Cpk()
        buf = open(path, "rb").read()
        assert buf[:4] == b"CPK ", "not a CPK"
        hdr, _ = Utf.parse(buf, 0)
        row = hdr.rows[0]
        toc_off = row.get("TocOffset", 0)
        c.align = int(row.get("Align", 0x800) or 0x800)
        if not toc_off:
            raise ValueError("CPK without TOC not supported (ID mode only)")
        toc_sig_off = toc_off
        assert buf[toc_sig_off:toc_sig_off + 4] == b"TOC ", "bad TOC sig"
        toc, _ = Utf.parse(buf, toc_sig_off)
        base = min(toc_off, int(row.get("ContentOffset") or toc_off))
        if base < 0:
            base = toc_off
        for r in toc.rows:
            fo = int(r.get("FileOffset", 0))
            fs = int(r.get("FileSize", 0))
            es = int(r.get("ExtractSize", 0)) or fs
            off = fo + base
            if c.align and off % c.align:
                off += c.align - (off % c.align)
            payload = buf[off:off + fs]
            comp = es > fs
            c.entries.append(CpkEntry(r.get("DirName", ""), r.get("FileName", ""),
                                      payload, compressed=comp, extract=es))
        return c

    # ---- write ----
    def build(self):
        # FileOffsets are relative to ContentOffset (which we place right
        # after the TOC section), but every real loader aligns ABSOLUTE
        # offsets, so padding must keep content_start+len(content) aligned.
        def make_rows(content_len):
            rows, cur = [], 0
            for e in self.entries:
                abs_pos = CRI_ALIGN + toc_len + cur
                if self.align and abs_pos % self.align:
                    cur += self.align - (abs_pos % self.align)
                rows.append({
                    "DirName": e.dir, "FileName": e.name,
                    "FileSize": len(e.payload), "ExtractSize": int(e.extract),
                    "FileOffset": cur,
                    "ID": int(e.ident or 0),
                })
                cur += len(e.payload)
            return rows, cur

        toc_len = 0
        for _ in range(3):                    # converges in <=2 passes
            rows, total = make_rows(0)
            toc = utf_section(b"TOC ", build_utf_table("TOC", rows))
            if len(toc) == toc_len:
                break
            toc_len = len(toc)
        assert len(toc) == toc_len
        hdr_table = build_utf_table("CPK", [{
            "TocOffset": 0x800, "ContentOffset": 0x800 + toc_len,
            "SystemEndian": 0xFEFF, "Files": len(self.entries),
            "Align": self.align, "DataL": 0, "DataH": 0,
            "ETOCOffset": 0, "ContentOffsetSize": 0,
            "ContentOffsetUpper": 0, "TocOffsetUpper": 0,
        }])
        head = utf_section(b"CPK ", hdr_table)
        assert len(head) + len(toc) <= CRI_ALIGN, \
            f"header+TOC too big: {len(head)+len(toc)}"
        out = bytearray(CRI_ALIGN)
        out[0:len(head)] = head
        out[0x7FA:0x7FA + 6] = b"(c)CRI"
        out[CRI_ALIGN:CRI_ALIGN + len(toc)] = toc
        content = bytearray(total)
        for e, row in zip(self.entries, rows):
            p = row["FileOffset"]
            content[p:p + len(e.payload)] = e.payload
        out += content
        return bytes(out)

    # ---- extract ----
    def extract(self, e):
        if e.compressed:
            return crilayla_decompress(e.payload)
        return e.payload


# ---------------------------------------------------------------- aes layer
KEY = bytes.fromhex("6CAFB47A2FB34C4BBC3F64E7ED45EB190EEE0D7186474BF5A94F4C2CABD9698E")
IV = bytes.fromhex("F59288CF7F944A01A293C6418B81E0F2")


def aes_encrypt(data):
    """AES-256-CBC/PKCS7, fixed IV per the game's table-text scheme."""
    from Crypto.Cipher import AES
    pad = 16 - len(data) % 16
    data = data + bytes([pad]) * pad
    return AES.new(KEY, AES.MODE_CBC, IV).encrypt(data)


def aes_decrypt_maybe(data):
    """Decrypt if it looks like our AES layer; else return raw (passthrough).
    Valid PKCS7 padding + parseable content is the acceptance test."""
    from Crypto.Cipher import AES
    if len(data) == 0 or len(data) % 16 or len(data) > 1 << 30:
        return data, False
    pt = AES.new(KEY, AES.MODE_CBC, IV).decrypt(data)
    pad = pt[-1]
    if not (1 <= pad <= 16) or pt[-pad:] != bytes([pad]) * pad:
        return data, False
    pt = pt[:-pad]
    # acceptance: plaintext should be mostly printable/utf8-ish or binary
    # asset magic we know; otherwise assume wrong layer.
    if pt[:4] in (b"CRIL", b"\x89PNG", b"RIFF", b"OggS") or _printable(pt):
        return pt, True
    return data, False


def _printable(pt, frac=0.85):
    sample = pt[:4096]
    ok = sum(1 for b in sample if 32 <= b < 127 or b in (9, 10, 13))
    return len(sample) and ok / len(sample) >= frac


# ---------------------------------------------------------------- names
def fnv1a64_utf8(s):
    h = 0xCBF29CE484222325
    for b in s.encode("utf-8"):
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def fnv1a64_utf16(s):
    h = 0xCBF29CE484222325
    for b in s.encode("utf-16-le"):
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


class NameResolver:
    """Resolves hashed/encrypted TOC names via the bundled dictionary.
    Strategies are tried in order until one hits:
      1. plaintext match in dictionary (or looks like a real path)
      2. AES decrypt (the table-text key) -> dictionary
      3. engine-hash candidates -> dictionary (pluggable: fnv1a64 utf8/utf16;
         replaceable with the DBTB engine hash once a real sample confirms it)
    """

    def __init__(self, names_file):
        self.by_name = {}
        self.by_hash = {}
        with open(names_file, "r", encoding="utf-8") as f:
            for line in f:
                n = line.strip()
                if n:
                    self.by_name[n] = True
                    for h in self.hashes(n):
                        self.by_hash.setdefault(h, n)

    @staticmethod
    def hashes(n):
        return [fnv1a64_utf8(n), fnv1a64_utf16(n)]

    def resolve(self, raw):
        if isinstance(raw, int):              # ID-mode numeric entry
            if raw in self.by_hash:
                return self.by_hash[raw], "hash"
            return str(raw), "unresolved"
        if raw in self.by_name or (raw.startswith("data/") and "." in raw):
            return raw, "plain"
        if len(raw) % 16 == 0 and len(raw) >= 32:
            try:
                pt, ok = aes_decrypt_maybe(raw.encode("utf-8", "surrogateescape"))
                if ok and pt.decode("utf-8", "ignore") in self.by_name:
                    return pt.decode(), "aes"
            except Exception:
                pass
        for h in self.hashes(raw):
            if h in self.by_hash:
                return self.by_hash[h], "hash"
        return raw, "unresolved"


# ---------------------------------------------------------------- mod layer
class Mod:
    def __init__(self, name, manifest, cpk_path):
        self.name = name
        self.manifest = manifest            # dict from mod.txt
        self.cpk_path = cpk_path
        self.enabled = False
        self.priority = 0                   # blanket priority (higher wins)
        self.file_overrides = {}            # file key -> wins over this mod? no:
        # per-file priority: {file_key: mod_name that wins}

    @staticmethod
    def load_manifest(txt):
        out = {}
        for line in txt.splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            k, v = line.split("=", 1)
            out[k.strip().lower()] = v.strip()
        return out


def mod_files(cpk, resolver):
    """(resolved_key -> original toc name) for every entry of a mod cpk."""
    out = {}
    for e in cpk.entries:
        key, _st = resolver.resolve((e.dir + "/" + e.name) if e.dir else e.name)
        out[key] = e.dir + "/" + e.name
    return out


def conflicts(mods_files):
    """files touched by >1 mod -> {file: [mod names...]}"""
    seen = {}
    for m, files in mods_files.items():
        for k in files:
            seen.setdefault(k, []).append(m)
    return {k: v for k, v in seen.items() if len(v) > 1}


def plan_merge(base_cpk, mods, enabled, mods_files, per_file, state_sources):
    """Compute the new entry list:
      - base entries not owned by a disabled mod stay
      - enabled mods' entries replace/add, priority order decides conflicts
      - per_file overrides: {file: winner_mod}
    Returns (entries, warnings).
    """
    order = sorted([m for m in mods if m.name in enabled],
                   key=lambda m: (m.priority, m.name))
    warnings = []
    winner = {}
    for m in order:
        for k in mods_files[m.name]:
            w = per_file.get(k, m.name)
            if k in winner and winner[k] != w:
                warnings.append(f"conflict {k}: {winner[k]} overridden by {w}")
            winner[k] = w
    # map winner mod -> its entries
    out = []
    for e in base_cpk.entries:
        key = (e.dir + "/" + e.name) if e.dir else e.name
        src = state_sources.get(key)
        if src and src not in enabled and winner.get(key, src) == src:
            continue                        # removed because its mod is off
        if key in winner:
            continue                        # replaced by a mod
        out.append(e)
    for m in order:
        for k, orig in mods_files[m.name].items():
            if winner[k] != m.name:
                continue
            e = next(x for x in Cpk.load(m.cpk_path).entries
                     if (x.dir + "/" + x.name) == orig)
            e.source = m.name
            out.append(e)
    return out, warnings


# ---------------------------------------------------------------- fixtures
def write_fixtures(outdir):
    """Deterministic fixtures shared by Python and Rust tests."""
    os.makedirs(outdir, exist_ok=True)
    # 1) synthetic base CPK (vanilla): plaintext names, one CRILAYLA entry
    body = b"XYZW" * 1024                 # 4 KiB pattern; CRILAYLA compresses
    cril = crilayla_compress_pattern(1024, b"\xAB" * 0x100)
    base = Cpk()
    base.entries = [
        CpkEntry("data/emotes", "idle.bac", b"vanilla-idle-1"),
        CpkEntry("data/shaders", "char.emb", b"vanilla-shader"),
        CpkEntry("data/emotes", "packed.bac", cril, compressed=True,
                 extract=len(body) + 0x100),
        CpkEntry("", "rootfile.txt", b"root-payload"),
    ]
    base_p = os.path.join(outdir, "base.cpk")
    open(base_p, "wb").write(base.build())
    # 2) mod A cpk (replaces idle.bac, adds new.txt)
    ma = Cpk()
    ma.entries = [
        CpkEntry("data/emotes", "idle.bac", b"MODA-idle"),
        CpkEntry("data/emotes", "new.txt", b"MODA-new"),
    ]
    pa = os.path.join(outdir, "modA.cpk")
    open(pa, "wb").write(ma.build())
    # 3) mod B cpk (also replaces idle.bac + shaders)
    mb = Cpk()
    mb.entries = [
        CpkEntry("data/emotes", "idle.bac", b"MODB-idle"),
        CpkEntry("data/shaders", "char.emb", b"MODB-shader"),
    ]
    pb = os.path.join(outdir, "modB.cpk")
    open(pb, "wb").write(mb.build())
    # 4) AES fixture
    open(os.path.join(outdir, "aes_plain.bin"), "wb").write(b"hello table text\n")
    open(os.path.join(outdir, "aes_enc.bin"), "wb").write(
        aes_encrypt(b"hello table text\n"))
    # 5) manifest fixture
    open(os.path.join(outdir, "modA.txt"), "w").write(
        "# mod A\nname=ModA\nauthor=tester\nversion=1.0\n")
    meta = {
        "base_md5": hashlib.md5(open(base_p, "rb").read()).hexdigest(),
        "modA_md5": hashlib.md5(open(pa, "rb").read()).hexdigest(),
        "modB_md5": hashlib.md5(open(pb, "rb").read()).hexdigest(),
        "aes_enc": open(os.path.join(outdir, "aes_enc.bin"), "rb").read().hex(),
        "base_entries": [e.dir + "/" + e.name for e in base.entries],
    }
    json.dump(meta, open(os.path.join(outdir, "meta.json"), "w"), indent=1)
    print("fixtures written to", outdir)


# ---------------------------------------------------------------- tests
def main():
    work = "/home/z/my-project/scripts/work"
    fx = os.path.join(work, "fixtures")
    write_fixtures(fx)

    ok = True

    def check(cond, msg):
        nonlocal ok
        print(("  [OK] " if cond else "  [FAIL] ") + msg)
        ok = ok and cond

    print("== utf round trip")
    rows = [{"DirName": "data/x", "FileName": "a.bin", "FileSize": 5,
             "ExtractSize": 5, "FileOffset": 0},
            {"DirName": "", "FileName": "b.bin", "FileSize": 3,
             "ExtractSize": 3, "FileOffset": 8}]
    t = build_utf_table("TOC", rows)
    p, _ = Utf.parse(utf_section(b"TOC ", t), 0)
    check(len(p.rows) == 2 and p.rows[0]["FileName"] == "a.bin"
          and p.rows[1]["FileSize"] == 3, "@UTF build->parse round trip")

    print("== cpk synthetic round trip")
    c = Cpk.load(fx + "/base.cpk")
    check([e.dir + "/" + e.name for e in c.entries] ==
          ["data/emotes/idle.bac", "data/shaders/char.emb",
           "data/emotes/packed.bac", "/rootfile.txt"], "TOC names parsed")
    check(c.extract(c.entries[0]) == b"vanilla-idle-1", "plain payload")
    check(c.extract(c.entries[2]) == b"\xAB" * 0x100 + b"XYZW" * 1024,
          "CRILAYLA entry decodes (header+body)")
    # rebuild -> parse -> extract all
    rebuilt = c.build()
    open(fx + "/base_rebuilt.cpk", "wb").write(rebuilt)
    c2 = Cpk.load(fx + "/base_rebuilt.cpk")
    check(all(c2.extract(e2) == c.extract(e) for e2, e in
              zip(c2.entries, c.entries)), "rebuild round trip byte-equal")

    print("== name resolution")
    nres = NameResolver("/home/z/my-project/download/dbtb-mod-manager/assets/names.txt")
    r, st = nres.resolve("data/adam_shader/shader_age_cs.emz")
    check(r == "data/adam_shader/shader_age_cs.emz" and st == "plain",
          "plaintext dictionary hit")
    h = fnv1a64_utf8("data/adam_shader/shader_age_cs.emz")
    r, st = nres.resolve(h)               # ID-mode numeric entry
    check(r == "data/adam_shader/shader_age_cs.emz" and st == "hash",
          "engine-hash candidate hit (fnv1a64)")
    r, st = nres.resolve(0xDEADBEEF)
    check(st == "unresolved", "unknown ID stays unresolved, no crash")

    print("== aes layer")
    enc = aes_encrypt(b"hello table text\n")
    pt, was = aes_decrypt_maybe(enc)
    check(pt == b"hello table text\n" and was, "aes round trip")
    pt, was = aes_decrypt_maybe(b"plain data, not 16-aligned")
    check(pt == b"plain data, not 16-aligned" and not was, "passthrough")

    print("== mod planning")
    mA = Mod("ModA", Mod.load_manifest(open(fx + "/modA.txt").read()), fx + "/modA.cpk")
    mB = Mod("ModB", {"name": "ModB"}, fx + "/modB.cpk")
    cpka, cpkb = Cpk.load(fx + "/modA.cpk"), Cpk.load(fx + "/modB.cpk")
    mf = {"ModA": mod_files(cpka, nres), "ModB": mod_files(cpkb, nres)}
    conf = conflicts(mf)
    check("data/emotes/idle.bac" in conf, "conflict detected (idle.bac)")
    entries, warns = plan_merge(c, [mA, mB], {"ModA"}, mf, {},
                                {"data/emotes/idle.bac": "ModA"})
    got = {(e.dir or "") + "/" + e.name: e.payload for e in entries}
    check(got["data/emotes/idle.bac"] == b"MODA-idle", "enabled mod wins")
    check("data/emotes/new.txt" in got, "mod-added file present")
    check("data/shaders/char.emb" in got and
          got["data/shaders/char.emb"] == b"vanilla-shader",
          "disabled mod leaves vanilla untouched")
    entries, _ = plan_merge(c, [mA, mB], {"ModA", "ModB"}, mf, {}, {})
    got = {(e.dir or "") + "/" + e.name: e.payload for e in entries}
    mB.priority = 5
    entries, _ = plan_merge(c, [mA, mB], {"ModA", "ModB"}, mf, {}, {})
    got = {(e.dir or "") + "/" + e.name: e.payload for e in entries}
    check(got["data/emotes/idle.bac"] == b"MODB-idle",
          "blanket priority: higher mod wins")
    entries, _ = plan_merge(c, [mA, mB], {"ModA", "ModB"}, mf,
                            {"data/emotes/idle.bac": "ModA"}, {})
    got = {(e.dir or "") + "/" + e.name: e.payload for e in entries}
    check(got["data/emotes/idle.bac"] == b"MODA-idle",
          "per-file override beats blanket priority")
    entries, _ = plan_merge(c, [mA, mB], set(), mf, {}, {})
    check(all((e.dir or "") + "/" + e.name != "data/emotes/new.txt"
              for e in entries), "all disabled -> vanilla only")

    print("== merged cpk validity")
    entries, _ = plan_merge(c, [mA, mB], {"ModA", "ModB"}, mf, {}, {})
    merged = Cpk()
    merged.entries = entries
    mp = fx + "/merged.cpk"
    open(mp, "wb").write(merged.build())
    mc = Cpk.load(mp)
    gm = {(e.dir or "") + "/" + e.name: e.payload for e in mc.entries}
    check(gm["data/emotes/idle.bac"] == b"MODB-idle" and
          gm["data/shaders/char.emb"] == b"MODB-shader" and
          gm["data/emotes/new.txt"] == b"MODA-new",
          "merged CPK parses and holds planned payloads")
    check(mc.extract(next(e for e in mc.entries if e.name == "packed.bac"))
          == b"\xAB" * 0x100 + b"XYZW" * 1024, "CRILAYLA survives the merge")

    print()
    print("ALL PYTHON REFERENCE TESTS PASSED" if ok
          else "PYTHON REFERENCE TESTS FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
