# Architecture: modular, no hard wiring

The system is a set of replaceable parts that talk through public, standard
interfaces. Anyone can write an app for the glass launcher with any toolkit
and without knowing about glass at all; any part (compositor, an app, a
system service) can be swapped without touching the others.

## Rules

1. **glass is only the compositor and the shell.** It draws the home screen,
   status bar, shade and gestures, and manages windows. It contains no apps
   and no hardware drivers.
2. **Every app is a separate process and an ordinary Wayland client**
   (GTK, Qt, Slint, SDL, raw wayland-client: anything). An app crashing never
   takes the shell down, and the shell never links app code.
3. **The launcher knows apps only from freedesktop `.desktop` files** in
   `~/.local/share/applications`, `/usr/local/share/applications` and
   `/usr/share/applications` (earlier directories win). No app ids are
   compiled into glass.
4. **An app's identity is its `.desktop` file name.** The Wayland `app_id`
   (`xdg_toplevel.set_app_id`) must equal it; that is how a tap on the icon
   brings the running window back instead of starting a second copy.
5. **Hardware is reached through system services, not from the shell or app
   UI code.** Use the standard ones (iwd/NetworkManager, BlueZ, UPower,
   logind, PipeWire, libcamera, ModemManager, iio-sensor-proxy) over D-Bus or
   their libraries. Where no standard service exists yet (the camera ISP, our
   own sensor drivers), it gets its own daemon or library with a documented
   interface, so the app on top stays replaceable.
6. **Only public protocols between parts:** Wayland (core and
   wayland-protocols), D-Bus, freedesktop specs (desktop entries, icon theme,
   XDG base dirs, notifications, portals). If glass needs something new, it is
   written as a Wayland protocol or D-Bus interface in this repository with
   an XML description, never as a private side channel.
7. **Configuration lives in files, not code:** dock contents, icon order,
   hidden apps and the shade's quick toggles are read from
   `$XDG_CONFIG_HOME/glass/` with defaults in `/usr/share/glass/`.

## Writing an app

```ini
# ~/.local/share/applications/org.example.Notes.desktop
[Desktop Entry]
Type=Application
Name=Notes
Name[ru]=Заметки
Icon=org.example.Notes
Exec=notes %U
```

* Set the window's `app_id` to `org.example.Notes`.
* Install the icon into the icon theme (`hicolor/scalable/apps/` as SVG).
* glass maps the toplevel full screen below the status bar at scale 3
  (1440x3168 panel, 480x1056 logical); draw for a 480 px wide portrait screen.
* Swipe up from the bottom edge returns home; apps need no back or close
  button for that.
* A window that is not on screen gets the xdg_toplevel `suspended` state
  (xdg_wm_base v6): stop cameras, animations and other work until it clears.
* `apps/camera/` is a complete example (smithay-client-toolkit, wl_shm, touch).

Wayland globals glass offers today: `wl_compositor`, `wl_shm`,
`zwp_linux_dmabuf_v1`, `wl_seat` (touch, keyboard), `wl_data_device_manager`,
`wl_output`, `xdg_wm_base`. Still to add for third-party apps:
`zwp_text_input_v3` + on-screen keyboard, `xdg_activation_v1`,
`wp_viewporter`, `wp_fractional_scale_v1`, `wp_presentation`.

## Where it is not there yet

Known places that break these rules, in the order to fix them:

| What | Rule | Fix |
|---|---|---|
| The camera app drives `media-ctl`/`v4l2-ctl` itself | 5 | Sensor pipeline into a library/daemon (later a libcamera pipeline handler) |
| The settings button opens the hard-coded id `glass-settings` | 3 | Open whatever handles `x-scheme-handler/settings` (or a config key) |
| Shade toggles call `rfkill` and read sysfs battery directly | 5 | Talk to iwd/BlueZ/UPower over D-Bus |
| `HIDE` list of broken launchers compiled in | 7 | `hidden` list in the config dir |
| Icon lookup has fixed Papirus/hicolor paths | 6 | Follow the icon theme spec (`Inherits`, sizes) |
| `Exec` is split on spaces, quoting ignored | 3 | Desktop-entry `Exec` quoting rules |
