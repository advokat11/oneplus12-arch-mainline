# Arch Linux ARM on the OnePlus 12 (waffle, SM8650) — mainline kernel

Native Arch Linux ARM on the OnePlus 12 (PJD110 / CPH2581, codename `waffle`,
Snapdragon 8 Gen 3 "pineapple") with a mainline Linux 7.3-rc7 kernel. No
Halium, no Android userspace. Android stays on slot A, Linux lives on slot B
and boots through the stock ABL (GKI boot image v4 chain).

Goal: an Omarchy-like Hyprland desktop on the phone.

## Status

| Hardware | State |
|---|---|
| Boot via stock ABL, slot B | works |
| UFS storage, rootfs on a partition carved from userdata | works |
| USB networking (NCM gadget, `172.16.42.1`, DHCP to the PC) + SSH | works |
| ADSP / CDSP remoteprocs | works (started from rootfs by a systemd unit) |
| Battery / charger reporting (pmic-glink battmgr) | works |
| Wi-Fi (WCN7850, ath12k, iwd) | works (default Qualcomm MAC, no regdb yet) |
| Display (msm DRM, DSC command mode panel through Pixelworks Iris 7 in analog bypass) | works, 1440x3168 @ 120 Hz |
| GPU (Adreno 750) | works (mesa freedreno, Hyprland renders on it) |
| Touch (Synaptics S3910, SPI) | works (new `synaptics_tcm_spi` driver, TouchComm v1) |
| Compositor (`compositor/`, Rust on Smithay, draws the shell itself) | early: home screen, status bar, dock, app launch, shade at ~116 fps |
| Camera app (`apps/camera/`, glass-camera, Wayland client) | live preview of all four cameras, AE, grey-world WB, contrast AF, PNG shots |
| Old phone shell (`shell/`, Rust + GTK4 on Hyprland 0.57) | works (cover, home, dock, control center, switcher, power menu, settings), being replaced |
| Bluetooth (WCN7850 UART) | not yet (no reply from the chip) |
| Main camera (Sony LYT-808, C-PHY 3 trios on CSIPHY1) | photos: 2048x1152 RAW10, exposure/gain controls, AK7316 focus, `tools/camshot.py` (no ISP, no OIS yet) |
| Ultra-wide camera (Sony IMX581, C-PHY 3 trios on CSIPHY2) | raw frames 1920x1080, in glass-camera |
| Front camera (Sony IMX615, D-PHY 4 lanes on CSIPHY4, QUP I2C9) | raw frames 1920x1080, in glass-camera (mirrored preview) |
| Tele camera (OmniVision OV64B40, C-PHY 3 trios on CSIPHY0) | raw frames 1920x1080, in glass-camera (no focus motor yet) |
| Modem (MPSS remoteproc, QRTR, IPA v5.5) | registers on LTE through ModemManager (SIM slot 1); mobile data: no downlink yet; calls, SMS not tried |
| Audio, keys (gpio-keys EPERM), sensors | not yet |

## Layout

