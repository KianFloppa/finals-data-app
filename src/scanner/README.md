# The scoreboard scanner

Everything lobby ranks does with your screen is in this folder, about 2,000 lines of Rust with the tests. Plain-words version with
pictures of the steps: https://finals-data.app/app/scanner/

| File | Does |
|---|---|
| `scan.rs` | when a picture is taken, which rows are read, looking the names up, what the panel shows |
| `title.rs` | the mode: the big line at the top left of the scoreboard |
| `reader.rs` | pixels to text, in plain Rust (no library, no download) |
| `modes.rs` | which modes can be played right now, from the site's list |

## What happens when you hold the scoreboard key

1. **Is it the time for it?** Lobby ranks is switched on, THE FINALS is the window in front, and the key is down. Otherwise no picture is taken.
2. **One picture of the screen**, asked from the system like a screenshot tool does (Windows: GDI `BitBlt`; Linux: KWin's screenshot service or X11). It stays
   in memory and is thrown away after reading. It is never saved and never sent.
3. **The mode** is read from the title ("TEAM DEATHMATCH"). If it can't be read, the app guesses from the leaderboards the players are on,
   only among modes that are in the game today, and marks the guess with a "?".
4. **The names** are read as whole Embark IDs (name and #1234). Half a name never counts.
5. **Looking up** happens on your computer, in the public top 10,000 lists the app has already downloaded.
6. **While the key stays down** a new picture every 0.4 s is only compared with the last one. Only rows that changed are read again.

## What it never does

No reading of the game's memory or files for this, no code in the game, no network traffic of the game, no key presses or mouse moves. Search this folder
for `OpenProcess`, `ReadProcessMemory`, `/proc/`, `SendInput` or `CreateRemoteThread`: there is nothing. The only game file the scanner opens is the
key bindings file, to know which key opens your scoreboard (`scoreboard_binding` in `scan.rs`), and it looks at the date of `DialogueHistory.sav` to know that a match is over.

## Text it saves

`lobby-ranks-last.txt` in the app's data folder: the text of the last reading, replaced every time, only on your computer. It is there to find mistakes.

## It may only get better

`cargo test` checks 18 real titles (`tools/reader/titles.pgm`, no names in it). `bench_all` reads 15 real scoreboards with 156 players and
counts them. Those pictures show other players' names, so they are not public. `release.sh` stops when a version finds fewer
players or modes than the best one before it, or anybody who is not there.

| Version | Players found | Wrong players | Mode right | Somebody leaves, key held |
|---|---|---|---|---|
| 1.16.0 | 152 of 156 | 0 | guessed | everything read again |
| 1.17.0 | 156 of 156 | 0 | 15 of 15 | only that row: about 40 times less work |

The same 156 of 156 at 1920 x 1080, 2560 x 1440, 3840 x 2160 and 3440 x 1440 (the other sizes made from the same 2560 x 1440 pictures, 2027-01-01).

Found a mistake? Please open an issue with what the panel showed and the mode you played: https://github.com/KianFloppa/finals-data-app/issues
