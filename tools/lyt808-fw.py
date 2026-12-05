#!/usr/bin/env python3
"""Build the lyt808 driver's register file from your own phone's CamX sensor module.

    lyt808-fw.py /odm/lib64/camera/com.qti.sensormodule.sunny_lyt808.bin \
        /usr/lib/firmware/updates/lyt808.bin

The tables are Sony/OnePlus data: they are read from the odm partition of the
phone they run on and never go into this repository.

Output: b"LYT808\\0\\1", u16 init count, u16 mode count, then
(u16 addr, u8 value, u8 delay_ms) per write, little endian.
"""
import struct
import sys

MODE = (2048, 1152, 0x1570)  # width, height, line length: 4x4 binned 16:9


def load(path):
    """CamX Parameter Parser V5: returns the value section and symbol table."""
    d = open(path, "rb").read()
    voff, vsize = struct.unpack_from("<2I", d, 0xd0)
    vs = d[voff:voff + vsize]
    for k in range(0x90, 0xd0, 4):  # (type, offset, size); type 3 = symbols
        t, off, size = struct.unpack_from("<3I", d, k)
        if t == 3 and 0 < off < voff and off + size <= voff:
            break
    else:
        sys.exit("no symbol table: not a V5 sensor module?")
    sym = {}
    for o in range(off, off + size - 15, 16):
        sid, v, sz, _ = struct.unpack_from("<4I", d, o)
        sym[sid] = (v, sz)
    return vs, sym


def is_rec(vs, o):
    """40-byte register record: addr, 1, data sym, addr/data width, delay."""
    if o + 40 > len(vs):
        return False
    w = struct.unpack_from("<10I", vs, o)
    return (w[0] < 0x10000 and w[1] == 1 and w[3] in (1, 2) and w[4] in (1, 2, 4)
            and w[6] == 1 and w[2] < w[7] < w[2] + 4)


def arrays(vs, sym):
    out, o = [], 0
    while o < len(vs) - 40:
        if not is_rec(vs, o):
            o += 1  # records are not aligned
            continue
        regs = []
        while is_rec(vs, o):
            w = struct.unpack_from("<10I", vs, o)
            if w[4] != 1:
                sys.exit("only 8-bit register writes are handled")
            v, sz = sym[w[2]]
            regs.append((w[0], struct.unpack_from("<I", vs, v)[0] & 0xff, min(w[8], 255)))
            o += 40
        out.append(regs)
    return out


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    arrs = arrays(*load(sys.argv[1]))
    init = max(arrs, key=len)
    assert init[0][:2] == (0x0136, 0x13), "init table should start with EXCK 19.2 MHz"

    def key(regs):
        r = {a: v for a, v, _ in regs}
        g = lambda a: r.get(a, 0) << 8 | r.get(a + 1, 0)
        return g(0x034c), g(0x034e), g(0x0342)

    modes = [a for a in arrs if key(a) == MODE]
    if len(modes) != 1:
        sys.exit("expected one %dx%d mode, found %d" % (MODE[0], MODE[1], len(modes)))
    mode = modes[0]

    blob = b"LYT808\0\1" + struct.pack("<2H", len(init), len(mode))
    for a, v, d in init + mode:
        blob += struct.pack("<HBB", a, v, d)
    open(sys.argv[2], "wb").write(blob)
    print("%s: %d init + %d mode writes" % (sys.argv[2], len(init), len(mode)))


if __name__ == "__main__":
    main()
