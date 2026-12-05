#!/usr/bin/env python3
"""Take a photo with the main camera: crude auto exposure, contrast AF, PNG out.

    camshot.py [out.png]

Needs v4l-utils and python-numpy. The pipeline is lyt808 -> csiphy1 -> csid0
-> vfe0 rdi0 at 2048x1152 RAW10, slowed to 30 fps for longer exposures.
No ISP: half-resolution debayer, grey-world white balance, gamma 2.2.
"""
import subprocess
import sys
import zlib
import struct
import numpy as np

W, H = 2048, 1152
FSIZE = W * H * 10 // 8
BLACK = 64
FLL_30FPS = 9696            # 240 fps table runs 1212 lines; 8x for 30 fps
EXP_MAX = FLL_30FPS - 48
GAIN_MAX = 15360            # analogue gain code, 16384 - 16384 / gain
TARGET = 0.18 * (1023 - BLACK)
SETTLE = 5                  # frames until a control change shows up


def sh(*cmd):
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout.strip()


def ent(name):
    return sh("media-ctl", "-d", "/dev/media0", "-e", name)


def setup():
    m = ["media-ctl", "-d", "/dev/media0"]
    subprocess.run(m + ["-r"], check=True)
    subprocess.run(m + ["-l", '"msm_csiphy1":1->"msm_csid0":0[1],"msm_csid0":1->"msm_vfe0_rdi0":0[1]'],
                   check=True)
    f = "SRGGB10_1X10/%dx%d field:none" % (W, H)
    pads = ['"lyt808 1-001a":0', '"msm_csiphy1":0', '"msm_csid0":0', '"msm_csid0":1',
            '"msm_vfe0_rdi0":0']
    subprocess.run(m + ["-V", ",".join("%s[fmt:%s]" % (p, f) for p in pads)], check=True)


class Cam:
    def __init__(self):
        setup()
        self.sensor = ent("lyt808 1-001a")
        self.lens = ent("ak7375 1-000c")
        self.ctl(vertical_blanking=FLL_30FPS - H)
        self.p = subprocess.Popen(
            ["v4l2-ctl", "-d", ent("msm_vfe0_video0"),
             "--set-fmt-video=width=%d,height=%d,pixelformat=pRAA" % (W, H),
             "--stream-mmap", "--stream-count=0", "--stream-to=-"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)

    def ctl(self, dev=None, **kv):
        sh("v4l2-ctl", "-d", dev or self.sensor,
           "-c", ",".join("%s=%d" % kv_ for kv_ in kv.items()))

    def frame(self, skip=0):
        for _ in range(skip + 1):
            b = self.p.stdout.read(FSIZE)
            if len(b) != FSIZE:
                sys.exit("stream ended")
        return np.frombuffer(b, np.uint8).reshape(H, W // 4, 5)

    def close(self):
        self.p.kill()


def green(raw):
    """Coarse green plane from the packed high bytes (8 MSBs of each pixel)."""
    hi = raw[:, :, :4].reshape(H, W).astype(np.float32) * 4 - BLACK
    return (hi[0::2, 1::2] + hi[1::2, 0::2]) / 2


def expose(cam):
    exp, gain = 1000, 0
    for _ in range(12):
        cam.ctl(exposure=exp, analogue_gain=gain)
        g = green(cam.frame(SETTLE))
        level = np.percentile(g, 50) * 0.5 + g.mean() * 0.5
        ratio = TARGET / max(level, 1)
        if 0.8 < ratio < 1.25:
            break
        total = exp * 16384 / (16384 - gain) * min(max(ratio, 0.125), 8)
        exp = int(min(max(total, 8), EXP_MAX))
        again = max(total / exp, 1)
        gain = int(min(16384 - 16384 / again, GAIN_MAX))
    print("exposure %d lines (%.1f ms), gain %.1fx" %
          (exp, exp / FLL_30FPS * 33.3, 16384 / (16384 - gain)))


def sharpness(raw):
    g = green(raw)[H // 8:3 * H // 8, W // 8:3 * W // 8]   # centre
    lap = g[1:-1, 1:-1] * 4 - g[:-2, 1:-1] - g[2:, 1:-1] - g[1:-1, :-2] - g[1:-1, 2:]
    return float(lap.var())


def focus(cam):
    def at(pos):
        cam.ctl(cam.lens, focus_absolute=pos)
        return sharpness(cam.frame(SETTLE))

    best = max(range(0, 4096, 256), key=at)
    best = max(range(max(best - 256, 0), min(best + 257, 4096), 64), key=at)
    cam.ctl(cam.lens, focus_absolute=best)
    print("focus %d" % best)


def png(path, rgb):
    h, w, _ = rgb.shape
    raw = b"".join(b"\0" + rgb[y].tobytes() for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">2I5B", w, h, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def develop(raw):
    r5 = raw.astype(np.uint16)
    px = np.empty((H, W // 4, 4), np.uint16)
    for k in range(4):
        px[:, :, k] = (r5[:, :, k] << 2) | ((r5[:, :, 4] >> (2 * k)) & 3)
    img = px.reshape(H, W).astype(np.float32) - BLACK
    rgb = np.stack([img[0::2, 0::2], (img[0::2, 1::2] + img[1::2, 0::2]) / 2, img[1::2, 1::2]], -1)
    rgb = np.clip(rgb, 0, None)
    m = rgb.reshape(-1, 3).mean(0)
    # clip at green's saturation so blown highlights stay white, not pink
    sat = 1023 - BLACK
    rgb = np.minimum(rgb * (m[1] / np.maximum(m, 1e-3)), sat)
    rgb = np.clip(rgb / min(max(np.percentile(rgb, 99.5), 1), sat), 0, 1) ** (1 / 2.2)
    rgb = np.rot90(rgb, -1)    # sensor is mounted rotated by 90 degrees
    return np.ascontiguousarray((rgb * 255).astype(np.uint8))


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "shot.png"
    cam = Cam()
    try:
        cam.frame(SETTLE)
        expose(cam)
        focus(cam)
        expose(cam)
        raw = cam.frame(SETTLE)
    finally:
        cam.close()
    png(out, develop(raw))
    print(out)


if __name__ == "__main__":
    main()
