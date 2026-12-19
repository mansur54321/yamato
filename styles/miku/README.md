# 初音ミク Miku

Turn the style on with `yamato-msg style miku`. The position of the clock and the colours depend on the illustration. The digits change one at a time. When the player reports a track title over MPRIS, the cover, the control buttons and a progress bar appear under the clock. If there is no cover, a vinyl record is shown.

## Live wallpapers

All 44 illustrations in 11 albums react to the sound on the main output, including music from the browser. In the gallery, pick a picture and press **Space**. The arrow keys change the wallpaper in the preview. The line under the picture says which details come alive. The background you apply is remembered for the current style.

| Miku wallpaper | What happens to the music |
|---|---|
| Frequency | Bass lights up the green stripes. On a hard hit a soft glint slides along the strands of hair. Inside the headphone, 42 ticks show the CAVA spectrum, and five arcs and rings turn in different directions. On the high frequencies the crystal on the shoulder piece flares up |
| White Noise | Light runs along the pink rim of the headphone, the ribbon and the 01 mark |
| First Sound | The star flares up on the low frequencies. Glints run along the pink arcs |
| Constellation | Light moves along the orbits, the stars and their reflection twinkle |

Even in silence, on Frequency the rings turn slowly, the wind stirs the strands of hair, and Miku breathes and blinks. When she shifts her gaze, her head turns slightly after it. Sometimes Miku smiles a little. Behind the hair the CAVA spectrum dies down to a thin horizon line. The original on disk is not changed. If windows cover 90% of the screen or more, the wallpaper is updated less often. At 200 Hz that is about 50 frames per second. Behind a fully covered desktop, drawing is paused. Hyprland's game mode removes the effects from the desktop. If the system GameMode keeps its state in `$XDG_RUNTIME_DIR/gamemode-hypr-state`, Yamato also tracks when a game starts and exits.

The wallpaper, the player and the preview share one CAVA process. When the sound stops, the wallpaper has three seconds for the fade-out and a track change. The `yamato-msg media spectrum` command shows the current spectrum. To measure the frame rate with the wallpaper visible and music playing, run `yamato-msg frames spectrum`, then `yamato-msg frames` three seconds later. The `presented` field counts the frames whose presentation the compositor confirmed.

## Choosing a style

Press **Super+Alt+W**, right-click the turquoise headphones, or run `yamato-msg toggle styles`.

| Control | Result |
|---|---|
| ← → or ↑ ↓, the wheel, dragging, or a click on a side thumbnail | Show the neighbouring style |
| Home and End | Go to the start or the end of the list |
| Holding Space | Look at the desktop without the carousel |
| Enter or a click on the middle thumbnail | Apply the selected style |
| Esc or a click on the background | Return to the original look |

A check mark shows the saved style. In preview mode the background, the bar, the workspaces and the widgets are visible. The carousel plays the live scene of the selected style without sound. To switch to a static illustration, open the gallery. The look of applications, the compositor settings and external scripts change when you confirm the new style. If you choose the current style again, a wallpaper you set by hand is kept.

## Top bar and desktop

The first ten workspaces are named, in order, Miku, Rin, Luka, Teto, Len, Gumi, Neru, Kaito, Meiko and IA. 01 has a mint mark, 04 a coral one. Hover over a name to see it in Japanese. The workspace numbers and the key bindings stay the same.

| Place | Control |
|---|---|
| Headphones on the left | Opens the application menu, like Super+D. Page Up and Page Down change the category. The right button on the headphones opens the styles |
| Search field | Evaluates expressions such as `2+2`. The picture icon searches for a selected area in Google Lens. The note icon recognises the system sound. Pressing the wave again cancels the recognition |
| Super+Tab | Opens the overview in the centre, under the workspace numbers |
| Window icons | Move the focus to the windows of the current workspace. On an empty workspace the wallpaper gallery is available instead |
| Track title | Opens the player. The right button toggles pause, the wheel switches tracks |
| CPU, GPU, RAM | A click opens the system monitor. The tooltip shows memory, swap and the available graphics card sensors. On wide screens the graphs show the load over the last minute |
| Name to the left of the numbers | Opens the workspace overview |
| Workspaces in the centre | Hovering shows the workspace numbers. A click or the wheel changes the workspace. The right button opens the overview |
| Network and speed | ↓ shows download, ↑ shows upload. K, M and G stand for kilobytes, megabytes and gigabytes per second. A click opens the network. VPN opens from its own shield or from "Controls" |
| Shield | Opens the VPN profiles. A lock on the shield means that at least one tunnel is active |
| Speaker | The wheel adjusts the volume, the right button mutes and unmutes the sound |
| AFK Update | Shows the state of system updates, the installation progress and the log. It is turned on in the bar settings |
| +N in the tray | Shows only the hidden icons |
| Bell | Opens the notification history, like Super+N. The right button toggles "Do not disturb" |
| Clock | The date and the time open the calendar |
| Rightmost button | Opens the controls for sound, brightness, modes and the timer. The "Tools" tab holds wallpapers, styles, screen recording and text recognition. The right button opens the session menu |
| Cover or title under the clock | Opens the player. You can click the progress bar or drag its slider if the source allows seeking |

On narrow screens the indicators are laid out in two rows, and the full tray is available through "Controls". In game mode Yamato's windows open and close at once, and the glow effects and the music visualisation are paused. The clock, the system indicators and the buttons stay available. After you leave the game, the animations of the selected style come back.

On bars with a switch between paired styles, the middle button selects the second style of the pair.

**Ctrl+Super+T** opens the gallery. `yamato-msg toggle wallpaper` works in any session.

[Illustrations and artists](ART.md)

## My day

**Ctrl+Super+D** or the button next to the headphones opens the window. On the left are the Codex credits and what is left of the Codex and Claude quotas. The local reset time is shown under the percentage. A dash means that the client did not return this limit. The Claude profile numbers match `cswap list`. The ↻ button asks the clients for the data again without changing the active profile. While the window is closed, nothing is polled.

Direct links are taken from `~/.config/yamato/services.toml`. Each service in `[[services]]` has `name`, `hint`, `icon` and `url`. For Prometheus, the connection through Grafana Explore is used.

On the right are the output tokens for seven local calendar days. A click on a bar selects the day, a click on a name selects the agent. The back arrow clears the filter. Antigravity counts response and reasoning tokens from the step metadata. If the local databases do not have these counters, the number of conversations is shown separately. The collector keeps the aggregates in Yamato's cache.

## Weather and search

In "Settings → Weather" you can look at winter, spring, summer and autumn. The "Now" button brings back the city's season. The forecast data and the wallpaper stay the same during the preview.

As you type, the list changes its size smoothly. The arrow keys and Enter act on the new results at once.

## Screen recording

**Ctrl+Alt+R** opens the choice of a screen or an area and of the sound. **Super+Shift+R** records an area without sound, **Super+Alt+R** records a monitor with the system sound, **Super+Alt+Shift+R** adds the microphone. Press again to stop, or click the time counter.

## Settings

In Hyprland, press **Super+I**. In every session the `yamato-msg toggle settings` command is available. On the "Appearance" page, hover over a thumbnail to look at the wallpaper. A click applies the selected background at once. The "Bar" section toggles the clock and the player on the desktop. In the "Sound and music" section, "Spectrum under the cover" controls the player and the music icon in the bar. Frequency works independently of this switch. Save the settings with the "Apply" button or with **Ctrl+S**.

A click on the cover or the title expands the detailed player. The down arrow and Esc bring back the compact view. When seeking is available, ← and → move the position by five seconds, and with Shift they switch tracks.
