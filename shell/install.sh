#!/bin/bash
# Build and install glass-shell on the phone. Run as the desktop user (needs sudo).
set -euo pipefail
cd "$(dirname "$0")"

sudo pacman -S --needed --noconfirm hyprland gtk4 gtk4-layer-shell rust pkgconf gcc \
	inter-font papirus-icon-theme foot brightnessctl mesa seatd
cargo build --release
sudo install -m755 target/release/glass-shell /usr/local/bin/glass-shell

install -Dm644 hyprland.lua ~/.config/hypr/hyprland.lua
mkdir -p ~/.config/gtk-4.0
printf '[Settings]\ngtk-icon-theme-name=Papirus-Dark\ngtk-application-prefer-dark-theme=true\ngtk-font-name=Inter 11\n' \
	> ~/.config/gtk-4.0/settings.ini

# seatd lets Hyprland take the display from an SSH login too
sudo systemctl enable --now seatd
sudo gpasswd -a "$USER" seat
sudo loginctl enable-linger "$USER"
echo "done. start with: LIBSEAT_BACKEND=seatd setsid start-hyprland >/tmp/hypr.log 2>&1 &"
