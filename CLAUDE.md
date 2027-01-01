# Claude instructions for finals-data-app

FINALS DATA for PC (Rust, Windows + Linux). Public, MIT. Read README.md first.
- This repo is the source of truth for the app. The download files live in the private `KianFloppa/thefinals-data` repo
  under `site/app/`: `OUT=../thefinals-data/site/app ./release.sh "notes"`, then commit and push that repo (git pull first).
- Bump `version` in Cargo.toml and FILEVERSION/PRODUCTVERSION in assets/app.rc with every release.
- With every release add a plain-words entry to `site/data/app-changelog.json` in the thefinals-data repo (shown on /updates/app/).
- Build and test in the cloud only (cargo-xwin for Windows, cargo-zigbuild for Linux, Xvfb for runs), never on Kian's PC.
- No emoji or symbol glyphs in any UI text. Outside text (names, server answers) only as plain text (textContent).
- The app must never touch the game: no injection, no memory reading, no input hooks. Keep the anti-cheat table in README.md true.
- The app's settings UI is part of the FINALS DATA site (`site/pages.js`, viewAppSettings), not of this repo.
- Before every release with changes to overlay.rs, wry, GTK or WebKit: `gh workflow run arch-check.yml` (the pop-ups with the newest WebKit of Arch, two
  minutes). It must say ok. Kian's PC is newer than the Ubuntu here: 1.15.0 showed nothing there for hours (2026-12-27).
- The scanner (lobby ranks) lives in `src/scanner/` and is public on purpose: keep its README true and the code easy to read. Never trade accuracy for speed:
  `release.sh` runs `bench_all` on 15 real scoreboards (private: `thefinals-data/app/bench`) and stops when a version is worse than `best.txt` there.
  Found a new mistake? Add the screenshot and its truth there first, then fix it, then raise `best.txt`. Kian's game screenshots are in Steam's folder
  (`~/.local/share/Steam/userdata/<id>/760/remote/2073850/screenshots`), not in Pictures.
- Which modes exist comes from the site's `data/modes.json` (status, dates, `shown`): update it there when a mode starts or ends, no app release needed.
