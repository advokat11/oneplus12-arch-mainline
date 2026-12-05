"""Sanity checks for the generated waffle DTB (decompiled to waffle.dts)."""
import os
import re, sys

live = open(os.path.join(os.environ.get("TOP", "."), "live.dts")).read()
w = open(os.path.join(os.environ.get("TOP", "."), "waffle.dts")).read()


def resmem(s):
    i = s.find("reserved-memory {")
    depth = 0
    for k in range(i, len(s)):
        if s[k] == "{":
            depth += 1
        elif s[k] == "}":
            depth -= 1
            if depth == 0:
                break
    blk = s[i:k]
    out = []
    for m in re.finditer(r"reg = <0x0*([0-9a-f]+) 0x([0-9a-f]+) 0x0*([0-9a-f]+) 0x([0-9a-f]+)>", blk):
        a = (int(m.group(1), 16) << 32) | int(m.group(2), 16)
        n = (int(m.group(3), 16) << 32) | int(m.group(4), 16)
        out.append((a, a + n))
    return sorted(out)


L, W = resmem(live), resmem(w)


def covered(r):
    a, b = r
    progress = True
    while progress and a < b:
        progress = False
        for x, y in W:
            if x <= a < y:
                a, progress = y, True
    return a >= b


bad = [r for r in L if not covered(r)]
for a, b in bad:
    print("NOT COVERED: %#x-%#x" % (a, b))

fb = re.search(r"framebuffer@d5100000 \{(.*?)\};", w, re.S).group(1)
checks = {
    "no uncovered firmware carveouts": not bad,
    "fb width 1440": "width = <0x5a0>" in fb,
    "fb height 3168": "height = <0xc60>" in fb,
    "fb stride 5760": "stride = <0x1680>" in fb,
    "fb enabled": 'status = "okay"' in fb,
    "mdss disabled": re.search(r'display-subsystem@ae00000 \{.*?status = "disabled";', w, re.S) is not None,
    "model OnePlus 12": 'model = "OnePlus 12"' in w,
    "msm-id matches phone": "qcom,msm-id = <0x22d 0x20000 0x241 0x20000>" in w,
    "board-id matches phone": "qcom,board-id = <0x08 0x00>" in w,
    "gunyah rm id matches phone": "resource-manager-rpc@d4eb34ace45e5607" in w,
    "no Pad 2 panel/touch nodes": not re.search(r"nt36532|ktz8866|aw88261", w),
}
for k, v in checks.items():
    print(("PASS " if v else "FAIL ") + k)
sys.exit(0 if all(checks.values()) else 1)
