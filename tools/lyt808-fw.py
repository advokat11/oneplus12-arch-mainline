#!/usr/bin/env python3
"""Build the lyt808 driver's register files from your own phone's CamX sensor modules.

    lyt808-fw.py /odm/lib64/camera /usr/lib/firmware/updates

Writes lyt808.bin (main), imx581.bin (ultra-wide), imx615.bin (front) and
ov64b40.bin (tele). The tables are Sony/OmniVision/OnePlus data: they are read from the odm partition of the
phone they run on and never go into this repository.

Output: b"SONYCAM\\2", u16 init count, u16 mode count, u16 width, u16 height,
u32 frame length lines, u32 line time in ps, then (u16 addr, u8 value,
u8 delay_ms) per write, little endian.
"""
import os
import struct
import sys

# out name: (CamX module, (width, height, line length) of the mode we run)
# line length is in the sensor's own units (OmniVision HTS is not in pixels)
SENSORS = {
    "lyt808": ("sunny_lyt808", (2048, 1152, 5488)),  # 4x4 binned 16:9, 240 fps
    "imx581": ("qtech_imx581", (1920, 1080, 5376)),  # 4x4 binned 16:9, 240 fps
    # 2x2 binned 16:9, 120 fps. The Fab2 table adds 0x574b/0x5765; without
    # them this phone's IMX615 reads out nothing but black level.
    "imx615": ("qtech_imx615_Fab2", (1920, 1080, 3768)),
    "ov64b40": ("sunny_ov64b40_tele", (1920, 1080, 336)),  # binned 16:9, 240 fps
}

# output width, height, line length, frame length registers (16 bit each)
GEOMETRY = {"sony": (0x034c, 0x034e, 0x0342, 0x0340), "ov": (0x3808, 0x380a, 0x380c, 0x380e)}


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
    rec = lambda o: is_rec(vs, o) and struct.unpack_from("<I", vs, o + 8)[0] in sym
    out, o = [], 0
    while o < len(vs) - 40:
        if not rec(o):
            o += 1  # records are not aligned
            continue
        regs = []
        while rec(o):
            w = struct.unpack_from("<10I", vs, o)
            v, sz = sym[w[2]]
            val = struct.unpack_from("<I", vs, v)[0]
            n = w[4]  # data width: split wide writes into big-endian bytes
            for k in range(n):
                regs.append((w[0] + k, val >> 8 * (n - 1 - k) & 0xff, min(w[8], 255) if k == n - 1 else 0))
            o += 40
        out.append(regs)
    return out


def frame_rate(vs, llp, fll):
    """Resolution record: u32 llp, fll, 2 more, u32 output pixel clock, binning, f64 fps."""
    key = struct.pack("<2I", llp, fll)
    o = vs.find(key)
    while o >= 0:
        fps = struct.unpack_from("<d", vs, o + 0x1c)[0]
        if 1 < fps < 1000:
            return fps
        o = vs.find(key, o + 1)
    sys.exit("no resolution record for line length %d, %d lines" % (llp, fll))


def build(module, mode_key, out):
    vs, sym = load(module)
    arrs = arrays(vs, sym)
    init = max(arrs, key=len)
    # software reset: give the sensor a moment before the next write
    init = [(a, v, max(d, 5) if a == 0x0103 else d) for a, v, d in init]
    geo = GEOMETRY["ov" if out.endswith("ov64b40.bin") else "sony"]
    assert geo[0] != 0x034c or (0x0136, 0x13, 0) in init, "init table should set EXCK 19.2 MHz"

    def regs(a):
        r = {x: v for x, v, _ in a}
        g = lambda x: r.get(x, 0) << 8 | r.get(x + 1, 0)
        return tuple(g(x) for x in geo)

    modes = [a for a in arrs if regs(a)[:3] == mode_key]
    if len({tuple(m) for m in modes}) != 1:
        sys.exit("%s: expected one %dx%d mode, found %d" % (module, *mode_key[:2], len(modes)))
    mode = modes[0]
    w, h, llp, fll = regs(mode)
    line_ps = round(1e12 / (frame_rate(vs, llp, fll) * fll))

    blob = b"SONYCAM\2" + struct.pack("<4H2I", len(init), len(mode), w, h, fll, line_ps)
    for a, v, d in init + mode:
        blob += struct.pack("<HBB", a, v, d)
    open(out, "wb").write(blob)
    print("%s: %dx%d, %d lines of %.3f us, %d init + %d mode writes"
          % (out, w, h, fll, line_ps / 1e6, len(init), len(mode)))


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    src, dst = sys.argv[1:]
    for name, (module, mode) in SENSORS.items():
        build(os.path.join(src, "com.qti.sensormodule.%s.bin" % module), mode,
              os.path.join(dst, name + ".bin"))


if __name__ == "__main__":
    main()
