# 茜 Akane

Turn the style on with `yamato-msg style akane`. The desktop, the player and the vertical bar belong to one style. When you switch to another style, its bar is chosen automatically.

| Element | Action |
|---|---|
| Bird at the top | Opens the applications. The right button opens the styles |
| Clock and weather | Calendar and forecast |
| Picture under the weather | Wallpaper gallery |
| Workspace numbers | A click or the wheel changes the workspace. The right button opens the overview |
| Headphones or equaliser | Opens the player. The right button pauses or resumes playback |
| Three gauges | From top to bottom: CPU, GPU if there is a sensor, and memory. A click opens the graph for the last minute |
| Layout | Switches the input language |
| Network | Opens the network panel. The right button opens VPN |
| Speaker | A click opens the mixer, the wheel adjusts the volume, the right button mutes and unmutes the sound |
| Bell | Notifications and the timer. The right button toggles "Do not disturb" |
| Bottom button | Control centre, system tray and settings. The right button opens the session menu |

With the bundled key bindings, `Super+D` opens the application search, `Super+Tab` shows the workspaces, and `Super+J` hides and brings back the bar with the clock. In the gallery (`Ctrl+Super+T`), press Space to preview, browse with the arrow keys, press Enter to apply or Esc to go back.

## Checking smoothness

`yamato-msg frames test` runs a short glint on the marker of the current workspace. Three seconds later, `yamato-msg frames` prints the GTK frame data and the compositor's presentation confirmations separately. The measurement does not change the desktop. At 200 Hz the interval between frames is 5 ms. The p95 value shows the interval that 95% of the frames fit into. The result applies only to the selected screen and the animation that was tested.

[Wallpaper artists and sources](ART.md)

## Desktop player

A click on the track title or the cover expands the player. The button with the down arrow or Esc collapses it. The spectrum under the cover can be turned off in the "Sound and music" section.
