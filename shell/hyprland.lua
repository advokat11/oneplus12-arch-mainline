-- Hyprland (0.57+, Lua config) for the OnePlus 12 with glass-shell
-- install as ~/.config/hypr/hyprland.lua

hl.monitor({ output = "DSI-1", mode = "1440x3168@120", position = "0x0", scale = 3 })
hl.monitor({ output = "", mode = "preferred", position = "auto", scale = 1 })

hl.on("hyprland.start", function()
    hl.exec_cmd("glass-shell")
end)

hl.config({
    input = {
        kb_layout = "us,ru",
        kb_options = "grp:alt_shift_toggle",
        touchdevice = { output = "DSI-1" },
    },
    general = { gaps_in = 0, gaps_out = 0, border_size = 0, layout = "dwindle" },
    decoration = {
        rounding = 0,
        shadow = { enabled = false },
        blur = { enabled = true, size = 14, passes = 3, noise = 0.02, vibrancy = 0.25, popups = true },
    },
    animations = { enabled = true },
    -- touch-only phone: no pointer on screen
    cursor = { invisible = true },
    -- no update news / donation window on start
    ecosystem = { no_update_news = true, no_donation_nag = true },
    misc = {
        disable_hyprland_logo = true,
        disable_splash_rendering = true,
        background_color = 0x000000,
    },
})

hl.animation({ leaf = "workspaces", enabled = true, speed = 4, bezier = "default", style = "fade" })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 4, bezier = "default", style = "popin 85%" })
hl.animation({ leaf = "layers", enabled = true, speed = 3, bezier = "default", style = "fade" })

-- real glass: blur whatever is behind the translucent shell surfaces
hl.layer_rule({
    name = "glass-blur",
    match = { namespace = "^glass-(home|bar|homebar|control|switcher|power)$" },
    blur = true,
    ignore_alpha = 0.02,
})

-- hardware keys (the gpio-keys driver does not work yet)
-- power key: a tap shows the cover on release, holding it opens the power menu.
-- long_press fires after the keyboard's repeat_delay, so the key gets its own.
hl.device({ name = "pmic_pwrkey", repeat_delay = 800 })
hl.bind("XF86PowerOff", hl.dsp.exec_cmd("glass-shell cover"), { release = true })
hl.bind("XF86PowerOff", hl.dsp.exec_cmd("glass-shell power"), { long_press = true })
hl.bind("SUPER + Return", hl.dsp.exec_cmd("foot"))
hl.bind("SUPER + H", hl.dsp.exec_cmd("glass-shell home"))
hl.bind("SUPER + Tab", hl.dsp.exec_cmd("glass-shell switcher"))
hl.bind("SUPER + Q", hl.dsp.window.close())