```
kernel/   patches against v7.3-rc7 (git format-patch) and waffle_defconfig
            0001-caihong-dt  OnePlus Pad 2 (caihong) DT from the pmOS port
            0002-sm8650-soc  SM8650 SoC patches from the same port (panel patches skipped)
            0003-waffle      OnePlus 12 DT (generated) + panel-oneplus-waffle driver
            0004-touch       synaptics_tcm_spi driver + S3910 node on SPI4
            0005-camera-lyt808  lyt808 driver: LYT-808, IMX581, IMX615, OV64B40 (plain diff, git apply)
            0006-camss-cphy-sm8650  C-PHY for the SM8650 CSIPHY/CSID, CAMNOC NRT clock (plain diff, git apply)
build/    mkwaffle.py   generates sm8650-oneplus-waffle.dts from caihong
          mkpanel.py    turns the lmdpdg-generated driver into panel-oneplus-waffle.c
          mkimages.sh   builds boot / init_boot / vendor_boot / dtbo images
          verify.sh     sanity checks before flashing (checkdtb.py needs your own live.dts)
          init          initramfs: mounts LABEL=archroot and switch_roots to systemd;
                        falls back to a USB telnet shell (or with "debugshell" on the cmdline)
          rebootarg.c   tiny reboot(RESTART2, "bootloader") helper for the initramfs
          f2fs_shrink.c online F2FS_IOC_RESIZE_FS, used to shrink userdata
rootfs/   chroot-setup.sh  Arch setup (users, SSH keys, USB gadget, networkd, remoteprocs)
          enter-chroot.sh / fix-fw.sh  run from Android root while installing
          modem/  setup.sh (firmware, rmtfs, tqftpserv, ModemManager), sim-primary
compositor/ glass: phone compositor in Rust on Smithay (DRM/GBM/GLES, libinput touch, resvg shell)
apps/     camera/  glass-camera: the camera app, a plain Wayland client (smithay-client-toolkit)
shell/    glass-shell: older phone shell in Rust (GTK4 + gtk4-layer-shell), hyprland.lua, install.sh
tools/    flash-slot-b.ps1, back-to-android.ps1, tn.ps1 (one-shot telnet client)
          lyt808-fw.py  builds the cameras' register files from your own odm partition
          camshot.py    takes a photo: crude AE, contrast AF, PNG (numpy, v4l-utils)
```

Nothing here contains firmware or device dumps. Firmware (ADSP/CDSP, Adreno,
WCN7850 board data) has to come from your own phone's vendor/firmware
partitions; it goes to `/usr/lib/firmware/updates` on the rootfs.

## Building

Needs an aarch64 cross toolchain, `dtc`, AOSP `mkbootimg` (in `aosp-mkbootimg/`),
AOSP `mkdtboimg.py`, and a static busybox in the build directory.

```sh
git clone --depth 1 --branch v7.3-rc7 https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git
cd linux && git am ../kernel/000[1-4]*.patch && git apply ../kernel/000[5-6]*.patch && cp ../kernel/waffle_defconfig arch/arm64/configs/
make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- waffle_defconfig Image modules
cd .. && TOP=$PWD sh build/mkimages.sh
```

## Flashing (slot B only)

Back up your partitions first (modemst1/2, fsg, fsc, persist and the slot A
images at least). The bootloader must be unlocked.

```powershell
tools\flash-slot-b.ps1        # checks out\SHA256SUMS, refuses unless current slot is a
tools\back-to-android.ps1     # fastboot --set-active=a
```

From a running Arch system: `systemctl reboot --reboot-argument=bootloader`.

## Compositor

The system is meant to be modular: glass is only the compositor and shell,
every app is a separate Wayland client found through its `.desktop` file, and
hardware sits behind system services. [ARCHITECTURE.md](ARCHITECTURE.md) has
the rules, how to write an app for the launcher, and what still breaks them.

`compositor/` is glass, a phone compositor on Smithay that draws the shell
itself, so nothing goes through a toolkit. It opens `/dev/dri/card1` through
seatd, runs the panel's preferred mode (1440x3168 @ 120 Hz, scale 3), maps
every app maximized below the status bar, and draws the home screen, dock,
status bar and shade as SVG (resvg) once, then only moves textures on the GPU.

* Swipe down from the top edge: shade (follows the finger, flick to open/close).
* Tap an icon: start the app, or bring back its window.
* Swipe up from the bottom edge inside an app: home.
* An app that is not on screen gets the xdg_toplevel `suspended` state, so it
  can stop work nobody sees.
* Shade = control center: Wi-Fi, Bluetooth, airplane mode, settings, a
  brightness pill (drag it, relative like iOS) and the battery. The user needs
  the `rfkill` group for the radio toggles (`usermod -aG rfkill user`).

