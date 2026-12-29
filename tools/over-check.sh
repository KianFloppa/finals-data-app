#!/bin/bash
# Does everything over the game stay with the game? In a real KWin with a taskbar and a pretend full screen game (Arch container, as over-check.yml).
# Usage: over-check.sh <debug build of the app>
pacman -Syu --noconfirm --needed webkit2gtk-4.1 libayatana-appindicator kwin plasma-desktop plasma-workspace xorg-xwayland xorg-xprop xorg-xauth qt6-wayland breeze xorg-xwininfo xdotool tk python spectacle glib2 dbus imagemagick mesa noto-fonts procps-ng gst-plugins-good >/tmp/p.log 2>&1 || { tail -5 /tmp/p.log; exit 1; }
mkdir -p /tmp/.X11-unix; chmod 1777 /tmp/.X11-unix; useradd -m b; cp "$1" /home/b/FinalsData; chmod 755 /home/b/FinalsData; mkdir -p /out; chmod 777 /out
cat > /home/b/win.py <<'P'
import sys, tkinter
name, color, full = sys.argv[1:4]
w = tkinter.Tk(className=name); w.title(name); w.configure(bg=color)
if full == "1": w.attributes("-fullscreen", True)
else: w.geometry("900x500+300+250")
w.mainloop()
P
# the app finds the game by its program's name
cp /usr/bin/python3 /home/b/Discovery.exe; chmod 755 /home/b/Discovery.exe
cat > /home/b/in.sh <<'I'
echo "display ${DISPLAY-none} ${WAYLAND_DISPLAY-none} ${XAUTHORITY-none} $(ls /tmp/.X11-unix)"; xprop -root -spy >/dev/null 2>&1 &
plasmashell >/dev/null 2>&1 & sleep 12
PYTHONHOME=/usr /home/b/Discovery.exe /home/b/win.py steam_app_2073850 '#204060' 1 >/out/game.txt 2>&1 & sleep 4
cat > $HOME/script <<'S'
14000 {"t":"gametoast"}
2500 {"t":"overkey"}
17500 {"t":"gametoast"}
S
FD_SCRIPT=$HOME/script /home/b/FinalsData --tray >/out/app.txt 2>&1 & t=$(date +%s)
at() { while [ $(($(date +%s) - t)) -lt $1 ]; do sleep .1; done; }
pic() { QT_QPA_PLATFORM=wayland QT_QUICK_BACKEND=software timeout 15 spectacle -b -n -f -o /out/$1.png 2>/out/spectacle.txt; }
seen() { for n in "FINALS-DATA overlay" "FINALS-DATA over the game"; do for i in $(xdotool search --name "^$n\$" 2>/dev/null); do xwininfo -id $i | grep -q IsViewable && echo -n "[$n] "; done; done; echo; }
at 15; pic 1-toast; echo "1 in the game, pop-up: $(seen)"
at 19; pic 2-over; echo "2 app over the game: $(seen) active $(xdotool getactivewindow getwindowname 2>&1)"; xprop -root _NET_CLIENT_LIST 2>&1 | head -2
/usr/bin/python3 /home/b/win.py other '#603020' 0 & o=$!; sleep .5; xdotool search --class '^other$' windowactivate; at 26; pic 3-other; echo "3 another program in front: $(seen) active $(xdotool getactivewindow getwindowname)"
at 36; pic 4-waits; echo "4 a pop-up comes meanwhile: $(seen)"
kill $o; xdotool search --class steam_app_2073850 windowactivate; sleep 2; pic 5-back; echo "5 back in the game: $(seen)"
I
runuser -u b -- env XDG_RUNTIME_DIR=/tmp/run HOME=/tmp/home XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland LIBGL_ALWAYS_SOFTWARE=1 KWIN_COMPOSE=Q bash -c 'mkdir -p -m 700 $XDG_RUNTIME_DIR $HOME; dbus-run-session -- timeout 110 kwin_wayland --virtual --width 1920 --height 1080 --xwayland --no-lockscreen --exit-with-session "bash /home/b/in.sh" 2>/out/kwin.txt' | tee /out/said.txt
grep -aviE 'libinput|^$' /out/kwin.txt | sort | uniq -c | sort -rn | head -25 | cut -c1-220; grep -v dbus /out/kwin.txt | grep -i 'xwayland\|xauth\|X11' | head -8; tail -5 /out/spectacle.txt; coredumpctl --no-pager info 2>/dev/null | grep -m12 '#';  tail -4 /out/app.txt; cat /tmp/home/.local/share/finals-data/log.txt 2>/dev/null | tail -12; tail -3 /out/game.txt
montage /out/[1-5]-*.png -resize 640x -tile 3x -geometry +4+4 -quality 70 /out/all.jpg && echo "PIC over $(base64 -w0 /out/all.jpg)"
bad=0; want() { grep -q "$1" /out/said.txt && echo "ok $2" || { echo "FAIL $2"; bad=1; }; }
want '^1 .*overlay' "the pop-up shows in the game"; want '^2 .*over the game\]' "the app opens over the game"
grep -q '^3 .*\[' /out/said.txt && { echo "FAIL gone in other programs"; bad=1; } || want '^3 ' "gone in other programs"
grep -q '^4 .*\[' /out/said.txt && { echo "FAIL a new pop-up waits"; bad=1; } || want '^4 ' "a new pop-up waits"
want '^5 .*overlay' "and shows when the game is back"; exit $bad
