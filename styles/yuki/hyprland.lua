-- 雪 Yuki: the look of Hyprland only (no input, monitors, binds or autostart),
-- the same picture niri.kdl draws on the laptop. A thin ice ring on the focused
-- window, soft cool shadows and frosted glass under the bar and the panels.
hl.config({
    general = {
        gaps_in = 5,
        gaps_out = 10,
        border_size = 2,
        col = {
            active_border = { colors = { "rgba(dcedfbff)", "rgba(8fc1ebff)" }, angle = 135 },
            inactive_border = "rgba(2a3a55ff)",
        },
    },
    decoration = {
        rounding = 13,
        -- GTK asks for the blur under the bar and the cards itself
        -- (ext-background-effect). xray: the glass shows the blurred wallpaper
        -- only, which Hyprland blurs once and keeps.
        blur = {
            enabled = true,
            xray = true,
            new_optimizations = true,
            size = 7,
            passes = 3,
            noise = 0.03,
            contrast = 1.0,
            brightness = 1.0,
            vibrancy = 0.2,
            vibrancy_darkness = 0.2,
        },
        shadow = {
            enabled = true,
            range = 30,
            render_power = 3,
            offset = { 0, 8 },
            color = "rgba(01040c99)",
            color_inactive = "rgba(01040c66)",
        },
    },
})

-- The shell moves its own panels on springs; Hyprland's pop-in on top of that
-- makes every panel arrive twice.
hl.layer_rule({ match = { namespace = "^yamato-.*" }, no_anim = true })
