#!/bin/bash
# Inside chroot: keep device firmware in /usr/lib/firmware/updates (searched
# first by the kernel) and restore linux-firmware-qcom's own files.
set -e
cd /usr/lib/firmware
mkdir -p updates/qcom/sm8650 updates/qcom/vpu
shopt -s nullglob
for f in qcom/sm8650/adsp* qcom/sm8650/cdsp*; do mv -f "$f" updates/qcom/sm8650/; done
for f in gen70900_aqe.fw gen70900_sqe.fw gen70900_zap.mbn gmu_gen70900.bin; do
	[ -e "qcom/$f" ] && mv -f "qcom/$f" updates/qcom/
done
[ -e qcom/vpu/vpu33_p4.mbn ] && mv -f qcom/vpu/vpu33_p4.mbn updates/qcom/vpu/
pacman -S --noconfirm linux-firmware-qcom >/dev/null 2>&1
pacman -Qkk linux-firmware-qcom 2>&1 | tail -1
echo "updates/qcom: $(ls updates/qcom | tr '\n' ' ')"
echo "updates/qcom/sm8650 files: $(ls updates/qcom/sm8650 | wc -l)"
sync
