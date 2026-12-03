-- 夜 Yoru: kami at night. The same sheets, outlined in chalk on slate, with a
-- dark offset shadow; gaps and motion are kami's.
hl.config({
    general = {
        gaps_in = 4,
        gaps_out = 6,
        border_size = 2,
        col = {
            active_border = "rgba(e6e4dfff)",
            inactive_border = "rgba(e6e4df44)",
        },
    },
    decoration = {
        rounding = 0,
        blur = { enabled = false },
        shadow = {
            enabled = true,
            range = 0,
            render_power = 1,
            offset = { 5, 5 },
            color = "rgba(000000ff)",
        },
        dim_inactive = false,
    },
    misc = { background_color = "rgba(161615ff)" },
})

hl.curve("paper", { type = "bezier", points = { { 0.22, 1 }, { 0.36, 1 } } })
hl.curve("paperLift", { type = "bezier", points = { { 0.55, 0 }, { 0.75, 0.3 } } })
hl.animation({ leaf = "windowsIn", enabled = true, speed = 4, bezier = "paper", style = "popin 94%" })
hl.animation({ leaf = "windowsOut", enabled = true, speed = 2.5, bezier = "paperLift", style = "popin 96%" })
hl.animation({ leaf = "windowsMove", enabled = true, speed = 4, bezier = "paper", style = "slide" })
hl.animation({ leaf = "fadeIn", enabled = true, speed = 4, bezier = "paper" })
hl.animation({ leaf = "fadeOut", enabled = true, speed = 2.5, bezier = "paperLift" })
hl.animation({ leaf = "border", enabled = true, speed = 6, bezier = "paper" })
hl.animation({ leaf = "layersIn", enabled = true, speed = 3.5, bezier = "paper", style = "slide" })
hl.animation({ leaf = "layersOut", enabled = true, speed = 2.5, bezier = "paperLift", style = "slide" })
hl.animation({ leaf = "workspaces", enabled = true, speed = 5, bezier = "paper", style = "slide" })
hl.animation({ leaf = "specialWorkspace", enabled = true, speed = 4, bezier = "paper", style = "slidevert" })
