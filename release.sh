#!/usr/bin/env bash
# Builds FINALS-DATA for PC (Windows + Linux) and puts the files with version.json into the FINALS-DATA
# site's app folder (default ../thefinals-data/site/app, or set OUT=...), which Cloudflare Pages serves at
# https://finals-data.app/app/.
# Every installed copy updates itself from there (never while THE FINALS is running).
# Usage: ./release.sh "what changed, in plain words"
# Needs (once): rustup target add x86_64-pc-windows-msvc; cargo install cargo-xwin cargo-zigbuild; pip install ziglang;
#               apt install libwebkit2gtk-4.1-dev
set -euo pipefail
cd "$(dirname "$0")"
# The scanner may only get better: 15 real scoreboards (private, they show other players' names) must give at least the best result so far
B=${BENCH:-../thefinals-data/app/bench}
if [ -d "$B" ]; then
  T=$(mktemp -d)
  python3 - "$B" "$T" <<'PY'
import json, os, shutil, sys
from PIL import Image
b, t = sys.argv[1:3]
shots = json.load(open(os.path.join(b, "truth.json")))
for s in shots:
    Image.open(os.path.join(b, s["file"])).convert("RGB").save(os.path.join(t, s["file"][:-4] + ".ppm"))
    s["file"] = s["file"][:-4] + ".ppm"
json.dump(shots, open(os.path.join(t, "truth.json"), "w"))
shutil.copy(os.path.join(b, "best.txt"), t)
PY
  BENCH=$T cargo test --release bench_all -- --ignored --nocapture 2>/dev/null | grep -E "missed|players|test result" || true
  BENCH=$T cargo test --release --quiet bench_all -- --ignored >/dev/null 2>&1 || { echo "NOT RELEASED: the scanner is worse than before"; exit 1; }
  rm -rf "$T"
else
  echo "NOT RELEASED: the scanner test pictures are missing ($B)"; exit 1
fi
# FROM=<folder>: takes FinalsData.exe and FinalsData-linux-x86_64 from there (built by .github/workflows/build.yml) instead of building
if [ -z "${FROM:-}" ]; then
  cargo test --release --quiet
  # Windows: MSVC target (WebView2 loader built in, C runtime built in): one exe, no DLLs
  cargo xwin build --release --target x86_64-pc-windows-msvc
  # Linux: glibc 2.35 and newer (Ubuntu 22.04+, Debian 12+, Fedora, Arch, SteamOS); GTK/WebKitGTK load at run time
  cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.35
  FROM=$(mktemp -d)
  cp target/x86_64-pc-windows-msvc/release/FinalsData.exe "$FROM/"
  cp target/x86_64-unknown-linux-gnu/release/FinalsData "$FROM/FinalsData-linux-x86_64"
fi
VER=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OUT=${OUT:-../thefinals-data/site/app}
mkdir -p "$OUT"
cp "$FROM/FinalsData.exe" "$FROM/FinalsData-linux-x86_64" "$OUT/"
python3 - "$VER" "${1:-}" "$OUT" <<'PY'
import hashlib, json, sys, os, datetime
ver, notes, out = sys.argv[1:4]
sha = lambda f: hashlib.sha256(open(os.path.join(out, f), "rb").read()).hexdigest()
date = datetime.datetime.now(datetime.timezone(datetime.timedelta(hours=1))).strftime("%Y-%m-%d")
json.dump({"version": ver, "date": date, "notes": notes,
           "windows": {"file": "FinalsData.exe", "sha256": sha("FinalsData.exe"), "size": os.path.getsize(os.path.join(out, "FinalsData.exe"))},
           "linux": {"file": "FinalsData-linux-x86_64", "sha256": sha("FinalsData-linux-x86_64"), "size": os.path.getsize(os.path.join(out, "FinalsData-linux-x86_64"))}},
          open(os.path.join(out, "version.json"), "w"), indent=2)
print("version.json", ver, date)
PY
echo "released $VER into $OUT"
