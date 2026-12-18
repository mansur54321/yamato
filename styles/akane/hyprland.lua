-- Akane. The left rail owns its workspace marker and all shell motion.
hl.config({
    general = {
        gaps_in = 4,
        gaps_out = 10,
        border_size = 2,
        col = {
            active_border = { colors = { "rgba(f05b3eff)", "rgba(853523ff)" }, angle = 100 },
            inactive_border = "rgba(303136ff)",
        },
    },
    decoration = {
        rounding = 10,
        blur = { enabled = true, xray = true, new_optimizations = true,
                 size = 4, passes = 2, noise = 0.015, vibrancy = 0.1 },
        shadow = { enabled = true, range = 18, render_power = 3, offset = { 0, 5 },
                   color = "rgba(07070b99)", color_inactive = "rgba(07070b55)" },
    },
})
hl.layer_rule({ match = { namespace = "^yamato-.*$" }, no_anim = true })
hl.curve("akane", { type = "bezier", points = { {0.18,0.86}, {0.21,1.0} } })
hl.curve("akaneOut", { type = "bezier", points = { {0.35,0.02}, {0.75,0.48} } })
-- Move only the arriving desktop. The outgoing one must leave no opaque overlap.
hl.animation({ leaf = "workspaces", enabled = true, speed = 2.35, bezier = "akane", style = "slidevert" })
hl.animation({ leaf = "workspacesIn", enabled = true, speed = 2.35, bezier = "akane", style = "slidevert 5%" })
hl.animation({ leaf = "workspacesOut", enabled = false })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 2.4, bezier = "akane", style = "popin 96%" })
hl.animation({ leaf = "windowsOut", enabled = true, speed = 1.5, bezier = "akaneOut", style = "popin 98%" })
hl.animation({ leaf = "windowsMove", enabled = true, speed = 2.5, bezier = "akane", style = "slide" })
hl.animation({ leaf = "fadeIn", enabled = true, speed = 1.8, bezier = "akane" })
hl.animation({ leaf = "fadeOut", enabled = true, speed = 1.5, bezier = "akaneOut" })
hl.animation({ leaf = "border", enabled = true, speed = 1.9, bezier = "akane" })
