# How Fuyu's wallpapers were made

Google Gemini `gemini-3-pro-image` (Nano Banana Pro), 21:9 at 4K, through the
Gemini API, then scaled to 3840 px wide. Both scripts take the API key from the
`GEMINI_API_KEY` environment variable and stop with a message when it is not set.

- `genimg.py PROMPT OUT.png` makes a picture from a prompt.
- `editimg.py IN.png PROMPT OUT.png` edits one (room.jpg lost its painted bokeh
  this way; the lights are drawn live by features/winter instead).

room: "Cozy winter evening inside a small wooden room, ultra-wide cinematic
composition. A large window with frosted corners looks out on a quiet snowy town
at blue dusk, soft snow falling outside. Warm fairy-light garlands with small
amber, red and green bulbs … a steaming mug of cocoa, a knitted scarf, a small
candle, a sleeping orange cat. A tiny decorated pine tree in the corner …
painterly anime background art … No people, no text, no logos."

street: "Ultra-wide cinematic winter night scene: a quiet snowy village street in
a small mountain town, wooden houses with glowing warm windows, strings of warm
fairy-light garlands zigzag across the street between the roofs … painterly anime
background art … No people, no text, no logos."
