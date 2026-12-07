-- 死神 Shinigami: the look of Hyprland only (no input, monitors, binds or autostart).
-- A thin ring from apple red to dried blood on the focused window, nearly square
-- corners, black shadows, dark glass under the bar and the panels.
hl.config({
    general = {
        gaps_in = 5,
        gaps_out = 10,
        border_size = 2,
        col = {
            active_border = { colors = { "rgba(e0303aff)", "rgba(5c0d14ff)" }, angle = 135 },
            inactive_border = "rgba(26211fff)",
        },
    },
    decoration = {
        rounding = 4,
        blur = {
            enabled = true,
            xray = true,
            new_optimizations = true,
            size = 7,
            passes = 3,
            noise = 0.05,
            contrast = 1.0,
            brightness = 0.9,
            vibrancy = 0.15,
            vibrancy_darkness = 0.3,
        },
        shadow = {
            enabled = true,
            range = 34,
            render_power = 3,
            offset = { 0, 8 },
            color = "rgba(000000cc)",
            color_inactive = "rgba(00000077)",
        },
    },
})
