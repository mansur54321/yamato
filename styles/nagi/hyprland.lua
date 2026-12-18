-- The shell supplies its own frame-clock transitions. Keep window motion separate.
hl.config({
    general = {
        gaps_in = 5, gaps_out = 10, border_size = 2,
        col = {
            active_border = { colors = { "rgba(9fe3d3ff)", "rgba(507e86ff)" }, angle = 125 },
            inactive_border = "rgba(233d49ff)",
        },
    },
    decoration = {
        rounding = 14,
        blur = {
            enabled = true, xray = true, new_optimizations = true,
            size = 6, passes = 3, noise = 0.02, contrast = 1.0,
            brightness = 1.0, vibrancy = 0.16, vibrancy_darkness = 0.18,
        },
        shadow = {
            enabled = true, range = 24, render_power = 3, offset = { 0, 6 },
            color = "rgba(020b14a0)", color_inactive = "rgba(020b1466)",
        },
    },
})
hl.layer_rule({ match = { namespace = "^yamato-.*$" }, no_anim = true })
hl.curve("nagi", { type = "bezier", points = { { 0.18, 0.84 }, { 0.22, 1.0 } } })
hl.animation({ leaf = "workspaces", enabled = true, speed = 3.4, bezier = "nagi", style = "slide" })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 2.6, bezier = "nagi", style = "popin 95%" })
hl.animation({ leaf = "windowsOut", enabled = true, speed = 1.8, bezier = "nagi", style = "popin 96%" })
hl.animation({ leaf = "windowsMove", enabled = true, speed = 2.8, bezier = "nagi", style = "slide" })
hl.animation({ leaf = "border", enabled = true, speed = 2.1, bezier = "nagi" })
