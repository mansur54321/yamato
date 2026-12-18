-- yamato on Hyprland (0.57 or newer, Lua config). install.sh links this file to
-- ~/.config/hypr/yamato.lua; load it at the END of your hyprland.lua, so that
-- its shortcuts replace whatever was on the same keys:
--
--     dofile(os.getenv("HOME") .. "/.config/hypr/yamato.lua")
--
-- It starts the shell as a systemd user service, loads the look of the current
-- style and binds the shell's shortcuts. Edit the table below to taste, or copy
-- the file and load your copy instead.

local home = os.getenv("HOME")
local config = (os.getenv("XDG_CONFIG_HOME") or (home .. "/.config")) .. "/yamato"

-- Hyprland may start without ~/.local/bin in PATH, where yamato-msg and the
-- yamato-* scripts live; without it every bind below does nothing.
-- (Guarded: the file is read again on every `hyprctl reload`.)
local bin = home .. "/.local/bin"
if not (os.getenv("PATH") or ""):find(bin, 1, true) then
    hl.env("PATH", bin .. ":" .. (os.getenv("PATH") or "/usr/local/bin:/usr/bin"))
end

-- kitty started from Hyprland reads yamato's kitty config (your own kitty.conf
-- is its base) and takes the style's colours.
hl.env("KITTY_CONFIG_DIRECTORY", config .. "/kitty")

-- The interface language, as the shell picks it: `language` under [general] in
-- config.toml, else the locale.
local function language()
    local lang
    local file = io.open(config .. "/config.toml")
    if file then
        local general = false
        for line in file:lines() do
            local section = line:match("^%s*%[([%w_]+)%]")
            if section then
                general = section == "general"
            elseif general then
                lang = lang or line:match('^%s*language%s*=%s*"([^"]*)"')
            end
        end
        file:close()
    end
    if not lang or lang == "" or lang == "auto" then
        local locale = os.getenv("LC_ALL") or os.getenv("LC_MESSAGES") or os.getenv("LANG") or ""
        lang = (locale ~= "C" and locale ~= "POSIX" and os.getenv("LANGUAGE") or locale)
    end
    return lang:sub(1, 2):lower()
end
local russian = language() == "ru"
local function L(en, ru) return russian and ru or en end

hl.on("hyprland.start", function()
    hl.exec_cmd("systemctl --user import-environment WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP"
        .. " && { systemctl --user reset-failed yamato-hyprland.service 2>/dev/null; systemctl --user start yamato-hyprland.service; }")
    -- Clipboard history for the search (;).
    hl.exec_cmd("pidof -q cliphist || { wl-paste --type text --watch cliphist store & wl-paste --type image --watch cliphist store & }")
    -- Locks after five minutes without input; edit ~/.config/yamato/hypridle.conf.
    hl.exec_cmd("pidof -q hypridle || hypridle -c " .. config .. "/hypridle.conf")
end)

hl.on("hyprland.shutdown", function()
    hl.exec_cmd("systemctl --user stop yamato-hyprland.service yamato-awww.service")
end)

-- Side drawers animate in the shell, without a second compositor transition.
hl.layer_rule({ match = { namespace = "^yamato-(sidebar_left|sidebar_right|notifications|recorder)$" }, no_anim = true })

