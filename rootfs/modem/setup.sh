#!/bin/sh
# Modem userspace for the OnePlus 12 (run on the phone as root, once).
# Firmware comes from this phone's own modem_a partition and stays on it.
set -eu
FW=/usr/lib/firmware/updates/qcom/sm8650
mkdir -p "$FW" /mnt/modem
mount -o ro /dev/disk/by-partlabel/modem_a /mnt/modem
cp -r /mnt/modem/image/modem.* /mnt/modem/image/modem_dtb.* /mnt/modem/image/ipa_fws.* \
	/mnt/modem/image/modem_pr /mnt/modem/image/modem_oem /mnt/modem/image/modemr.jsn "$FW/"
umount /mnt/modem

pacman -S --needed --noconfirm modemmanager libqmi libqrtr-glib meson ninja git
mkdir -p /root/src && cd /root/src
for r in qrtr rmtfs tqftpserv; do
	[ -d $r ] || git clone -q https://github.com/linux-msm/$r
	(cd $r && meson setup build -Dprefix=/usr >/dev/null && ninja -C build install)
done

here=$(dirname "$(readlink -f "$0")")
install -m755 "$here/sim-primary.sh" /usr/local/bin/sim-primary
install -m644 "$here/sim-primary.service" /etc/systemd/system/
# ModemManager creates rmnet links over netlink; the type does not autoload
echo rmnet > /etc/modules-load.d/rmnet.conf
# rmtfs.service runs "rmtfs -r -P -s": the modem's EFS partitions are read only
systemctl enable rmtfs tqftpserv sim-primary ModemManager
