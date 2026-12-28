#!/bin/bash
# Do the pop-ups show with the newest WebKit of Arch (the one on FloppaOS)? Runs in a fresh Arch container; pictures go to /out.
# Usage in the container: arch-check.sh <debug build of the app>
pacman -Syu --noconfirm --needed webkit2gtk-4.1 libayatana-appindicator xorg-server-xvfb imagemagick xorg-xwd xorg-xwininfo dbus openbox picom pipewire-audio ttf-dejavu procps-ng >/tmp/p.log 2>&1 || { tail -5 /tmp/p.log; exit 1; }
pacman -Q webkit2gtk-4.1 mesa gtk3
useradd -m b; cp "$1" /home/b/FinalsData; chmod 755 /home/b/FinalsData; mkdir -p /out; chmod 777 /out
cat > /home/b/go.sh <<'X'
mem() { for p in $(pgrep -u b -f 'WebKitWebProcess|FinalsData --tray'); do echo "$(tr '\0' ' ' </proc/$p/cmdline | cut -c1-60) $(awk '/^Pss:/{print int($2/1024)" MB"}' /proc/$p/smaps_rollup)"; done | grep -v dbus-run | sed "s/^/MEM $name /"; }
name=$1; shift; export DISPLAY=:7 HOME=/home/b/$name XDG_RUNTIME_DIR=/tmp/r-$name; mkdir -p -m 700 $HOME $XDG_RUNTIME_DIR
Xvfb :7 -screen 0 1920x1080x24 >/dev/null 2>&1 & x=$!; sleep 1; xsetroot -solid '#335577' 2>/dev/null; openbox >/dev/null 2>&1 & sleep 1
[ "$PICOM" = 0 ] || picom --backend xrender >/dev/null 2>&1 &
sleep 1; env "$@" FD_DEMO=1 dbus-run-session /home/b/FinalsData --tray >/out/$name.txt 2>&1 & a=$!
for i in $(seq 1 14); do sleep 1; import -window root -depth 8 /out/$name-$(printf %02d $i).png; [ $i != 9 ] || mem; done
xwininfo -root -tree >> /out/$name.txt; ps aux | grep -i webkit | head >> /out/$name.txt; cat $HOME/.local/share/finals-data/log.txt >> /out/$name.txt
kill $a $x; pkill -u b picom; pkill -u b openbox; pkill -u b FinalsData; sleep 1
X
bad=0
for n in normal no-dmabuf; do
  runuser -u b -- bash /home/b/go.sh $n $([ $n = normal ] && echo A=1 || echo WEBKIT_DISABLE_DMABUF_RENDERER=1)
  # the pop-up stands at the top, the panel at the left edge: both places must show something for some seconds
  top=0 left=0
  for f in /out/$n-*.png; do
    [ "$(convert "$f" -crop 960x360+960+0 -format '%[fx:maxima>0.5?1:0]' info:)" = 1 ] && top=$((top + 1))
    [ "$(convert "$f" -crop 420x900+0+180 -format '%[fx:maxima>0.5?1:0]' info:)" = 1 ] && left=$((left + 1))
  done
  if [ $top -ge 4 ] && [ $left -ge 4 ]; then echo "ok $n: pop-up $top seconds, lobby ranks $left seconds"; else echo "FAIL $n: pop-up $top seconds, lobby ranks $left seconds"; [ $n != normal ] || bad=1; tail -8 /out/$n.txt; fi
  montage /out/$n-0[5-9].png /out/$n-1[0-2].png -resize 25% -tile 4x -geometry +2+2 -quality 60 /out/all-$n.jpg; echo "PIC $n $(base64 -w0 /out/all-$n.jpg)"
done
exit $bad
