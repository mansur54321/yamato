-- 冬 Fuyu: the look of Hyprland only (no input, monitors, binds or autostart).
-- A warm ring from candle amber to cranberry on the focused window, soft warm
-- shadows, frosted glass under the bar and the panels, and a taller gap under
-- the bar for the garland to hang in.
hl.config({
    general = {
        gaps_in = 5,
        -- The garland's bulbs hang in the top gap.
        gaps_out = { top = 24, right = 10, bottom = 10, left = 10 },
        border_size = 2,
        col = {
            active_border = { colors = { "rgba(f4b860ff)", "rgba(e26a5cff)" }, angle = 135 },
            inactive_border = "rgba(4a3427ff)",
        },
    },
    decoration = {
        rounding = 14,
        blur = {
            enabled = true,
            xray = true,
            new_optimizations = true,
            size = 7,
            passes = 3,
            noise = 0.03,
            contrast = 1.0,
            brightness = 1.0,
            vibrancy = 0.25,
            vibrancy_darkness = 0.2,
        },
        shadow = {
            enabled = true,
            range = 30,
            render_power = 3,
            offset = { 0, 8 },
            color = "rgba(0c0603aa)",
            color_inactive = "rgba(0c060366)",
        },
    },
})
