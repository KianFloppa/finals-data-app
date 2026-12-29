# FINALS-DATA for PC

A free app for **Windows and Linux** that puts ranks right over THE FINALS. Hold your scoreboard key and a small panel
shows where everyone in your lobby ranks, in the mode you play or their best other mode (lobby ranks, off by default).
A few minutes after each match a pop-up shows your own new rank, how many places you moved, your score change and
promotions, with a sound you pick. One OBS link puts the same pop-ups on stream at the same second. The app window is the
[FINALS-DATA](https://finals-data.app) site itself, so leaderboards, weapons and your profile are in the same app.
Written in Rust.

**Download: https://finals-data.app/app/** (one file, no installer, updates by itself if you allow it)

## Features

- **Rank pop-ups for every mode** you are on (Ranked, Team Deathmatch, Blast Off, PowerShift, Quick Cash, World Tour and
  the rest): new rank, places up or down, points, promotions and demotions, entering or dropping out of the top 10,000.
  By default a pop-up comes when your points change because you played. "Every time my rank changes" (off by default)
  also shows rank changes caused by other players, with a minimum number of places. Each mode can be switched off.
- **Your rank when the game starts**, and a **session summary** when it closes (score and rank change on every board).
- **9 sounds** (separate ones for climbs and drops) or **your own sound file** (mp3, ogg, wav), volume, position
  (5 spots), size and how long a pop-up stays. Every section has a Reset button, plus "reset all" (keeps your player).
- **The whole FINALS-DATA site** in the window, always the newest version, with the overlay settings on its PC App page.
  "This is me" on a player page also sets the name the overlay watches.
- **Game settings tab:** THE FINALS' own menu settings (window mode, resolution, frame rate limit, VSync, Anti-Lag 2,
  the upscaler and its quality, every quality setting, RTX Global Illumination, mouse smoothing and more) and a Comp preset, in its settings file, GameUserSettings.ini. A backup before every save,
  Undo, a lock so the game can't overwrite your values, and your own saved set to put back after a patch resets it. The
  game reads the file only when it starts; nothing touches the running game, and Engine.ini is never changed. Same editor
  as Floppa Boost (its `src/finals_settings.rs` is the original). Linux: found inside the Steam Proton prefix (app 2073850).
  Upscaler names change between versions of the game, so only known words and words the game itself wrote are offered
  (`words.txt` next to the backups). Linux with an AMD card: the page explains how to check FSR 4; the app never changes
  Steam or Proton itself, on FloppaOS it opens FloppaOS's AMD graphics page.
- **Stream overlay for OBS:** the app serves the FINALS-DATA site's own overlay on `http://127.0.0.1:47392/overlay/w/` (this
  computer only): rank card, session numbers (since the app started, or "start a new session"), a rank-change banner with
  your pop-up sound, a goal bar (next league, Ruby cut-off, or an RS goal) and a ticker through every mode. Build the link at
  https://finals-data.app/overlay/ (the page works without the app too, then it reads the public API every 2 min).
- **Your pop-ups on stream (1.0.8):** OBS Game Capture only records the game, never the pop-up window. The Browser Source
  `http://127.0.0.1:47392/popups` (as big as the OBS canvas, above the game) shows exactly the same pop-ups: the app
  pushes each one through `/events` (server-sent events) the moment it shows it on screen, and the page draws it with the
  pop-up window's own code, in the same corner and at the same size relative to the screen. `?sound=1` plays the sound
  in OBS too (off by default: desktop audio already records it). `/events` also tells the site's widgets when the rank
  data changed, so the banner no longer waits for its 3 s check. The page connects with its size (`/events?w=&h=`), so
  the Overlay page checks the OBS setup live (1.0.9): not connected, wrong size (OBS starts at 800 x 600), or right.
  Since 1.0.21 the copy is exact: the app sends where its pop-up window and lobby panel window sit on the screen, and
  the page rebuilds the screen (scaled to the source) with both windows at those places and sizes, each with its own
  size setting (before, one page zoom for both and guessed margins could put the copy elsewhere, and the pop-up size
  changed the panel). Events carry numbers: a source that reconnects gets what it missed in the last 15 s (a lost
  "hide the panel" kept the panel on stream for up to a minute), and a window the app hides at once (settings changed)
  goes from the stream too.