```sh
cargo build --release            # on the phone, in compositor/
# with Hyprland stopped, as root:
runuser -u user -- env XDG_RUNTIME_DIR=/run/user/1000 LIBSEAT_BACKEND=seatd \
  target/release/glass [app to start]
```

`GLASS_DEMO=1` opens and closes the shade every second and logs fps;
`GLASS_DUMP=dir` writes the home screen, bar and shade as PNG.

## Camera app

`apps/camera/` is glass-camera, an ordinary Wayland client like any
third-party app: live preview at 30 fps with auto exposure, grey-world white
balance and contrast AF. The button right of the shutter cycles main,
ultra-wide, tele and front; tap the picture to refocus; the shutter saves a
PNG to `~/Pictures`. It stops streaming while suspended (another app or the
home screen is shown). The user needs the `video` group and v4l-utils
(`media-ctl`, `v4l2-ctl`).

```sh
cargo build --release            # on the phone, in apps/camera/
install -m755 target/release/glass-camera /usr/local/bin/
install -m644 glass-camera.desktop /usr/local/share/applications/
```

## Phone shell

`shell/` is glass-shell, a small Rust phone shell for Hyprland in a translucent
"liquid glass" style: cover screen with clock, paged home screen and dock built
from the installed `.desktop` files, a home bar (short swipe up: home, long
swipe up: app switcher), a pull-down control center (Wi-Fi, Bluetooth, airplane
mode, rotation, brightness, battery) and a glass transparency slider from clear
to frosted. Blur is real: GTK 4.24 `backdrop-filter` hands Hyprland the blur
regions through ext-background-effect. The cover screen is not a lock: it has
no authentication.

Sheets (cover, control center, switcher, power menu, settings) are positioned
per frame from the GTK frame clock; the control center follows the finger
when the status bar is pulled down and closes with a flick up. The dock holds
GNOME Calls, Chatty, the shell's own settings page and foot; Calls and Chatty
have nothing to talk to until the modem is brought up. Brightness is written
to sysfs directly (`backlight.rules` gives the video group access).
Sheet animations reach only 15-35 fps here: GTK's `backdrop-filter` blurs the
sheet's backdrop on the CPU side of GTK's renderer every frame. That is why the
shell moves into the compositor (`compositor/`).

The power key belongs to Hyprland: a tap shows the cover screen, holding it
for 0.8 s opens the power menu (power off, reboot). `install.sh` makes logind
ignore the key (by default it powers off on a tap) and adds a polkit rule so
`wheel` members may power off and reboot: the Hyprland session started this
way is not an active logind seat session.

```sh
cd shell && ./install.sh          # on the phone, as your user
LIBSEAT_BACKEND=seatd setsid start-hyprland >/tmp/hypr.log 2>&1 &
glass-shell cover|home|control|switcher|power   # drive it from a shell or keybind
```

Hyprland 0.57 uses a Lua config (`hyprland.lua`) and Lua dispatchers
(`hyprctl dispatch 'hl.dsp.focus({ workspace = 1 })'`).

## Camera

The main camera is a Sony LYT-808 on CCI0 (0x1a) wired to CSIPHY1 as MIPI
C-PHY with 3 trios. Mainline CAMSS only did D-PHY; `0006` adds C-PHY for the
SM8650 CSIPHY (v2.2.0 sequence and per-rate tables from Qualcomm's GPL
camera-kernel) and sets the CSID PHY type. The sensor's register tables are
Sony/OnePlus data, so the driver loads them from firmware files (`lyt808.bin`,
`imx581.bin`, `imx615.bin`, `ov64b40.bin`: init table, one mode, its size and
line time),
which you build from your own phone's odm partition:

