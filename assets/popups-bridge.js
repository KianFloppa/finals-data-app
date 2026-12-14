/* FINALS DATA pop-ups for OBS (http://127.0.0.1:47392/popups), added after the overlay page's own script.
 * The app pushes every pop-up through /events the moment it shows it over the game. This page draws it with the
 * same code, in the same corner, at the same size relative to the screen: make the Browser Source as big as the
 * OBS canvas (usually 1920 x 1080) and put it above the game.
 * ?sound=1 plays the pop-up sound in OBS too (off by default: desktop audio already records the app's sound).
 * ?demo=1 shows an example pop-up every few seconds (for setting it up). */
(function () {
  var q = new URLSearchParams(location.search), SOUND = q.get("sound") === "1", root = document.documentElement.style, es = null;
  // the pop-up window sits 6 px from the screen edge (60 px from the bottom, above the taskbar): do the same here
  var css = document.createElement("style");
  css.textContent = "#wrap{top:var(--t,0px);left:var(--s,0px);right:var(--s,0px);bottom:var(--b,0px)}" +
    "";
  document.head.appendChild(css);

  // size of one screen pixel of the player's monitor in this source: 1 when the source is as big as the screen
  function fit(scr) {
    if (!scr || !(scr.w > 0) || !(scr.h > 0)) return 1;
    var f = Math.min(innerWidth / scr.w, innerHeight / scr.h);
    return f > 0.05 && f < 20 ? f : 1;
  }
  function place(o, scr) {
    var k = (o.scale || 100) / 100;
    root.setProperty("--s", 6 / k + "px"); root.setProperty("--t", 6 / k + "px"); root.setProperty("--b", 60 / k + "px");
    root.setProperty("--pb", 110 / k + "px"); // the lobby panel ends this far above the bottom edge (overlay.rs PANEL_BOTTOM)
    var o2 = {}; for (var key in o) o2[key] = o[key];
    o2.scale = (o.scale || 100) * fit(scr);
    o2.sound = false; // sound is handled below, only when asked for
    return o2;
  }
  function sound(t, o) {
    if (!SOUND || !o.sound || !t || !t.sound) return;
    try {
      var a = new Audio("/sounds/" + (t.sound === "down" ? "down" : "up") + ".ogg");
      a.volume = Math.max(0, Math.min(1, (o.volume == null ? 60 : o.volume) / 100));
      a.play().catch(function () {});
    } catch (e) { /* no sound */ }
  }
  function onToast(d) { if (!d || !d.t) return; var o = d.o || {}; sound(d.t, o); fd.toast(d.t, place(o, d.screen)); }
  function onPanel(d) { if (!d || !d.p) return; fd.panel(d.p, place(d.o || {}, d.screen)); }
  function read(f) { return function (e) { var d = null; try { d = JSON.parse(e.data); } catch (x) { return; } f(d); }; }

  function connect() {
    // the size goes along so the app's Overlay page can tell whether this source is set up right
    es = new EventSource("/events?w=" + innerWidth + "&h=" + innerHeight);
    es.addEventListener("toast", read(onToast));
    es.addEventListener("panel", read(onPanel));
    es.addEventListener("panelhide", function () { if (fd.panelHide) fd.panelHide(); });
    // the browser retries on its own after a dropped connection; when the app answered with an error (closed, or
    // the stream overlay switched off) it gives up, so try again a bit later
    es.onerror = function () { if (es.readyState === 2) { es = null; setTimeout(connect, 5000); } };
  }

  if (q.get("demo") === "1") {
    var n = 0, ex = [
      { cls: "up", kicker: "RANKED", big: "#1,980", side: "up 160 places", from: 2140, lines: ["+412 RS, now 31,240", "Promoted to Diamond 2"], league: "diamond-2", sound: "up" },
      { cls: "down", kicker: "TEAM DEATHMATCH", big: "#1,562", side: "down 24 places", from: 1538, lines: ["Other players moved you"], league: "", sound: "down" }
    ];
    var demo = function () { onToast({ t: ex[n++ % ex.length], o: { corner: "top-right", scale: 100, seconds: 5, volume: 60, sound: true }, screen: { w: 1920, h: 1080 } }); };
    demo(); setInterval(demo, 7000);
  } else {
    connect();
    // OBS resizes the source without reloading it: reconnect with the new size (no pop-ups are lost while the app
    // waits, since it only sends what happens after a connection)
    var rt = 0, last = innerWidth + "x" + innerHeight;
    addEventListener("resize", function () {
      clearTimeout(rt);
      rt = setTimeout(function () {
        if (innerWidth + "x" + innerHeight === last) return;
        last = innerWidth + "x" + innerHeight;
        if (es) { es.close(); es = null; }
        connect();
      }, 400);
    });
  }
})();
