#!/bin/bash
# Does everything over the game stay with the game? A pretend full screen game, another program, and the debug build of the app, on a pretend
# screen with openbox (KDE's Wayland part crashes without a graphics card). Ubuntu: openbox xdotool x11-utils python3-tk dbus-x11 xvfb imagemagick
# Usage: over-check.sh <debug build> <empty folder for the pictures>
PY=$(for p in /usr/bin/python3 /usr/bin/python3.*[0-9]; do "$p" -c "import tkinter" 2>/dev/null && echo "$p" && break; done); export PY
set -u; APP=$(realpath "$1"); W=$(realpath "$2"); export APP W; mkdir -p "$W/home"
cp "$(readlink -f "$PY")" "$W/Discovery.exe"   # the app finds the game by its program's name
cat > "$W/win.py" <<'P'
import sys, tkinter
n,c,f=sys.argv[1:4]; w=tkinter.Tk(className=n); w.title(n); w.configure(bg=c)
w.attributes("-fullscreen",True) if f=="1" else w.geometry("900x500+300+250"); w.mainloop()
P
cat > "$W/in.sh" <<'I'
export DISPLAY=:9 HOME=$W/home XDG_RUNTIME_DIR=$W/run; mkdir -p -m700 $W/run; unset WAYLAND_DISPLAY
openbox >/dev/null 2>&1 & sleep 1
PYTHONHOME=/usr $W/Discovery.exe $W/win.py steam_app_2073850 '#204060' 1 2>$W/game.txt & sleep 2
printf '%s\n' '14000 {"t":"gametoast"}' '2500 {"t":"overkey"}' '17500 {"t":"gametoast"}' > $W/script
FD_SCRIPT=$W/script "$APP" --tray >$W/app.txt 2>&1 & A=$!; t=$(date +%s)
at() { while [ $(($(date +%s)-t)) -lt $1 ]; do sleep .1; done; }
seen() { for n in "FINALS-DATA overlay" "FINALS-DATA over the game"; do for i in $(xdotool search --name "^$n\$" 2>/dev/null); do xwininfo -id $i | grep -q IsViewable && echo -n "[$n] "; done; done; echo; }
act() { xdotool getactivewindow getwindowname 2>&1; }
pic() { import -window root $W/$1.png; }
at 15; pic 1; echo "1 in the game: $(seen) active $(act)"
at 19; pic 2; echo "2 app over the game: $(seen) active $(act)"; for i in $(xdotool search --name "^FINALS-DATA over the game\$"); do xprop -id $i WM_TRANSIENT_FOR; done
$PY $W/win.py other '#603020' 0 & o=$!; at 26; xdotool search --class '^other$' windowactivate 2>/dev/null; at 28; pic 3; echo "3 other program: $(seen) active $(act)"
at 37; pic 4; echo "4 pop-up comes meanwhile: $(seen)"
kill $o; sleep .5; xdotool search --class steam_app_2073850 windowactivate; sleep 1.5; pic 5; echo "5 back: $(seen) active $(act)"
kill $A
I
Xvfb :9 -screen 0 1920x1080x24 >/dev/null 2>&1 & X=$!; sleep 1; timeout 70 dbus-run-session bash "$W/in.sh" 2>/dev/null | tee "$W/said.txt"; kill $X
bad=0; ok() { echo "ok $1"; }; no() { echo "FAIL $1"; bad=1; }
grep -q '^2 .*over the game\]' "$W/said.txt" && grep -q 'TRANSIENT.*0x' "$W/said.txt" && ok "opens over the game, as a part of it" || no "opens over the game, as a part of it"
grep -q '^3 .*\[' "$W/said.txt" && no "gone in other programs" || ok "gone in other programs"
grep -q '^4 .*\[' "$W/said.txt" && no "a new pop-up waits" || ok "a new pop-up waits"
grep -q '^5 .*overlay\]' "$W/said.txt" && ok "and shows when the game is back" || no "and shows when the game is back"
exit $bad