- **Ping test (1.1.0):** your ping, jitter and packet loss to all 20 THE FINALS server regions (Europe, North America,
  South America, Asia, the Middle East and Oceania), on the site's Ping Test page in the app. The app sends the same tiny
  UDP packet the game uses to measure regions (to port 7600 on each region's ping endpoints), 4 times to up to 3
  endpoints per region, only when you press the button. The endpoint list comes from the site (`/data/ping-servers.json`)
  so it can change without an update; a copy is built in. Probe format and first list: FinalsPing (MIT, see License).
- **Help the server status page (1.2.0, off by default):** once switched on, the app runs the same ping test every 10
  minutes while THE FINALS runs (and after each test you start) and sends per region the ping, lost tries and which
  endpoints answered, plus the app version, to the public status page (https://finals-data.app/servers/). No
  name, no Embark ID; the service keeps only the country Cloudflare sees, never the IP. The endpoint list now comes from
  the status service first (`/v1/ping/servers`), so endpoints other players found answering are tried first.
- **Server warnings (1.3.0, off by default):** pick the regions you play on (app settings, Warnings). While THE FINALS
  runs, the app reads the public server status every 5 minutes and shows a pop-up when a picked region is Failing there,
  and one when it answers normally again. It only reads the status page's numbers; nothing is sent.
- **Season end reminders (1.3.0):** a pop-up 7 days and 1 day before the season ends, with how far you are from the Ruby
  cut-off. Says "estimate" until Embark announces the end date (the date comes from the site's seasons.json).
- **Tray menu (1.3.0):** Server status, Ping test and Game settings open those pages, and "Pause pop-ups for 1 hour"
  turns pop-ups back on by itself (also after a restart).
- **"THE FINALS detected" pop-up** when the game starts (also says whether lobby ranks is on, and whether the game settings
  are as you saved them).
- **A quiet sign of life (1.12.0):** every 15 minutes in the game a tiny see-through "FINALS-DATA is running" for 3 seconds, without a sound.
  The time can be changed (5 to 120 minutes), and it can be switched off.
- **Keybinds (1.8.0):** the Game settings tab lists the keys you changed in THE FINALS and saves them under names (Light, Heavy, ...),
  to switch between them or to get them back after a reset. The key file
  (`EmbarkSaveGameClientKeyBindings.sav`) is only touched while the game is closed, with a backup and Undo. Since 1.16.0 single keys can be
  changed too, for every action whose name the game itself has written once (the app notes them), and only if the whole file is understood
  byte for byte.
- **The app over the game (1.10.0):** Ctrl+Shift+F10 (or keys you choose) puts the whole app over THE FINALS, the same key, Esc or a click
  on the game takes you back. **Ctrl+Shift+F11** opens 2D aim training there (https://finals-data.app/aim/) for the time in the queue. It is
  a normal window of its own that has the mouse and keyboard while it is open, like after Alt+Tab; the game gets no input from it.
- **Ctrl+Shift+F9** (or keys you choose) shows your rank as a pop-up anywhere, also in game (can be switched off).
- **Your own top bar:** pin any page from the menu (up to 8); in the app the defaults also include Overlay and Game settings.
- **Backup and Restore:** profile, favorites, top bar, music, loadout and the overlay settings in one small file or code,
  restore it on the site, in another browser or in the app. No account.
- **Lobby ranks (experimental, off by default):** hold your scoreboard key on the match scoreboard and a panel shows
  the players in your lobby who are in a top 10,000: their rank in the mode you choose (Auto, since 1.0.19: the board most players in the lobby
  are on, since matchmaking puts players of one mode together), or their best other mode, with their Ranked league as an extra line. Every mode's board of this season is
  read in the background (about 0.5 MB each, every 20 minutes, only while the game runs and lobby ranks is on). Only whole Embark IDs (name and
  #1234) count, only on a real match scoreboard; the key comes from the game's own key bindings file (Tab if unchanged,
  Windows). Every reading is written to the log, and a problem shows as a pop-up. It works while pop-ups are paused.
  Since 1.0.18 the panel follows the key: it fades in when the key goes down (the last reading of the match at once,
  a newer one right after, at most every 4 s) and fades out when the key is let go. The app's own windows are blanked
  out of the screen picture, so it never reads its own panel or pop-ups.
  The reader returns the scoreboard in pieces (the greyed #1234 apart from the name), so the rows are put back
  together by their position on the screen. The last reading's text stays in `lobby-ranks-last.txt` next to the log
  (this computer only, replaced on every reading) so a misread can be checked.
  Since 1.0.19: rows with stats but no name (short names next to the platform icons were sometimes skipped) get a
  second look at the name column alone, twice as big; names of only numbers ("44#1622") are found; event boards with
  their own names (like Örf) are not counted as a mode. The panel shows at once and fills in after the second look.
  In the menus the panel stays away: the last panel is dropped once the match is over (the game saves
  DialogueHistory.sav when a match ends; only that file's date is read), and if two readings in a row show no
  scoreboard, a panel that is up fades out.
- **Tray icon:** open, show my rank now, overlay settings, pause pop-ups, quit. Start with the computer (optional).
  Only one copy runs at a time.
- **Your player, checked:** type a few letters and pick yourself from the suggestions; the full Embark name is saved and
  the settings show the Steam, PlayStation and Xbox names and club Embark lists for it, so a wrong pick is easy to spot.
  The app and the site's "Me" profile always hold the same player.
- **Self-update:** asked for at the first start (since 1.8.1). With No the app never looks for updates; Check for updates in the settings shows
  what is new, and a second click installs it. Checked against a SHA-256 before anything is replaced. Since 1.0.12 the app checks the moment it
  starts and installs before any window opens (a second or two; slow internet: it opens after 4 s anyway). Later
  updates install by themselves when only the tray is left and THE FINALS is closed; Update or Check for updates in the
  tray menu installs at once, also while the game runs (the game is a separate program and never notices).

## How it gets the data

Embark publishes the top 10,000 of every THE FINALS leaderboard at `id.embark.games/the-finals/leaderboards`. Embark
rebuilds those pages every few minutes, but the numbers on them change much less often: most boards about once an hour,
right after the full hour (measured 2026-12-14). Since 1.0.20 the app asks FINALS-DATA's small update list
(`/v1/boards`, a few KB, every 2 minutes while it watches) when Embark really updated each board, and downloads a board
(about 0.5 MB) only when it has new numbers, plus one safety look every 30 minutes. Older copies that another Embark
server still serves are skipped, so a rank never jumps back. Without the list the app reads each board right after
Embark's next page rebuild, as before. Everything runs only while the game is running. That is also why a pop-up comes
a while after a match, not right away: the numbers arrive with Embark's next update. The settings page shows when that
is expected. Only players in a board's top 10,000 can be shown; that is all Embark makes public.

## Is it allowed?

Embark's [Ban & Enforcement Policy](https://id.embark.games/the-finals/support/faq/200-ban-enforcement-policy) (last updated 2026-07-08, checked
2026-12-20) bans cheats and third-party tools that affect gameplay, and warns that external software that interacts with
the game, even unintentionally, may trigger anti-cheat violations. Its [System Integrity Violation](https://id.embark.games/the-finals/support/faq/78-system-integrity-violation)
page advises closing custom overlays and other non-essential tools when an anti-cheat message appears. (The older
Anti-Cheat FAQ and Fair Play Guidelines pages, which said overlays may be allowed if they do not alter gameplay, are no
longer online.) The rank pop-ups show only your own public leaderboard rank after matches,
in a separate window, and change nothing in the game. **Lobby ranks** shows other players' ranks during a match, which
Embark could see as an advantage, so it is off by default and marked experimental. No app can promise zero risk:
Embark has the final word on what is fair.

## Why anti-cheat has nothing to detect

The pop-up is a separate, see-through, always-on-top window. It never takes focus and every click goes through it.
The app over the game (1.10.0) is a normal window that does take the focus, only when you press its key; closing it brings the window from
before back to the front (`SetForegroundWindow`, what Alt+Tab does).

| What cheats do | FINALS-DATA for PC |
|---|---|
| Inject a DLL into the game | No |
| Read or write game memory | No |
| Hook DirectX, Vulkan or OpenGL | No |
| Hook keyboard or mouse input (low-level hooks) | No. The three hotkeys (Ctrl+Shift+F9, F10 and F11, or keys you choose) use the normal `RegisterHotKey` API (XGrabKey on Linux) |
| Open a handle to the game process | No. It only checks the process list for THE FINALS (`Discovery-e.exe` / `Discovery-d.exe`, and the `Discovery.exe` launcher), like a launcher does |
| Watch the game's network traffic | No. To learn when a match starts and ends it reads the system's port table (which UDP ports the game has open, like `netstat` shows) and the times of the game's save files. Never the traffic, never the game's memory (1.0.10, log only) |
| Send fake input | No |
| Change game files | Only the player's own settings, when a button is pressed: `GameUserSettings.ini` (the game's menu settings) and, while the game is closed, the player's keys: a changed key or a whole copy of the key file the game itself wrote. Never a file of the installed game |
| Send packets to the game's servers | Only the optional ping test: the game's tiny region-ping packet (UDP port 7600) to each region's ping endpoints, only when you press the button or, with "Help the server status page" switched on, every 10 minutes while the game runs. Never to your match server, never part of the game's own traffic |
| Open a network port | Only `127.0.0.1:47392` for the OBS overlay (this computer only, GET only, refuses other Host names, can be switched off) |
| Read the screen | Only the optional lobby ranks: one normal screenshot of the middle of the screen while Tab is held, at most every 10 seconds, read by the app itself (`src/reader.rs`), on this computer. Nothing is saved or sent anywhere |

The Tab key is read with `GetAsyncKeyState` (the same way push-to-talk keys work), only while lobby ranks is on and the
game is in front.

The pop-ups show over **Windowed Fullscreen** (borderless). Exclusive fullscreen can hide every overlay.

## Light on your PC

- 0 % CPU while waiting. The game check runs every 10 seconds and takes about a millisecond.
- No web view runs until you open the window or the game starts. Closing the window frees its web view, and the
  pop-up window stays hidden between pop-ups.
- No network traffic while the game is closed.

## Requirements

- **Windows 10 or 11** with the WebView2 runtime (part of Windows 11 and of updated Windows 10). The app is not code-signed
  yet, so Windows may warn that it is new: More info, then Run anyway.
- **Linux** (x86_64, glibc 2.35+: Ubuntu 22.04+, Debian 12+, Fedora, Arch, SteamOS desktop mode) with WebKitGTK 4.1
  (`libwebkit2gtk-4.1-0`). Make the file runnable (`chmod +x FinalsData-linux-x86_64`) and start it; on its first start it
  adds itself to your app menu. Tray icon: built in (GNOME needs its AppIndicator extension); the
  desktop draws its menu. Lobby ranks on Linux: X11, or
  KDE Plasma on Wayland. On Wayland the app draws its windows through Xwayland; the pop-ups place
  themselves (X11 override redirect), above a fullscreen game and at the desktop's scale.
  On the Steam Deck, overlays show in desktop mode, not in Game Mode.

## Build

Everything builds on Linux, the Windows exe too:

```
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin cargo-zigbuild
pip install ziglang
sudo apt install libwebkit2gtk-4.1-dev
cargo test
./release.sh "what changed"      # OUT=<folder> to choose where the files go
```

- Windows: `cargo xwin build --release --target x86_64-pc-windows-msvc`. The WebView2 loader and the C runtime are built in,
  so it is one exe without DLLs.
- Linux: `cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.35`, so one file runs on older distributions too.
- Debug builds can show a local copy of the site (`FD_SITE=http://127.0.0.1:8765`), open a page first (`FD_PATH=/app/`)
  and show test pop-ups (`FD_DEMO=1`). Under `Xvfb`, a program named `Discovery-e.exe` (a copy of `sleep`, or of python3 with `PYTHONHOME` set when it should open ports) acts as the game.

| File | What |
|---|---|
| `src/main.rs` | windows, tray, messages between the site and the app, single instance |
| `src/watch.rs` | rank watcher: reads the boards after each refresh, works out the pop-ups (`change_toast`, unit tested) |
| `src/embark.rs` | reads Embark's board pages, finds a player by Embark, Steam, PlayStation or Xbox name |
| `src/overlay.rs`, `assets/overlay.html` | the pop-up and the lobby panel (local page, strict CSP, outside text only as plain text) |
| `src/reader.rs` | our own text reader for the scoreboard, the same on Windows and Linux (how it was trained: `tools/reader`) |
| `src/scan.rs` | lobby ranks: screenshot, name matching (unit tested, folds 0/o, 1/l/i, 5/s mix-ups) |
| `src/system.rs` | game running and in front, Tab key, start with the computer, open links, Linux app menu entry |
| `src/update.rs` | self-update (at start before any window, then every 30 min) |
| `src/log.rs` | small log file (`log.txt` in the app's data folder, under 200 KB) |
| `src/stream.rs` | stream overlay server on 127.0.0.1:47392: `/state.json`, `/popups` + `/events` (pop-ups pushed to OBS), the site's overlay files and board cut-offs (cached), your sounds |
| `src/keybinds.rs` | the game's changed keys: list, named copies, switch, undo |
| `src/signals.rs` | match signals while the game runs (long-lived UDP ports of the game, save file writes), written to the log |
| `assets/popups-bridge.js` | the part of `/popups` that receives the pushed pop-ups and draws them at the screen's size |
| `src/game_settings.rs` | Game settings tab: GameUserSettings.ini editor, backups, lock, my settings (from Floppa Boost) |
| `src/ping.rs`, `assets/ping-servers.json` | ping test: region ping over the game's QLKN packet (UDP 7600), `--ping-test` prints it without a window |
| `src/settings.rs` | settings: Windows `%APPDATA%\FINALS DATA\settings.json`, Linux `~/.config/finals-data/settings.json` |

Messages from the site are only accepted from pages on `https://finals-data.app`, and every setting is checked and
clamped. Links to other sites open in your normal browser.

## License

The code is MIT licensed (see `LICENSE`). Not covered by it:

- `assets/leagues/`: THE FINALS league icons, which belong to Embark Studios. They are used here only to show leagues, as on
  the FINALS-DATA site.
- `assets/sounds/`: Android Open Source Project notification sounds, Apache License 2.0 (see `assets/sounds/CREDITS.md`).
- `assets/fonts/`: Inter and Barlow Condensed, SIL Open Font License (license files next to them).
- The ping test's probe format and its first endpoint list come from FinalsPing (https://github.com/thba7/FinalsPing),
  MIT License, Copyright (c) 2026 FinalsPing contributors. The regions of the endpoints come from Google Cloud's
  published IP ranges.

Fan project by [KianFloppa](https://kianfloppa.pages.dev). Not affiliated with or endorsed by Embark Studios.
THE FINALS is a trademark of Embark Studios AB.
