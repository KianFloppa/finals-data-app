#!/bin/bash
# Do the pop-ups show with the newest WebKit of Arch (the one on FloppaOS)? Runs in a fresh Arch container; pictures go to /out.
# Usage in the container: arch-check.sh <debug build of the app>
pacman -Syu --noconfirm --needed webkit2gtk-4.1 libayatana-appindicator xorg-server-xvfb imagemagick xorg-xwd xorg-xwininfo dbus openbox picom pipewire-audio ttf-dejavu procps-ng >/tmp/p.log 2>&1 || { tail -5 /tmp/p.log; exit 1; }
pacman -Q webkit2gtk-4.1 mesa gtk3
useradd -m b; cp "$1" /home/b/FinalsData; chmod 755 /home/b/FinalsData; mkdir -p /out; chmod 777 /out
cat > /home/b/go.sh <<'X'
name=$1; shift; export DISPLAY=:7 HOME=/home/b/$name XDG_RUNTIME_DIR=/tmp/r-$name; mkdir -p -m 700 $HOME $XDG_RUNTIME_DIR
Xvfb :7 -screen 0 1920x1080x24 >/dev/null 2>&1 & x=$!; sleep 1; xsetroot -solid '#335577' 2>/dev/null; openbox >/dev/null 2>&1 & sleep 1
[ "$PICOM" = 0 ] || picom --backend xrender >/dev/null 2>&1 &
sleep 1; env "$@" FD_DEMO=1 dbus-run-session /home/b/FinalsData --tray >/out/$name.txt 2>&1 & a=$!
for i in $(seq 1 14); do sleep 1; import -window root /out/$name-$(printf %02d $i).png; done
xwininfo -root -tree >> /out/$name.txt; ps aux | grep -i webkit | head >> /out/$name.txt; cat $HOME/.local/share/finals-data/log.txt >> /out/$name.txt
kill $a $x; pkill -u b picom; pkill -u b openbox; pkill -u b FinalsData; sleep 1
X
runuser -u b -- bash /home/b/go.sh now A=1
runuser -u b -- bash /home/b/go.sh card FD_CARD=1
runuser -u b -- bash /home/b/go.sh now-nodmabuf WEBKIT_DISABLE_DMABUF_RENDERER=1
PICOM=0 runuser -u b -- bash /home/b/go.sh now-plain A=1
for n in now card now-nodmabuf now-plain; do echo "== $n"; tail -6 /out/$n.txt; montage /out/$n-0[5-9].png /out/$n-1[0-2].png -resize 25% -tile 4x -geometry +2+2 -quality 60 /out/all-$n.jpg; echo "PIC $n $(base64 -w0 /out/all-$n.jpg)"; done