local binds = {
    { "SUPER + D", "yamato-msg overview toggle", L("Applications and search", "Меню приложений") },
    { "SUPER + V", "yamato-msg overview search \";\"", L("Clipboard history", "История буфера") },
    { "SUPER + Period", "yamato-msg overview search :", L("Emoji", "Эмодзи") },
    { "SUPER + Tab", "yamato-msg overview workspaces", L("Workspace overview", "Обзор рабочих столов") },
    { "SUPER + B", "yamato-msg toggle system", L("System monitor", "Системный монитор") },
    { "SUPER + O", "yamato-msg toggle agenda", L("Calendar and tasks", "Календарь") },
    { "SUPER + N", "yamato-msg toggle notifications", L("Notifications", "Уведомления") },
    { "SUPER + Slash", "yamato-msg toggle keys", L("All shortcuts", "Все сочетания") },
    { "SUPER + M", "yamato-msg toggle media", L("Media player", "Плеер") },
    { "SUPER + G", "yamato-msg toggle overlay", L("Widget overlay", "Игровой оверлей") },
    { "SUPER + I", "yamato-msg toggle settings", L("Yamato settings", "Настройки Yamato") },
    { "SUPER + J", "yamato-msg bar toggle", L("Show or hide the bar", "Показать или скрыть панель") },
    { "SUPER + L", "yamato-lock", L("Lock", "Блокировка") },
    { "CTRL + ALT + Delete", "yamato-msg toggle session", L("Session menu", "Меню сеанса") },
    { "CTRL + SUPER + R", "systemctl --user restart yamato-hyprland.service", L("Restart Yamato", "Перезапустить Yamato") },
    { "CTRL + SUPER + T", "yamato-msg toggle wallpaper", L("Wallpaper gallery", "Галерея обоев") },
    { "CTRL + ALT + SUPER + T", "yamato-wallpaper", L("Random wallpaper", "Случайные обои") },
    { "ALT + SUPER + W", "yamato-msg toggle styles", L("Style picker", "Выбор темы Yamato") },
    { "CTRL + SUPER + D", "yamato-msg toggle day", L("My day", "Мой день") },
    { "SHIFT + SUPER + S", "yamato-shot region", L("Screenshot of a region", "Снимок области") },
    { "SHIFT + SUPER + A", "yamato-lens", "Google Lens" },
    { "SHIFT + SUPER + X", "yamato-ocr", L("Text from the screen", "Текст с экрана") },
    { "SHIFT + SUPER + R", "yamato-record region none", L("Record a region without sound", "Запись области без звука") },
    { "ALT + SUPER + R", "yamato-record full system", L("Record the screen with system sound", "Запись экрана со звуком системы") },
    { "ALT + SHIFT + SUPER + R", "yamato-record full both", L("Record the screen with sound and microphone", "Запись экрана с системой и микрофоном") },
    { "CTRL + ALT + R", "yamato-msg toggle recorder", L("Recording: choose region and sound", "Запись · выбор области и звука") },
}

-- hl.unbind matches modifiers in written order ("SUPER + SHIFT + S" is not
-- "SHIFT + SUPER + S"), so every order is unbound, or an earlier bind on the
-- same keys stays and fires too.
local function unbind_any_order(combo)
    local parts = {}
    for p in combo:gmatch("[^+]+") do parts[#parts + 1] = p:match("^%s*(.-)%s*$") end
    local key = table.remove(parts)
    local function permute(mods, n)
        if n <= 1 then
            local t = { table.unpack(mods) }
            t[#t + 1] = key
            hl.unbind(table.concat(t, " + "))
            return
        end
        for i = 1, n do
            mods[i], mods[n] = mods[n], mods[i]
            permute(mods, n - 1)
            mods[i], mods[n] = mods[n], mods[i]
        end
    end
    permute(parts, #parts)
end
for _, b in ipairs(binds) do
    unbind_any_order(b[1])
    hl.bind(b[1], hl.dsp.exec_cmd(b[2]), { description = b[3] })
end

-- Brightness with the shell's OSD: monitors over DDC/CI, laptops by backlight.
hl.bind("XF86MonBrightnessUp", hl.dsp.exec_cmd("yamato-msg brightness +5"), { locked = true, repeating = true })
hl.bind("XF86MonBrightnessDown", hl.dsp.exec_cmd("yamato-msg brightness -5"), { locked = true, repeating = true })

-- The look of the current style (gaps, rounding, blur, animations, layer
-- rules): yamato rewrites this file on every style switch and reloads Hyprland.
pcall(dofile, config .. "/current/hyprland.lua")
