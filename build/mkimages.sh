#!/bin/sh
# Build slot-B images for OnePlus 12 mainline stage 1.
set -eu
TOP=${TOP:-$(cd "$(dirname "$0")" && pwd)}
cd "$TOP"
K=linux
OUT=out
rm -rf "$OUT" rootfs-initrd && mkdir -p "$OUT" rootfs-initrd/bin

# DTB
(cd $K/arch/arm64/boot/dts/qcom && python3 $TOP/mkwaffle.py sm8650-oneplus-caihong.dts sm8650-oneplus-waffle.dts)
make -s -C $K ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- qcom/sm8650-oneplus-waffle.dtb
cp $K/arch/arm64/boot/dts/qcom/sm8650-oneplus-waffle.dtb "$OUT/"

# initramfs
cp busybox rootfs-initrd/bin/busybox
cp rebootarg rootfs-initrd/bin/rebootarg
sed 's/\r$//' init > rootfs-initrd/init
chmod 755 rootfs-initrd/init rootfs-initrd/bin/busybox
(cd rootfs-initrd && find . | cpio -o -H newc -R 0:0 --quiet | gzip -9) > "$OUT/initramfs.cpio.gz"

CMDLINE="console=tty0 loglevel=7 kernel.panic=10 clk_ignore_unused pd_ignore_unused rdinit=/init"
OSV="--os_version 17.0.0 --os_patch_level 2026-11"

python3 $TOP/aosp-mkbootimg/mkbootimg.py --header_version 4 $OSV --kernel $K/arch/arm64/boot/Image --cmdline "" -o "$OUT/boot.img"
python3 $TOP/aosp-mkbootimg/mkbootimg.py --header_version 4 $OSV --ramdisk "$OUT/initramfs.cpio.gz" -o "$OUT/init_boot.img"
python3 $TOP/aosp-mkbootimg/mkbootimg.py --header_version 4 --pagesize 4096 --base 0x0 --kernel_offset 0x8000 \
	--ramdisk_offset 0x1000000 --tags_offset 0x100 --dtb_offset 0x1f00000 \
	--dtb "$OUT/sm8650-oneplus-waffle.dtb" --vendor_ramdisk "$OUT/initramfs.cpio.gz" \
	--vendor_cmdline "$CMDLINE" --vendor_boot "$OUT/vendor_boot.img"

dtc -q -O dtb -@ -o "$OUT/dtbo.dtb" dummy-dtbo.dtso
python3 mkdtboimg.py create "$OUT/dtbo.img" --page_size=4096 "$OUT/dtbo.dtb"

cp vbmeta_a.img "$OUT/vbmeta_stock.img"
(cd "$OUT" && sha256sum *.img > SHA256SUMS && ls -la)