```sh
python3 tools/lyt808-fw.py /odm/lib64/camera /usr/lib/firmware/updates
media-ctl -l '"msm_csiphy1":1->"msm_csid0":0[1],"msm_csid0":1->"msm_vfe0_rdi0":0[1]'
F="SRGGB10_1X10/2048x1152 field:none"
media-ctl -V "\"lyt808 1-001a\":0[fmt:$F],\"msm_csiphy1\":0[fmt:$F],\"msm_csid0\":0[fmt:$F],\"msm_csid0\":1[fmt:$F],\"msm_vfe0_rdi0\":0[fmt:$F]"
v4l2-ctl -d /dev/video0 --set-fmt-video=width=2048,height=1152,pixelformat=pRAA     --stream-mmap --stream-count=4 --stream-to=frame.raw
```

The sensor's colour bar test pattern (`0x0601 = 2`) comes through bit exact,
Bayer order RGGB. The table runs 240 fps (1212 lines); `vertical_blanking`
stretches the frame for longer exposures, `exposure` is in lines (3.44 us),
`analogue_gain` is the Sony code (16384 - 16384 / gain, up to 16x) and
`digital_gain` is 8.8 fixed point. The AK7316 focus motor has the AK7375
register map and runs on the `ak7375` driver (`focus_absolute`, 0-4095); it
sits on L5M, which the stock DT runs at 3.0 V.

`tools/camshot.py out.png` sets the pipeline up at 30 fps, meters, sweeps
focus over the centre of the frame and writes a half resolution PNG with
grey-world white balance. No ISP, OIS (DW9828) or flash yet.

The ultra-wide IMX581 sits on CCI0 master 0 (0x1a) and CSIPHY2, also C-PHY
with 3 trios, and runs on the same driver (`sony,imx581`): 1920x1080 4x4
binned at 240 fps (1142 lines), analogue gain code 1024 - 1024 / gain. Its
vana rail L4M only has 16 mV steps above 2.6 V, so it runs at 2.896 V rather
than the stock 2.9 V: an off-grid voltage fails the whole PMIC M regulator
block, main camera included. The link frequencies come from the CamX
resolution records (output pixel clock), not from the PLL registers.

The front IMX615 is not on CCI but on QUP I2C9 (0x10, 1 MHz), D-PHY with 4
lanes on CSIPHY4 (lane map 0x3210), 1920x1080 2x2 binned at 120 fps (1302
lines of 6.4 us). Three things kept it dark:

* Its vdig rail L2N resets the whole phone the moment it is enabled at the
  1.104 V the other vdig rails run at; 1.096 V works.
* The IFE writes nothing to memory unless `CAM_CC_CAMNOC_AXI_NRT_CLK` runs.
  Mainline CAMSS only enables the RT CAMNOC clock; the rear cameras worked by
  accident because the CCI driver enables the NRT clock and keeps it for its
  1 s autosuspend. `0006` adds it as `camnoc_nrt_axi` for VFE0-2.
* The plain `qtech_imx615` table reads out nothing but black level (exactly
  64, no noise) on this phone; the `qtech_imx615_Fab2` table, which adds
  0x574b and 0x5765, gives pictures, so `lyt808-fw.py` uses that one.

The tele OV64B40 sits on CCI1 master 0 (0x10) and CSIPHY0, C-PHY with 3
trios at 1589.6 Msps, and runs on the same driver (`ovti,ov64b40`) with its
own registers: chip ID 0x300b (0x6442), VTS 0x380e, exposure 0x3500 in lines,
analogue gain 0x3508 (0x100 = 1x, up to 15.5x). Its 1920x1080 binned mode runs
240 fps (1428 lines). The colour bar test pattern (0x50c1 = 1) shows the
Bayer order is GBRG, so the subdev reports SGBRG10 and glass-camera starts
its RGGB quads one row down. Stock rails: vana L4N, vdig L1N (run at 1.096 V
like L2N), vio L3N, v_custom1 L5N 2.8 V; the focus motor and OIS (vaf L7N)
are not driven yet.

The second CCI and QUP I2C9 shift the I2C bus numbers: the subdevs are
`lyt808 0-001a` (ultra-wide), `1-001a` (main), `2-0010` (tele) and `4-0010`
(front).

