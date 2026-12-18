-- 初音ミク · Yamato animates its own surfaces on the frame clock.
hl.config({
    general = {
        gaps_in = 4, gaps_out = 11, border_size = 2,
        col = {
            active_border = { colors = { "rgba(72f4ebff)", "rgba(469aafff)" }, angle = 80 },
            inactive_border = "rgba(262f44ff)",
        },
    },
    decoration = {
        rounding = 13,
        shadow = { enabled = true, range = 20, render_power = 3, offset = { 0, 5 },
                   color = "rgba(0206169a)", color_inactive = "rgba(03081555)" },
        blur = { enabled = true, new_optimizations = true, xray = true,
                 passes = 2, size = 4, noise = 0.012, vibrancy = 0.09 },
    },
})
hl.layer_rule({ match = { namespace = "^yamato-.*$" }, no_anim = true })
hl.curve("miku", { type = "bezier", points = { {0.16,0.86}, {0.24,1.0} } })
hl.curve("mikuExit", { type = "bezier", points = { {0.3,0.06}, {0.69,0.5} } })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 2.1, bezier = "miku", style = "popin 96%" })
hl.animation({ leaf = "windowsOut", enabled = true, speed = 1.35, bezier = "mikuExit", style = "popin 98%" })
hl.animation({ leaf = "windowsMove", enabled = true, speed = 2.4, bezier = "miku", style = "slide" })
hl.animation({ leaf = "workspaces", enabled = true, speed = 2.2, bezier = "miku", style = "slide" })
hl.animation({ leaf = "workspacesIn", enabled = true, speed = 2.2, bezier = "miku", style = "slide 4%" })
hl.animation({ leaf = "workspacesOut", enabled = false })
hl.animation({ leaf = "fadeIn", enabled = true, speed = 1.6, bezier = "miku" })
hl.animation({ leaf = "fadeOut", enabled = true, speed = 1.3, bezier = "mikuExit" })
hl.animation({ leaf = "border", enabled = true, speed = 1.75, bezier = "miku" })
-- Blur only pixels occupied by tinted surfaces, including the three separate bar groups.
hl.layer_rule({ match = { namespace = "^yamato-(bar|desktop|agenda|weather|media|overview|instruments|settings|network|audio|bluetooth|vpn|sidebar_right|quick|session|osd|popups|system|wallpaper|keys)$" },
    blur = true, blur_popups = true, ignore_alpha = 0.48 })
