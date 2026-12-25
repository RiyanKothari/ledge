# Ledge

A floating glass dock that replaces the Windows 11 taskbar — and every Windows flyout it used to open. Your apps, live
widgets (music with lyrics, calendar, battery, notifications, weather, Claude and ChatGPT usage…), Ledge's own Control Center,
window previews, a calendar, and voice commands ("Hey Ledge, open WhatsApp").

## Install it (2 minutes)

**You need:** Windows 11, 64-bit.

1. **Download** the file ending in `x64-setup.exe` from the [latest release](https://github.com/RiyanKothari/ledge/releases/latest)
   (under *Assets*).
2. **Run it.** The installer isn't code-signed yet, so Windows may show *"Windows protected your PC"* — click
   **More info → Run anyway**. It installs just for you (no admin needed) in a few seconds.
   <details><summary>Windows blocked it and there's no "Run anyway"?</summary>

   - **The browser blocked the download** (Edge: *"isn't commonly downloaded"*): open Downloads, hover the file →
     **⋯ → Keep → Show more → Keep anyway**.
   - **Still blocked:** right-click the downloaded file → **Properties** → tick **Unblock** at the bottom → **OK**, then
     run it again.
   - **"Smart App Control blocked an app"**: Smart App Control blocks every app that isn't code-signed, with no
     override. Ledge can't be installed on that PC while its installer is unsigned (see
     [Code signing policy](#code-signing-policy)).

   Each release's SHA-256 is listed under its *Assets*, so you can check the file is the one published here.
   </details>
3. **Ledge opens a short welcome tour.** It walks you through:
   - **Your taskbar** — Ledge hides the Windows taskbar and becomes yours. Quitting Ledge always brings the old one back.
   - **Make it yours** — pick a dock style (Black, White, Liquid, iOS, Midnight) and a colour.
   - **Voice** — try a command, and choose whether Ledge listens for "Hey Ledge" (off by default; it keeps the mic on).
   - **Connect things** (optional) — your city for weather, a calendar, Claude usage.
4. That's it. **Touch the bottom edge of the screen** and the dock slides up.

### Getting around

| Do this | And you get |
| --- | --- |
| Touch the bottom edge, or press **Alt + `** | The dock |
| Press the **Windows key**, or click Start on the dock | The Windows Start menu, with the dock beside it. **Right-click** Start for Ledge's own app search |
| Press **Win + 1** to **Win + 9** | That app on the dock, counted from the left. Add **Shift** for a new window |
| Hover **Wi-Fi**, **Bluetooth** or **volume** | The network you're on, connected devices and their battery, or the volume |
| Click the **clock** | Notifications, calendar (⤢ for the full month), apps running in the background |
| Click **Wi-Fi / volume** | Control Center: Wi-Fi, Bluetooth, brightness, sound, display, and whatever quick settings your PC has |
| Hover an open app | Previews of its windows — click one to switch |
| Drag apps or widgets | Reorder them. **Right-click a widget** to hide or move it |
| Press **Ctrl + Alt + L** or the 🎤, or say **"Hey Ledge"** | Voice: "open Chrome", "pause", "next song", "volume 40", "show my calendar" |
| Right-click the dock | Settings, Task Manager, and **Quit** (restores the Windows taskbar) |

Settings (right-click the dock → Ledge settings) can show the welcome tour again.

### Uninstall, or get the Windows taskbar back

- **Quit:** right-click the dock → *Quit Ledge* — the Windows taskbar comes straight back.
- **Uninstall:** Windows Settings → Apps → Installed apps → Ledge → Uninstall. The uninstaller restores the taskbar and
  stops Ledge starting at sign-in.
- **If the taskbar is ever missing:** open Task Manager (Ctrl + Shift + Esc) → find *Windows Explorer* → **Restart**. Or
  run `%LOCALAPPDATA%\Ledge\ledge.exe --restore-taskbar`.

### Found a bug?

Open an issue on this repo (what you did, what happened, a screenshot if you can) or tell Riyan.

## What's new in 0.13

- **"Hey Ledge" that knows you.** Say it three times and Ledge learns your voice. After that it wakes for you, and ignores
  videos and most other voices.
- **Say it your own way**: "it's way too loud", "I need to focus", "should I take an umbrella". A small AI model on your PC
  works out which command you mean.
- **Better hearing**, with a larger speech model. It's a one-time 711 MB download when you turn voice on, and is only in
  memory while you use it.
- **Quiet while you talk.** When Ledge wakes, music and videos pause, other apps are muted and their microphones hear
  silence. It all goes back once Ledge is done.
- **Undo**, by voice or with a button, for volume, brightness, music, Do Not Disturb, Wi-Fi and Bluetooth. Ledge now asks
  before it closes anything.
- **A new voice card**: light rises from its edge as you speak, in place of the orb.

## What's new in 0.12

- **A Control Center that fits your PC.** Ledge asks Windows what this PC can do and shows only that: power mode, mobile
  hotspot, cast, project, live captions, keyboard language, camera effects, VPN, and your PC maker's own apps (Lenovo
  Vantage, MyASUS, Dolby, NVIDIA, AMD and others). Press the pencil to choose which tiles stay.
- **Display panel**: refresh rate, HDR, automatic colour and your screen's colour profiles, for each screen you have.
- **ChatGPT usage widget**: your plan's Codex and agent limits. Sign in to chatgpt.com once, in a Ledge window, for live
  numbers. (ChatGPT doesn't publish a count for ordinary chats.)
- **Preferred Wi-Fi**: star the networks you like and put them in order. Windows joins them first, even when Ledge isn't
  running; Ledge can also switch when one comes into range (off by default).
- **Battery panel**: click the battery ring for your laptop's and phone's battery, time left and battery health, plus
  energy saver, screen-off and sleep times. On Lenovo IdeaPad, Yoga and Legion laptops it also sets how far to charge
  (about 80 %, 100 %, or 100 % fast); on others it opens the maker's app.
- **Notifications, app by app**: banners, quiet or off, in Settings → Notifications. Includes apps mirrored from your phone.

## What's new in 0.11

- **"Hey Ledge", rebuilt.** Ledge now has its own speech engine, running entirely on your PC, in place of Windows'. Two
  separate models have to agree (or your voice match does) before it wakes, to stop talk and
  music in the room from setting it off.
- **It understands what you mean**, not fixed phrases: "could you turn it down a bit", "pause and lower the volume", "play
  something on Spotify", "search for…", "ask Claude…".
- **Clear glass everywhere.** The dock, panels, banners and Settings take on the light of your wallpaper where they used to
  go black over dark apps, and turn smoky over bright ones so text stays readable.
- **New Control Center** with tall brightness and volume sliders, and one calmer, rounder look across every panel.
- **WhatsApp's widget is its icon**: click it like any app, hover it for its window. It opens out when a message arrives,
  within a fraction of a second, and WhatsApp no longer appears twice.
- **Claude's numbers**: a weekly limit no longer shows on the 5-hour bar or lingers after it's lifted, estimates are marked
  "~", and Ledge tells you plainly when claude.ai needs you to sign in again.
- **Open Claude** and **Open Spotify** from their panels.
- The download is larger (it carries the speech models).

## What's new in 0.10

- **Fluid glass**: the dock, panels and previews have a clear, thick rim that bends the desktop behind it, splits light
  a little like a real lens, swells toward your pointer, and ripples when you click. *Reduce motion* keeps the glass and
  stills the liquid.
- **Instant volume and brightness**: both follow your finger, the wheel and the keyboard keys without lag.
- **New Control Center**: your network and devices at a glance, liquid sliders, what's playing, and quick switches.
- **The Windows key brings up the dock** beside Start, Ledge's Start button opens the real Start menu, and
  **Win + 1–9** opens the apps on your dock (Settings → Dock turns this off).
- **Hover the status icons** for your Wi-Fi network, connected Bluetooth devices, or the volume.
- **Lighter**: readings pause while the dock is tucked away and refresh the moment it returns, the dock's small animations no
  longer redraw it 60 times a second, and the voice orb stops completely once its card closes.
- **Fewer false wakes**: when background music or talk sounds like your voice and no command follows, Ledge stops waking on
  sound alone for a while. A clear “Hey Ledge” still works.

## What's new in 0.9

- **Voice match**: Ledge learns your own “Hey Ledge” from a few short clips (in `%APPDATA%\Ledge\voice`) and keeps
  learning as you use it, so it wakes for you even when Windows mishears the words. Misheard risky commands (lock,
  close, screenshot) still need a confident match.
- **Close apps by voice** (“Hey Ledge, close WhatsApp”, “close this window”) and **Connected apps** in Settings: Claude,
  ChatGPT (Codex usage), Google / Outlook / iCloud calendars, weather, WhatsApp, media, Phone Link and RennSquare, each
  with a live status.
- **Hey Ledge hears you more often** (catches the wake word mid-sentence and in close-sounding forms, and acts on your
  live words if Windows drops the final result), with a glass orb of translucent colour
  petals around a bright core.
- **Hey Ledge, rebuilt**: faster and far more reliable (a compact grammar in your own English, e.g. Indian English), with a
  calm glass card that shows your words as you speak. Ask the time, date, weather, battery, what's playing, your next
  meeting or Claude usage and Ledge answers out loud; open or close any app (“close WhatsApp”, “close this window”);
  set timers; lock the PC; take a screenshot.
- **Lighter glass**: the frosted blur behind the dock takes your style's tint and stays see-through; no dark layer.
- **Redesigned iOS** (bright frosted pane, crisp rim) and **Midnight** (navy glass, faint stars, blue-violet glow).
- **Settings preview live, then Save changes** (or Discard; Ctrl + S saves).
- **More personalisation**: app icon size, flip or simple clock, glass or flat widget tiles, banner position, hover zoom,
  accent that follows the album art, reduce motion.

## What's new in 0.8

- A **welcome tour** on first launch that sets everything up, and a friendlier installer that cleanly upgrades and
  uninstalls (it always puts the Windows taskbar back).
- "Hey Ledge" is off until you turn it on; SongSeam shortcuts only show when SongSeam is installed.

## What's new in 0.7

- **Voice**: Ctrl + Alt + L, the dock's mic, or "Hey Ledge" — recognised by Windows on your PC, nothing sent anywhere.
- A frosted dock (text behind it no longer shows through), glass panels, a glowing listening orb.

## What's new in 0.6

- **Natural glass**: a tinted pane with a sheen and a lit rim, smooth round corners; widgets, the Wi-Fi cluster and the
  clock are glass tiles too.
- **SongSeam in the music player**: time-synced lyrics (from LRCLIB, like SongSeam; only title, artist and length are
  sent) and one-tap Glow / Mood DJ / lyrics overlay, which open SongSeam.
- **Previews show the last picture of minimized windows** (Ledge keeps a small picture of the window in front).
- **Window previews fixed**: hover an open app to see a picture of each of its windows (refreshed while you look).
- **Music panel**: blurred artwork, wave seek bar, shuffle and repeat, output devices behind the cast button.
- Glassier Control Center; sliders and bars follow your accent colour; running apps show a dot instead of a bar; new
  Start logo.
- Fixed: Wi-Fi and Bluetooth lists were squashed by Settings styles; banners could open blank.

## What's new in 0.5

- **Dock styles**: Black, White, Liquid, iOS and Midnight (Settings → Appearance), plus any accent colour. **Liquid** is
  real refraction: the wallpaper is bent through the glass toward the rim, with a faint colour fringe — not a blur.
- **Window previews**: hover an open app on the dock to see live thumbnails of its windows; click one to switch,
  middle-click or × to close it.
- **Right-click any widget** to hide it or move it; hidden widgets come back from the dock's right-click menu.
- **Banners**: choose how long they stay (1–15 s); clicking one brings the app forward (WhatsApp from your phone opens
  WhatsApp Desktop).
- **Quick toggles** redesigned as pills and rounds in your accent colour; a new Start mark; a new Settings window.
- Lighter when idle: Control Center and system readings slow down while the dock is tucked away.

## What's new in 0.4

- **Claude numbers that match Claude.** Connect claude.ai once (Claude panel or Settings → Claude): you sign in inside a
  Ledge window, and Ledge reads the same 5-hour and weekly usage that claude.ai → Settings → Usage shows. Without it the
  bars are labelled as estimates (Claude Code's logs can't see chats in the Claude app).
- **The dock comes up over Chrome and other maximized apps.** Touch the bottom edge, or press **Alt + `** anywhere.
- **Do not disturb**, in the clock panel and Settings. With it off, banners slide away after 4 seconds.
- **Background apps** (the old tray "notch"): their icons live in the clock panel. Click, double-click or right-click them
  exactly as in the Windows tray.
- **Full calendar**: the expand button on the clock panel's calendar opens a month view with categories (renewals, payouts,
  events, all day, due dates, Claude limit resets) and lets you add your own events, once, monthly or yearly.
- **Flip clock** on the dock, the **real WhatsApp icon**, and a **Charging** banner when you plug in.
- **Appearance**: glass opacity, tint, frost and accent colour (Settings → Appearance).
- **Lighter**: the dock stops painting while it's tucked away, and the glass is blurred once instead of every frame.

## What's new in 0.3

- **Auto-hide.** The dock slides away and frees the whole screen; touch the bottom edge and it slides back. It stays up
  while a panel is open or you're dragging. Turn it off in Settings → Dock.
- **Rearrange everything.** Drag any widget, or any pinned app, along the dock. Settings → Dock has the same order with
  up/down buttons.
- **Phone widget.** Your phone's battery (as it reports over Bluetooth), its wallpaper from Phone Link, and a red badge
  for new phone notifications. The panel also shows the battery of other connected Bluetooth devices.
- **Claude limits on the dock.** Both the 5-hour and weekly bars, with reset times. Live plan limits are on by default.
- **The Windows taskbar stays hidden** on every monitor, and is put back whenever Ledge quits.

## What's in 0.2

**The dock** floats above a reserved strip (a real Windows AppBar, so maximized windows stop above it). Its frosted
glass is your actual wallpaper, blurred, so corners stay round and smooth. It sizes itself to its content and drops
optional widgets one at a time when the screen is too narrow.

| Widget | Source |
| --- | --- |
| Claude session + weekly bars (live, shimmering while you work) | Claude Code's logs; optionally Anthropic's plan limits |
| Apps (pins imported from Windows, running dots, window cycling) | Windows |
| Now playing — art, accent colour, progress, controls | Windows media sessions (Spotify, browsers…) |
| Next event | Secret iCal links (Google, Outlook, iCloud) |
| WhatsApp — unread count and last sender | WhatsApp Desktop or WhatsApp mirrored by Phone Link |
| RennSquare — total value, day change, per-fund bars | `RennSquare Investments\data\dashboard\live.json` (read-only) |
| Phone — battery, wallpaper, unread badge | Bluetooth hands-free battery; Phone Link's wallpaper copy |
| CPU / RAM, battery ring | Win32 |
| Status (Wi-Fi strength, Bluetooth, volume) → Control Center | Ledge's own engine |
| Clock tile (time, date, temperature) → notification center + calendar | — |

**Panels** (real acrylic glass, close when you click elsewhere):

- **Control Center** — Wi-Fi (scan, connect with password, disconnect, forget), Bluetooth (paired devices, connect /
  disconnect headphones and speakers), flight mode, energy saver, night light, brightness, volume, sound output, battery,
  CPU/RAM with the apps using the most memory.
- **Notification center** — flip clock, weather, notifications with contact photos, month calendar, the day's agenda.
- **Media** — big artwork, seek bar, controls, output device.
- **Claude** — 5-hour and weekly bars with a live reset countdown, burn rate, most-used model, 7-day chart.
- **RennSquare** — all paper funds, Nifty comparison, urgent alerts.
- **WhatsApp** — unread messages; opens WhatsApp.
- **Apps** — search every installed app (right-click the Start button; a click opens Windows' own Start menu).

**Banners** — new notifications slide in top-right as glass banners, one at a time, like macOS. Turn on Windows' Do not
disturb so its own banners don't show too; notifications still arrive and Ledge still sees them.

## Privacy

Ledge has no account, analytics or telemetry, and nothing is sent to its author. Notifications, apps, battery, "Hey
Ledge" and your voice samples are handled on your PC. Ledge contacts only these services:

| Service | When | What it gets |
|---|---|---|
| [LRCLIB](https://lrclib.net) | You open the music player while something is playing | Title, artist and length of what's playing, to find lyrics. There's no switch to turn this off yet. |
| [Hugging Face](https://huggingface.co/privacy) | You turn voice on, once | A request for the speech, voice identity and meaning models. Each file is checked by hash |
| [Open-Meteo](https://open-meteo.com/en/terms) | You've typed a city for the weather | The city, then its coordinates |
| Your calendar links | You've added an iCal link | A request to that link |
| [claude.ai](https://www.anthropic.com/legal/privacy) | You've connected Claude | A short-lived hidden page asks for your usage. The session stays in Ledge's own web view profile; Ledge never sees your password |
| [chatgpt.com](https://openai.com/policies/privacy-policy/) | You've connected ChatGPT | A short-lived hidden page asks for your plan's limits. The session stays in Ledge's own web view profile; Ledge never sees your password or the page's access token |
| Google, claude.ai or Spotify | You say "search for…", "ask Claude…" or "play…" | The words you asked for, opened in your browser or in Spotify |
| [api.anthropic.com](https://www.anthropic.com/legal/privacy) | You've turned on **Live Claude plan limits** (off by default) | The sign-in Claude Code already saved. Ledge never stores, refreshes or sends it anywhere else |

As with any web request, each service also sees your IP address.

Number keys: Windows only lets a program take over Win + 1–9 with a keyboard hook. Ledge's looks for one thing, a number
key pressed while the Windows key is held, and passes every other key straight on. Nothing you type is stored, logged or
sent. Turning *Win + 1–9 opens dock apps* off in Settings removes the hook.

Voice: with "Hey Ledge" on, the microphone stays open and Ledge listens on your PC only. Sound is held in memory for a few
seconds and dropped. If you teach Ledge your voice, clips of you saying "Hey Ledge" are kept in `%APPDATA%\Ledge\voice`; *Forget* in Settings
deletes them. What Ledge heard as a command is written to `%APPDATA%\Ledge\voice.log` (up to 128 KB) for troubleshooting.

Glass: to bend the desktop into its rim, Ledge reads the pixels of a thin strip of screen around its own windows while they
are showing. They stay in memory for that one drawing and are never saved or sent.

Tray icons: Ledge keeps a hidden window that receives apps' tray icons and passes every message on to Explorer
unchanged, so Explorer's own tray stays complete.

## Run it

```bash
npm install
npm run voice:fetch   # once: the speech engine and models, checked by hash
npm run desktop
```

`npm run desktop:build` makes `src-tauri/target/release/bundle/nsis/Ledge_<version>_x64-setup.exe`. Installed builds start
at sign-in (Settings → Startup), which is what makes Ledge your taskbar. `npm run verify` type-checks, runs the Rust
tests and builds the UI. Hardware checks that only read (or write back the same brightness):
`cd src-tauri && cargo test --lib live_ -- --ignored --nocapture`.

## If the Windows taskbar ever goes missing

Ledge saves the taskbar's state before hiding it and restores it on quit, on a panic, and on the next launch after a
crash. Otherwise run `ledge --restore-taskbar`, or restart Windows Explorer from Task Manager.

## Known limits

- Primary monitor only (the dock and its panels show on your main display).
- Wi-Fi network names need Settings → Privacy → Location → "Let desktop apps access your location".
- Bluetooth connect/disconnect works for audio devices; other devices show their state. Pairing new devices opens Windows Settings.
- Energy saver can only switch on while on battery (that's how Windows' setting works).
- Night light is switched through Windows' own stored setting; Ledge backs it up first to `%APPDATA%\Ledge\nightlight-backup.bin`.
- Calendar: TZID times are read in this PC's time zone; "2nd Monday"-style rules show only the first occurrence.

## Code signing policy

**Ledge's releases aren't signed yet.** Ledge is applying to the [SignPath Foundation](https://signpath.org), which signs
open-source projects. If it's accepted, this will apply to every signed release:

- Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
  [SignPath Foundation](https://signpath.org). Windows will show SignPath Foundation as the publisher.
- Signed installers are built from this repository's source by [GitHub Actions](.github/workflows/release.yml), never on
  someone's own PC, and each release is approved by hand before it's signed.
- Committer, reviewer and approver: [Riyan Kothari](https://github.com/RiyanKothari).
- Privacy policy: [Privacy](#privacy).

## Licence

[MIT](LICENSE). The installer also carries ([notices](src-tauri/licenses/THIRD-PARTY.txt)) [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) and its wake-word model
(Apache-2.0), [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT) and the English
[Moonshine](https://github.com/moonshine-ai/moonshine) speech model (MIT). Turning voice on downloads NVIDIA's
[Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) and the
[WeSpeaker](https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM) voice identity model (both CC BY 4.0, converted to ONNX), and
[all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2) (Apache-2.0).