## Modem

The MPSS remoteproc loads `modem.mdt` from the phone's own `modem_a`
partition (the Pad 2 DT we start from has it disabled). The modem talks QMI
over QRTR; `rmtfs` serves its EFS from modemst1/modemst2/fsg/fsc **read only**
(`rmtfs -r`), so nothing is ever written to the IMEI/calibration partitions,
and `tqftpserv` hands it the `modem_pr` MBN configs. ModemManager's qcom-soc
plugin also wants the IPA net port (`rmnet_ipa0`), hence `CONFIG_QCOM_IPA=m`,
`CONFIG_RMNET=m` and the `ipa` node with `ipa_fws.mdt`.

ModemManager drives only the modem's primary subscription and does not cope
with two powered cards (on enable it reads a "new" SIM and re-creates the
modem). `sim-primary 1` (before ModemManager, every boot, since rmtfs is read
only) powers the other slot off and puts the USIM of physical slot 1 into the
primary session; change the slot in `sim-primary.service`.

Mobile data does not work yet: the bearer connects (`qmapmux0.0`) and uplink
reaches the modem, but no downlink packet arrives on `rmnet_ipa0`. The
mainline IPA v5.5 endpoint table differs from this phone's downstream one
(AP_LAN_RX, AP_MODEM_RX and MODEM_AP_RX one endpoint higher there); moving
all three made the phone hard-reset once the modem started, so that is not
the whole story.

```sh
sh rootfs/modem/setup.sh           # on the phone, as root, once
mmcli -m any -e                    # enable; then mmcli -m any shows registration
```

## Notes and gotchas

* MDSS stays off until the panel driver is loaded; the bootloader framebuffer
  (simplefb at `0xd5100000`, 1440x3168) is used until msm takes over.
* The panel receives its DSC PPS through vendor register `0x81` (page 7),
  not the standard PPS command. The driver writes the PPS msm computed there,
  so encoder and decoder always agree (msm uses pre-SCR RC tables, the vendor
  PPS does not).
* 120 Hz: lmdpdg generated the driver from the `wqhd_sdc_60` timing. `mkpanel.py`
  swaps in the rate block of `wqhd_sdc_120` (registers `0x60`, `0xb0`, `0xb8`,
  `0x85`, no `0x98`..`0x9b`) and doubles the mode clock; porches and DSI clock
  are the same for both timings.
* The display and GPU do 120 Hz: glass animates at 113-119 fps. In command
  mode the flip event arrives 0.1-8 ms after a commit, so anvil warns "display
  running faster than expected"; that is harmless. Slow GTK sheets come from
  `backdrop-filter`, not the kernel.
* The default `conservative` cpufreq governor ramps too slowly for the UI;
  `shell/cpufreq.conf` (tmpfiles.d) switches all clusters to `schedutil`.
* Iris 7: its reset (GPIO 97), power and wakeup lines are left untouched so it
  stays in the analog bypass the bootloader set up.
* WCN7850 needs `perst-gpios` (94) and the `RPMH_RF_CLK1` reference clock, both
  missing from the Pad 2 DT.
* systemd-networkd persists DHCP server leases: give the NCM gadget fixed MACs
  or the one-address pool runs dry on the next boot.
* Linux never marks slot B as successfully booted, so every boot spends one
  of the bootloader's 7 retries; when they run out ABL falls back to Android.
  `fastboot --set-active=b` resets the counter.
* FBE / metadata-encrypted `/data` cannot be decrypted from mainline; the Linux
  rootfs is a separate partition carved out of userdata.

## Credits

* SM8650 / OnePlus Pad 2 mainline work: RubyLegend/opd2403-postmarketos.
* Panel init sequence extracted with linux-mdss-dsi-panel-driver-generator.

Kernel patches are GPL-2.0 like the kernel itself.
