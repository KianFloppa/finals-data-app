/* FINALS DATA pop-ups for OBS (http://127.0.0.1:47392/popups), added after the overlay page's own script.
 * The app pushes every pop-up through /events the moment it shows it over the game. This page draws it with the
 * same code, in the same corner, at the same size relative to the screen: make the Browser Source as big as the
 * OBS canvas (usually 1920 x 1080) and put it above the game.
 * ?sound=1 plays the pop-up sound in OBS too (off by default: desktop audio already records the app's sound).
 * ?demo=1 shows an example pop-up every few seconds (for setting it up). */
(function () {
  var q = new URLSearchParams(location.search), SOUND = q.get("sound") === "1", root = document.documentElement.style, es = null;

  // 1.0.21: an exact copy of the screen. The app says where its pop-up window and its lobby panel window sit on the
  // screen (screen.win, in the screen's own pixels). This page builds the same screen, scaled to the source, with the
  // two windows in it at those places and sizes, and draws the pop-ups inside them with the same code as over the
  // game. No page zoom and no guessed margins any more (they put the copy in another place than over the game).
  var css = document.createElement("style");
  css.textContent = "#fdScreen{position:absolute;left:0;top:0;transform-origin:0 0;pointer-events:none}" +
    ".fdWin{position:absolute;overflow:hidden;transform-origin:0 0}" +
    ".fdWin>#wrap,.fdWin>#panel{zoom:1!important}";
  document.head.appendChild(css);
  var screenEl = document.createElement("div"); screenEl.id = "fdScreen";
  var winT = document.createElement("div"); winT.className = "fdWin";
  var winP = document.createElement("div"); winP.className = "fdWin";
  screenEl.appendChild(winT); screenEl.appendChild(winP);
  document.body.appendChild(screenEl);
  winT.appendChild(document.getElementById("wrap"));
  winP.appendChild(document.getElementById("panel"));

  // the screen, scaled to fit the source (1 when the source is as big as the screen)
  function fit(scr) {
    if (!scr || !(scr.w > 0) || !(scr.h > 0)) return 1;
    var f = Math.min(innerWidth / scr.w, innerHeight / scr.h);
    return f > 0.05 && f < 20 ? f : 1;
  }
  // one window of the app: at its place on the screen, its page scaled by the pop-up size like over the game
  function frame(win, scr, o) {
    var k = (o.scale || 100) / 100;
    var s = scr && scr.w > 0 ? scr : { w: innerWidth, h: innerHeight };
    screenEl.style.width = s.w + "px"; screenEl.style.height = s.h + "px";
    screenEl.style.transform = "scale(" + fit(scr) + ")";
    var w = win && win.w > 0 ? win : { x: 0, y: 0, w: s.w, h: s.h };
    return { x: w.x, y: w.y, w: w.w, h: w.h, k: k };
  }
  function put(el, f) {
    el.style.left = f.x + "px"; el.style.top = f.y + "px";
    el.style.width = f.w / f.k + "px"; el.style.height = f.h / f.k + "px";
    el.style.transform = "scale(" + f.k + ")";
  }
  // the page code sets the page zoom itself (over the game the whole window is one pop-up); here each window scales
  function place(o) {
    var o2 = {}; for (var key in o) o2[key] = o[key];
    o2.scale = 100;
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
  function onToast(d) {
    if (!d || !d.t) return;
    var o = d.o || {};
    sound(d.t, o);
    put(winT, frame(d.screen && d.screen.win, d.screen, o));
    fd.toast(d.t, place(o));
    document.body.style.zoom = "";
  }
  function onPanel(d) {
    if (!d || !d.p) return;
    var o = d.o || {};
    put(winP, frame(d.screen && d.screen.win, d.screen, o));
    fd.panel(d.p, place(o));
    document.body.style.zoom = "";
  }
  window.fdObs = { toast: onToast, panel: onPanel }; // for checking the copy by hand in a browser
  function read(f) { return function (e) { var d = null; try { d = JSON.parse(e.data); } catch (x) { return; } f(d); }; }

  function connect() {
    // the size goes along so the app's Overlay page can tell whether this source is set up right
    es = new EventSource("/events?w=" + innerWidth + "&h=" + innerHeight);
    es.addEventListener("toast", read(onToast));
    es.addEventListener("panel", read(onPanel));
    es.addEventListener("panelhide", function () { if (fd.panelHide) fd.panelHide(); });
    // the app hid one of its windows at once (for example after a settings change): the copy empties it too
    es.addEventListener("hidewin", read(function (d) {
      if (d && d.kind === "panel") { var pn = document.getElementById("panel"); pn.classList.remove("show", "out"); }
      else { var w = document.getElementById("wrap"); while (w.firstChild) w.removeChild(w.firstChild); }
    }));
    // the browser retries on its own after a dropped connection; when the app answered with an error (closed, or
    // the stream overlay switched off) it gives up, so try again a bit later
    es.onerror = function () { if (es.readyState === 2) { es = null; setTimeout(connect, 5000); } };
  }

  if (q.get("demo") === "1") {
    var n = 0, ex = [
      { cls: "up", kicker: "RANKED", big: "#1,980", side: "up 160 places", from: 2140, lines: ["+412 RS, now 31,240", "Promoted to Diamond 2"], league: "diamond-2", sound: "up" },
      { cls: "down", kicker: "TEAM DEATHMATCH", big: "#1,562", side: "down 24 places", from: 1538, lines: ["Other players moved you"], league: "", sound: "down" }
    ];
    var demo = function () { onToast({ t: ex[n++ % ex.length], o: { corner: "top-right", scale: 100, seconds: 5, volume: 60, sound: true }, screen: { w: 1920, h: 1080, win: { x: 1444, y: 6, w: 470, h: 400 } } }); };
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
