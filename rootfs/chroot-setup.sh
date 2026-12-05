#!/bin/bash
# Runs INSIDE the Arch chroot (on the phone, from Android root).
set -euo pipefail
export LANG=C.UTF-8
PUBKEY="$1"

rm -f /etc/resolv.conf; echo "nameserver 1.1.1.1" > /etc/resolv.conf
sed -i 's/^#\?\s*DisableSandbox.*//' /etc/pacman.conf
# Android kernel lacks Landlock for pacman's download sandbox
grep -q '^DisableSandbox' /etc/pacman.conf || sed -i '/^\[options\]/a DisableSandbox' /etc/pacman.conf

cat > /etc/pacman.d/mirrorlist <<'EOF'
Server = http://de3.mirror.archlinuxarm.org/$arch/$repo
Server = http://dk.mirror.archlinuxarm.org/$arch/$repo
EOF
pacman-key --init
pacman-key --populate archlinuxarm
# the stock image ships its own kernel; we boot ours from boot_b
pacman -Rns --noconfirm linux-aarch64 linux-aarch64-headers 2>/dev/null || pacman -Rdd --noconfirm linux-aarch64 || true
pacman -Syu --noconfirm
pacman -S --noconfirm --needed openssh sudo iwd usbutils pciutils less nano htop \
	linux-firmware-qcom linux-firmware-atheros

echo oneplus12 > /etc/hostname
ln -sf /usr/share/zoneinfo/UTC /etc/localtime
sed -i 's/^#\(en_US.UTF-8\)/\1/; s/^#\(ru_RU.UTF-8\)/\1/' /etc/locale.gen
locale-gen
echo LANG=en_US.UTF-8 > /etc/locale.conf

# stock image has user alarm/alarm and root/root: remove the known passwords
userdel -r alarm 2>/dev/null || true
id user >/dev/null 2>&1 || useradd -m -G wheel,video,input,audio -s /bin/bash user
# '*' = no valid password (password login impossible) but not "locked",
# so SSH key login still works. Set real passwords with: passwd
usermod -p '*' root
usermod -p '*' user
echo '%wheel ALL=(ALL:ALL) NOPASSWD: ALL' > /etc/sudoers.d/10-wheel
chmod 440 /etc/sudoers.d/10-wheel
for h in /root /home/user; do
	install -d -m700 $h/.ssh
	echo "$PUBKEY" > $h/.ssh/authorized_keys
	chmod 600 $h/.ssh/authorized_keys
done
chown -R user:user /home/user/.ssh
sed -i 's/^#\?PasswordAuthentication.*/PasswordAuthentication no/; s/^#\?PermitRootLogin.*/PermitRootLogin prohibit-password/' /etc/ssh/sshd_config

echo "LABEL=archroot / ext4 rw,relatime 0 1" > /etc/fstab

# USB networking: same NCM gadget the initramfs used, served by networkd
install -Dm755 /dev/stdin /usr/local/bin/usb-gadget <<'EOF'
#!/bin/sh
G=/sys/kernel/config/usb_gadget/g1
[ -e $G/UDC ] && [ -n "$(cat $G/UDC)" ] && exit 0
modprobe libcomposite 2>/dev/null
mountpoint -q /sys/kernel/config || mount -t configfs configfs /sys/kernel/config
for i in $(seq 60); do udc=$(ls /sys/class/udc 2>/dev/null | head -n1); [ -n "$udc" ] && break; sleep 1; done
[ -n "$udc" ] || exit 1
mkdir -p $G/strings/0x409 $G/configs/c.1/strings/0x409 $G/functions/ncm.usb0
echo 0x1d6b > $G/idVendor; echo 0x0104 > $G/idProduct; echo 0x0100 > $G/bcdDevice
echo 0x0200 > $G/bcdUSB; echo 0xEF > $G/bDeviceClass; echo 0x02 > $G/bDeviceSubClass; echo 0x01 > $G/bDeviceProtocol
echo OnePlus > $G/strings/0x409/manufacturer; echo "OnePlus 12 Arch" > $G/strings/0x409/product
echo waffle > $G/strings/0x409/serialnumber; echo NCM > $G/configs/c.1/strings/0x409/configuration
# fixed MACs: networkd persists DHCP leases, a new random host MAC every
# boot would exhaust the pool
echo 02:4f:50:31:32:01 > $G/functions/ncm.usb0/host_addr; echo 02:4f:50:31:32:02 > $G/functions/ncm.usb0/dev_addr
[ -e $G/configs/c.1/ncm.usb0 ] || ln -s $G/functions/ncm.usb0 $G/configs/c.1/
echo "$udc" > $G/UDC
EOF
# ADSP/CDSP firmware lives on the rootfs, so the built-in remoteproc driver
# fails at boot; start them once / is mounted. ADSP takes over USB role
# handling when it comes up, so do it before the gadget.
cat > /etc/systemd/system/remoteproc-start.service <<'EOF'
[Unit]
Description=Start Qualcomm remote processors (firmware lives on rootfs)
After=local-fs.target
Before=usb-gadget.service systemd-networkd.service
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c "for r in /sys/class/remoteproc/remoteproc*; do [ \"$(cat $r/state)\" = offline ] && echo start > $r/state; done; true"
ExecStartPost=/bin/sleep 4
[Install]
WantedBy=multi-user.target
EOF
cat > /etc/systemd/system/usb-gadget.service <<'EOF'
[Unit]
Description=USB NCM gadget
Before=systemd-networkd.service
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/bin/usb-gadget
[Install]
WantedBy=multi-user.target
EOF
cat > /etc/systemd/network/10-usb0.network <<'EOF'
[Match]
Name=usb0
[Network]
Address=172.16.42.1/24
DHCPServer=yes
ConfigureWithoutCarrier=yes
IgnoreCarrierLoss=yes
[DHCPServer]
PoolOffset=2
PoolSize=8
EmitDNS=no
EmitRouter=no
EOF
cat > /etc/systemd/network/20-wlan.network <<'EOF'
[Match]
Name=wlan0
[Network]
DHCP=yes
IgnoreCarrierLoss=3s
[DHCPv4]
RouteMetric=600
EOF
systemctl enable remoteproc-start.service usb-gadget.service systemd-networkd.service sshd.service
systemctl enable systemd-resolved.service iwd.service 2>/dev/null || true
ln -sf /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf
echo "SETUP_DONE"
