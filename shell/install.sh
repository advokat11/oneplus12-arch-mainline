#!/bin/bash
# Build and install glass-shell on the phone. Run as the desktop user (needs sudo).
set -euo pipefail
cd "$(dirname "$0")"

sudo pacman -S --needed --noconfirm hyprland gtk4 gtk4-layer-shell rust pkgconf gcc \
	inter-font papirus-icon-theme foot brightnessctl mesa seatd polkit \n	gnome-calls chatty
cargo build --release
sudo install -m755 target/release/glass-shell /usr/local/bin/glass-shell
sudo install -Dm644 cpufreq.conf /etc/tmpfiles.d/cpufreq.conf
sudo systemd-tmpfiles --create /etc/tmpfiles.d/cpufreq.conf
sudo install -Dm644 logind-power-key.conf /etc/systemd/logind.conf.d/power-key.conf
sudo systemctl kill -s HUP systemd-logind   # logind rereads its config on SIGHUP
sudo install -Dm644 power.rules /etc/polkit-1/rules.d/49-glass-power.rules
sudo install -Dm644 backlight.rules /etc/udev/rules.d/90-glass-backlight.rules
sudo udevadm control --reload && sudo udevadm trigger -s backlight -c add
sudo install -Dm644 glass-settings.desktop /usr/local/share/applications/glass-settings.desktop

install -Dm644 hyprland.lua ~/.config/hypr/hyprland.lua
mkdir -p ~/.config/gtk-4.0
printf '[Settings]\ngtk-icon-theme-name=Papirus-Dark\ngtk-application-prefer-dark-theme=true\ngtk-font-name=Inter 11\n' \
	> ~/.config/gtk-4.0/settings.ini
# with a session bus GTK reads gsettings instead of settings.ini
if [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
	gsettings set org.gnome.desktop.interface icon-theme Papirus-Dark
	gsettings set org.gnome.desktop.interface font-name 'Inter 11'
	gsettings set org.gnome.desktop.interface color-scheme prefer-dark
fi

# seatd lets Hyprland take the display from an SSH login too
sudo systemctl enable --now seatd
sudo gpasswd -a "$USER" seat
sudo loginctl enable-linger "$USER"
echo "done. start with: LIBSEAT_BACKEND=seatd setsid start-hyprland >/tmp/hypr.log 2>&1 &"
