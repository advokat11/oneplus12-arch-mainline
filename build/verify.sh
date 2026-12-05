#!/bin/sh
# Verify slot-B images before anything touches the phone.
TOP=${TOP:-$(cd "$(dirname "$0")" && pwd)}
cd "$TOP/out" || exit 1
U="python3 $TOP/aosp-mkbootimg/unpack_bootimg.py"
fail=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; fail=1; }

rm -rf /tmp/v && mkdir -p /tmp/v
$U --boot_img vendor_boot.img --out /tmp/v/vb > /tmp/v/vb.txt
$U --boot_img boot.img --out /tmp/v/b > /tmp/v/b.txt
$U --boot_img init_boot.img --out /tmp/v/ib > /tmp/v/ib.txt

cmp -s /tmp/v/vb/dtb sm8650-oneplus-waffle.dtb && ok "vendor_boot DTB == waffle DTB" || bad "vendor_boot DTB mismatch"
cmp -s /tmp/v/vb/vendor_ramdisk00 initramfs.cpio.gz && ok "vendor ramdisk == initramfs" || bad "vendor ramdisk mismatch"
cmp -s /tmp/v/ib/ramdisk initramfs.cpio.gz && ok "init_boot ramdisk == initramfs" || bad "init_boot ramdisk mismatch"
cmp -s /tmp/v/b/kernel $TOP/linux/arch/arm64/boot/Image && ok "boot kernel == Image" || bad "boot kernel mismatch"
grep -q "clk_ignore_unused pd_ignore_unused" /tmp/v/vb.txt && ok "vendor cmdline has *_ignore_unused" || bad "vendor cmdline"
grep -q "header version: 4" /tmp/v/vb.txt && grep -q "page size: 0x00001000" /tmp/v/vb.txt && ok "vendor_boot v4 / 4096" || bad "vendor_boot header"
grep -q "os version: 17.0.0" /tmp/v/b.txt && grep -q "os patch level: 2026-11" /tmp/v/b.txt && ok "boot os_version/patch match stock" || bad "boot os_version"

zcat initramfs.cpio.gz | cpio -it --quiet 2>/dev/null | sort > /tmp/v/list
grep -qx "init" /tmp/v/list && grep -qx "bin/busybox" /tmp/v/list && ok "initramfs has /init and /bin/busybox" || bad "initramfs content"
zcat initramfs.cpio.gz | cpio -i --to-stdout --quiet init 2>/dev/null | grep -q $'\r' && bad "init has CRLF" || ok "init has LF endings"

file $TOP/linux/arch/arm64/boot/Image | grep -q "ARM64" && ok "Image is arm64" || bad "Image type"

python3 $TOP/mkdtboimg.py dump dtbo.img | grep -q "dt_entry_count = 1" && ok "dtbo has 1 entry" || bad "dtbo entries"

# partition sizes from the stock dumps
for p in boot vendor_boot init_boot dtbo; do
	lim=$(stat -c %s $TOP/${p}_a.img); sz=$(stat -c %s $p.img)
	[ "$sz" -le "$lim" ] && ok "$p.img $sz <= partition $lim" || bad "$p.img too big ($sz > $lim)"
done

dtc -I dtb -O dts -q sm8650-oneplus-waffle.dtb -o $TOP/waffle.dts
python3 $TOP/checkdtb.py | sed 's/^/  dtb: /'
python3 $TOP/checkdtb.py >/dev/null || fail=1
for r in l11b_1p2 l12b_1p8 l13b_3p0; do
	awk "/regulator-name = \"vreg_$r\"/,/};/" $TOP/waffle.dts | grep -q "regulator-always-on" && ok "vreg_$r always-on" || bad "vreg_$r not always-on"
done
awk '/regulator-name = "vreg_l13b_3p0"/,/};/' $TOP/waffle.dts | grep -q "regulator-min-microvolt = <0x30d400>" && ok "L13B = 3.2 V" || bad "L13B voltage"
grep -q 'oplus,hw-id = <0x08 0x09 0x10 0x18 0x19 0x20 0x21 0x28>' $TOP/waffle.dts && ok "DTB oplus,hw-id" || bad "DTB oplus,hw-id"

echo; [ $fail = 0 ] && echo "ALL CHECKS PASSED" || echo "SOME CHECKS FAILED"
exit $fail
