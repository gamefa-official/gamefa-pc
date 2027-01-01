// Gamefa map (owner 2026-11-27): the games' boxes, then that game's map. The last game chosen opens by itself next
// time; «بازی‌ها» goes back to the boxes. Tiles and data come through the app (f/... and t/...), never a plain link.
"use strict";
const GAMES = [
  { id: "gta6", name: "GTA VI", sub: "لئونیدا (Leonida)", ic: "VI", on: true },
  { id: "rdr2", name: "Red Dead Redemption 2", sub: "نقشهٔ کامل (۵٬۵۰۰ نشانه)", ic: "R2", on: true },
  // (owner 2026-11-28: "witcher and elden ring too"): a game of several maps: its box lists them; a map still being
  // made answers 404 and says so (it comes by itself once the server has it, without an update)
  { id: "eldenring", name: "Elden Ring", sub: "۲ نقشه", ic: "ER", on: true, maps: [
    ["erlands", "سرزمین‌های میانه (The Lands Between)"], ["ershadow", "سرزمین سایه (Shadow of the Erdtree)"]] },
  { id: "witcher3", name: "The Witcher 3", sub: "۱۰ نقشه", ic: "W3", on: true, maps: [
    ["w3velen", "ولن و نویگراد (Velen & Novigrad)"], ["w3skellige", "اسکلیگه (Skellige)"], ["w3toussaint", "توسان (Toussaint)"],
    ["w3orchard", "وایت اورچارد (White Orchard)"], ["w3kaer", "کائر مورهن (Kaer Morhen)"], ["w3mists", "جزیرهٔ مه (Isle of Mists)"],
    ["w3vizima", "قصر ویزیما (Vizima Palace)"], ["w3fable", "سرزمین افسانه‌ها (Fablesphere)"], ["w3time", "زمان و مکان (Time and Space)"],
    ["w3realm", "قلمرو تأمل (Realm of Rumination)"]] },
  // (owner 2026-12-04: "add the new maps")
  { id: "cpnight", name: "Cyberpunk 2077", sub: "نایت سیتی (Night City)", ic: "CP", on: true },
  { id: "kcd2", name: "Kingdom Come: Deliverance II", sub: "۲ نقشه", ic: "KC", on: true, maps: [
    ["kcdtrosky", "تروسکی (Trosky)"], ["kcdkutt", "کوتنبرگ (Kuttenberg)"]] },
  { id: "cdpywel", name: "Crimson Desert", sub: "پایول (Pywel)", ic: "CD", on: true },
];
// every map a game has (a game without "maps" is one map, its own id) -> [map id, its game]
const MAPS = new Map(GAMES.flatMap((g) => (g.maps || [[g.id, g.name]]).map(([id, name]) => [id, { g, name }])));
const $ = (id) => document.getElementById(id);
// (the phone: four names for the tiles, more at once; Gamefa PC 0.1.61: its gfmap window, one name)
// (0.1.61 on the PC, owner 2026-12-04 "the map inside the app": this page inside the app's own window, its data from
// the gfmap protocol named in ?base=)
const BASE = (() => { const b = new URLSearchParams(location.search).get("base") || ""; return /^(http:\/\/gfmap\.localhost|gfmap:\/\/localhost)\/$/.test(b) ? b : ""; })();
const TILES = location.hostname.endsWith("gfmap.local") ? "https://{s}.gfmap.local/" : BASE;
const store = {
  get(k, d) { try { const v = localStorage.getItem("gfmap." + k); return v == null ? d : JSON.parse(v); } catch (e) { return d; } },
  set(k, v) { try { localStorage.setItem("gfmap." + k, JSON.stringify(v)); } catch (e) {} },
};
const WHY = {
  404: "این نقشه هنوز در حال آماده شدن است؛ چند ساعت دیگر خودش اینجا می‌آید (بدون به‌روزرسانی برنامه).",
  402: "نقشه برای اعضای دارای اشتراک گیمفا است.",
  403: "ورود شما به حساب گیمفا معتبر نیست؛ یک بار از حساب خارج شوید و دوباره وارد شوید.",
  409: "این دستگاه برای نقشه ثبت نشد. برنامه را ببندید و دوباره باز کنید. اگر درست نشد، از «پیام به پشتیبانی» خبر بدهید.",
  503: "نقشه الان در دسترس نیست؛ کمی بعد دوباره امتحان کنید.",
};
// (owner 2026-12-04: "the message stays on the page, no way to close it"): a «بستن» button, a tap on it closes it too
function fail(code) {
  const e = $("error");
  // (owner 2026-12-05: "«امروز بیش از حد…» for no one"): a refusal for too many (429) reads as a moment's trouble
  e.textContent = WHY[code] || (code === 429 ? WHY[503] : "به سرور گیمفا وصل نشد. اینترنت را بررسی کنید و دوباره امتحان کنید.");
  const b = document.createElement("button");
  b.textContent = "بستن";
  b.className = "err-close";
  e.appendChild(document.createElement("br"));
  e.appendChild(b);
  e.onclick = () => { e.hidden = true; };
  e.hidden = false;
}

let map = null, game = null, data = null, atlas = null, pins = null, desc = {};
let on = new Set(), done = new Set(), hideDone = false, chosen = null, byId = new Map(), types = new Map();

// the games' boxes; with [of] (a game of several maps): that game's maps, and a box back to the games
let boxesOf = null;
function boxes(of) {
  boxesOf = of || null;
  $("mapview").hidden = true;
  $("games").hidden = false;
  $("error").hidden = true;
  const list = $("game-list");
  list.innerHTML = "";
  const box = (ic, name, sub, on, click) => {
    const b = document.createElement("button");
    b.className = "game" + (on ? "" : " off");
    b.innerHTML = `<span class="ic"></span><span><b></b><small></small></span>`;
    b.querySelector(".ic").textContent = ic;
    b.querySelector("b").textContent = name;
    b.querySelector("small").textContent = sub;
    b.onclick = () => on ? click() : null;
    list.appendChild(b);
  };
  // (owner 2026-12-05: "in The Witcher 3's maps the title says «نقشهٔ The Witcher 3», not «نقشهٔ بازی‌ها»")
  $("games-title").textContent = of ? "نقشهٔ " + of.name : "نقشهٔ بازی‌ها";
  if (of) {
    box("‹", "همهٔ بازی‌ها", "", true, () => boxes());
    for (const [id, name] of of.maps) box(of.ic, name, of.name, true, () => open(id));
    return;
  }
  for (const g of GAMES) box(g.ic, g.name, g.sub, g.on, () => g.maps ? boxes(g) : open(g.id));
}

async function get(path, kind) {
  const r = await fetch(BASE + path);
  if (!r.ok) throw r.status;
  return kind === "json" ? r.json() : r.blob();
}

async function open(id) {
  store.set("game", id);
  $("games").hidden = true;
  $("mapview").hidden = false;
  $("error").hidden = true;
  if (game === id && map) { map.invalidateSize(); return; }
  game = id;
  msg("نقشه در حال باز شدن…");
  try {
    data = await get(`f/${id}/data.json`, "json");
    // (N7: each marker's Persian description and pictures, when the game has them; the map opens without them too)
    desc = await get(`f/${id}/desc.json`, "json").catch(() => ({}));
    atlas = await new Promise((ok, no) => {
      get(`f/${id}/atlas.png`).then((b) => {
        const u = URL.createObjectURL(b), im = new Image();
        im.onload = () => ok({ url: u, w: im.naturalWidth, h: im.naturalHeight, img: im });
        im.onerror = () => no(0);
        im.src = u;
      }, no);
    });
  } catch (e) {
    msg("");
    // (not opened: asked again next time, and back to its game's boxes)
    game = null;
    const g = (MAPS.get(id) || {}).g;
    boxes(g && g.maps ? g : null);
    return fail(e);
  }
  msg("");
  setup();
}

// the first-time categories: the main places, the shops a player goes back to, the gangs and races
const DEFAULT_GROUPS = ["Points of Interest", "Illegal Operations", "Racing"];
const DEFAULT_TYPES = ["Gas Station", "Pay 'N' Spray", "Mod Shop", "Purchasable Garage", "Bank", "Big Bank"];
const DEFAULT_OFF = ["ATM", "Top Fun Drones"];
function defaultOn() {
  // (a game's own first choice, in its data: RDR2)
  if (data.defaultOn) return data.defaultOn.filter((id) => types.has(id));
  const g = new Set(data.types.filter((t) => !t.parent && DEFAULT_GROUPS.includes(t.en)).map((t) => t.id));
  return data.types.filter((t) => t.n && !DEFAULT_OFF.includes(t.en) && (g.has(t.parent) || DEFAULT_TYPES.includes(t.en))).map((t) => t.id);
}

function msg(t) { $("msg").textContent = t; $("msg").hidden = !t; }

function setup() {
  types = new Map(data.types.map((t) => [t.id, t]));
  byId = new Map(data.markers.map((m) => [m[0], m]));
  const count = {};
  for (const m of data.markers) count[m[3]] = (count[m[3]] || 0) + 1;
  for (const t of data.types) t.n = count[t.id] || 0;
  // (0.4.94, owner 2026-11-28: "the map is slow, too many things on it"): the first time only the main places;
  // the rest from «دسته‌ها» (a whole section or group at once). "on2." so the old all-on choice is not kept.
  on = new Set(store.get("on2." + game, defaultOn()));
  done = new Set(store.get("done." + game, []));
  got = new Set(store.get("troph." + trophKey(), []));
  setTimeout(syncTicks, 0);
  $("open-troph").hidden = !(data.trophies && data.trophies.length);
  $("open-dl").hidden = !app;
  $("open-cheats").hidden = !cheatsOf();
  $("cheats").hidden = true;
  findClose();
  $("dl").hidden = true;
  $("troph").hidden = true;
  hideDone = store.get("hidedone." + game, false);
  $("hide-done").checked = hideDone;
  const v = data.view, last = store.get("view." + game, null);
  if (map) map.remove();
  // (0.4.94, owner F074/F071: "only one piece of the map shows, the rest blue"): the tiles arrived (the server gave them
  // all) but were not drawn: every tile its own GPU layer for the fade, and many kept (keepBuffer 6, a 30% margin),
  // are more than the WebView's GPU memory. No fade, fewer kept.
  $("tload").hidden = true;
  map = L.map("map", { fadeAnimation: false, zoomControl: false, minZoom: v.bg ? 0 : v.min, maxZoom: v.max, attributionControl: false, zoomSnap: 0.5 })
    .setView(last ? [last[0], last[1]] : [v.lat, v.lng], last ? last[2] : v.zoom);
  // (owner 2026-11-27: "zoom out only so far that no black shows round the map"): the tiles' own area (the markers'
  // box + 0.12°, as fetch-tiles.py took them); the map never leaves it, and zooms out only until it fills the screen
  let n = -90, so = 90, w = 180, e = -180;
  for (const m of data.markers) { n = Math.max(n, m[1]); so = Math.min(so, m[1]); w = Math.min(w, m[2]); e = Math.max(e, m[2]); }
  // (RDR2: the area of its tiles, from its data)
  const area = v.bounds ? L.latLngBounds(v.bounds) : L.latLngBounds([so - 0.11, w - 0.11], [n + 0.11, e + 0.11]);
  map.setMaxBounds(area);
  map.options.maxBoundsViscosity = 1;
  // (owner F088, 2026-11-29: "zoom out better; while the map loads its background must be the map's own colour, not
  // the sea's"): the server gives each map its own colour (bg) and the exact area of its picture (bounds, map-view.py).
  // With its colour round it, the map zooms out until the whole of it shows; without one (an old data.json) only
  // until it fills the screen, as before.
  $("map").style.background = v.bg || "#2890b0";
  // (owner F089: "the last zoom out must show the whole map"): on a narrow phone the whole map is smaller than the
  // tiles' lowest zoom (RDR2: z2), so with its own colour round it the map zooms out below it, the lowest tiles drawn smaller
  // (owner 2026-12-07, Windows: "the map went into a corner, you can't tell what happened; zoom out only so far"): the
  // page in a hidden pane has no size: a fit then (or a window resize while hidden) put the map in a corner. Nothing is
  // measured at size 0; when the page gets its size back the map is measured again, kept inside its area and, when the
  // whole of it is smaller than the screen, in the middle. Zoom out never past "the whole map on the screen" (F089); a size of 0 never sets it (it went to no limit).
  const fit = () => {
    const s = map.getSize();
    if (s.x < 50 || s.y < 50) return;
    const cover = map.getBoundsZoom(area, true);
    const z = v.bg ? map.getBoundsZoom(area, false) : Math.max(v.min, cover);
    map.setMinZoom(z);
    if (map.getZoom() < z) map.setZoom(z, { animate: false });
    if (!area.contains(map.getCenter())) map.setView(area.getCenter(), Math.max(map.getZoom(), z), { animate: false });
    map.panInsideBounds(area, { animate: false });
  };
  fit();
  map.on("resize", fit);
  if (window.ResizeObserver) {
    let was = "";
    new ResizeObserver(() => {
      const el = document.getElementById("map");
      const now = el.clientWidth + "x" + el.clientHeight;
      if (now === was || el.clientWidth < 50 || el.clientHeight < 50) return;
      was = now;
      map.invalidateSize({ pan: false });
      fit();
    }).observe(document.getElementById("map"));
  }
  // (owner 2026-11-27: "moving the map shows a lot of black; it must be much smoother"): tiles asked while the map
  // moves (not only once it stops), a margin round the screen asked ahead, more kept, and four names for the host so
  // more come at once; the sea's colour behind (map.css) where one is still on its way
  const Ahead = L.TileLayer.extend({
    _getTiledPixelBounds(center) {
      const b = L.TileLayer.prototype._getTiledPixelBounds.call(this, center);
      const pad = b.getSize().multiplyBy(0.15);
      return L.bounds(b.min.subtract(pad), b.max.add(pad));
    },
  });
  // (F088) under the sharp tiles, the same map a few zooms lower: few tiles, long kept, so where a sharp one is still
  // on its way (moving, zooming out) a blurred piece of the map shows, never an empty colour
  // (at most 5 zooms below the sharp ones: a low tile is never drawn more than 32 times its size)
  const low = Math.max(v.min, Math.min(v.native, Math.max(Math.ceil(map.getMinZoom()) + 1, v.native - 5)));
  L.tileLayer(`${TILES}t/${game}/{z}/{x}/{y}`, {
    subdomains: "abcd", minZoom: 0, maxZoom: v.max, minNativeZoom: low, maxNativeZoom: low, bounds: area,
    keepBuffer: 4, updateWhenIdle: false, updateWhenZooming: false, zIndex: 0, className: "gf-low",
  }).addTo(map);
  new Ahead(`${TILES}t/${game}/{z}/{x}/{y}`, {
    zIndex: 1,
    subdomains: "abcd", minZoom: 0, maxZoom: v.max, minNativeZoom: v.min, maxNativeZoom: v.native, bounds: area,
    keepBuffer: 2, updateWhenIdle: false, updateWhenZooming: false, updateInterval: 120,
  }).addTo(map)
    // (0.4.94, owner F071: "sometimes the map stays empty, only the markers"): a tile that failed once (the internet
    // for a moment, a timeout) was never asked again; now again after 1, 2, 4 and 8 s (the app takes no notice of
    // "?r=", a sea tile without a picture answers from the phone at once)
    .on("tileerror", (e) => {
      const t = e.tile, n = (t.gfTry || 0) + 1;
      if (n > 4) return;
      t.gfTry = n;
      setTimeout(() => { if (t.isConnected) t.src = t.src.split("?")[0] + "?r=" + n; }, 1000 * (1 << (n - 1)));
    })
    // (owner 2026-12-05: "a loading sign while the map is not all there, at the top, out of the way"): a small
    // turning ring in the top corner while sharp tiles are still coming
    .on("loading", () => { $("tload").hidden = false; })
    .on("load", () => { $("tload").hidden = true; });
  pins = new Pins().addTo(map);
  map.on("moveend", () => { draw(); const c = map.getCenter(); store.set("view." + game, [c.lat, c.lng, map.getZoom()]); });
  map.on("click", (e) => {
    $("results").hidden = true;
    const id = pins.hit(e.containerPoint);
    if (id != null) card(id); else $("card").hidden = true;
  });
  cats();
  draw();
}

function iconCss(slug, size) {
  const ic = data.icons[slug] || data.icons["@default"];
  const g = ic && (ic.g || ic.m);
  if (!g) return "";
  const s = size / g[2];
  return `background-image:url(${atlas.url});background-size:${atlas.w * s}px ${atlas.h * s}px;background-position:${-g[0] * s}px ${-g[1] * s}px;width:${size}px;height:${size}px`;
}
function slugOf(m) { return m[5] || (types.get(m[3]) || {}).icon || "@default"; }

// 0.4.94 (owner 2026-11-28: "the map is really slow on my phone"): the markers drawn on one canvas, not 500 elements
// of the page; redrawn with the map as it moves, a touch picks the nearest
const PIN = 30;
const Pins = L.Layer.extend({
  onAdd(m) {
    this._c = L.DomUtil.create("canvas", "pins", m.getContainer());
    this._list = [];
    this._raf = 0;
    this._ev = { move: this._moved, zoom: this._moved, resize: this._size, zoomstart: this._hide, zoomend: this._show, viewreset: this._soon };
    m.on(this._ev, this);
    this._size();
  },
  onRemove(m) { clearTimeout(this._cut); m.off(this._ev, this); this._c.remove(); },
  set(list) { this._list = list; this._soon(); },
  _size() {
    const r = window.devicePixelRatio || 1, el = this._map.getContainer();
    this._c.width = el.clientWidth * r; this._c.height = el.clientHeight * r;
    this._c.style.width = el.clientWidth + "px"; this._c.style.height = el.clientHeight + "px";
    this._soon();
  },
  _hide() { this._c.style.visibility = "hidden"; },
  // (F317, support #2086: a flight to a place that is cut short, by the mouse or by the next search, never says that it ended: the pins
  // stayed hidden and the new place without its tiles until the program was opened again)
  _moved(e) {
    this._soon();
    if (!e || !e.flyTo) return;
    clearTimeout(this._cut);
    this._cut = setTimeout(() => { this._map.fire("viewreset"); this._show(); draw(); }, 300);
  },
  _show() { clearTimeout(this._cut); this._c.style.visibility = ""; this._soon(); },
  _soon() { if (!this._raf) this._raf = requestAnimationFrame(() => { this._raf = 0; this._draw(); }); },
  _draw() {
    const r = window.devicePixelRatio || 1, x = this._c.getContext("2d"), img = atlas && atlas.img;
    x.setTransform(1, 0, 0, 1, 0, 0);
    x.clearRect(0, 0, this._c.width, this._c.height);
    if (!img) return;
    x.setTransform(r, 0, 0, r, 0, 0);
    for (const m of this._list) {
      const p = this._map.latLngToContainerPoint([m[1], m[2]]);
      m.px = p.x; m.py = p.y;
      const ic = data.icons[slugOf(m)] || data.icons["@default"], g = ic && (ic.g || ic.m);
      if (!g) continue;
      x.globalAlpha = done.has(m[0]) ? 0.35 : 1;
      x.drawImage(img, g[0], g[1], g[2], g[3] || g[2], p.x - PIN / 2, p.y - PIN / 2, PIN, PIN);
    }
    x.globalAlpha = 1;
  },
  hit(pt) {
    let best = null, bd = (PIN * 0.75) ** 2;
    for (const m of this._list) {
      const d = (m.px - pt.x) ** 2 + (m.py - pt.y) ** 2;
      if (d <= bd) { bd = d; best = m[0]; }
    }
    return best;
  },
});

// the markers in view (and a margin), up to 1,500
function draw() {
  if (!map || !pins) return;
  const b = map.getBounds().pad(0.2), list = [];
  // (F317: the place looked for is always there: also when 1,500 others are in view, or it is among the found ones that are hidden)
  if (chosen && byId.get(chosen[0]) === chosen) list.push(chosen);
  for (const m of data.markers) {
    if (m === chosen) continue;
    if (!on.has(m[3]) || (focus && !focus.has(m[0])) || (hideDone && done.has(m[0])) || !b.contains([m[1], m[2]])) continue;
    list.push(m);
    if (list.length >= 1500) break;
  }
  pins.set(list);
}

function redraw() { draw(); }

function card(id) {
  const m = byId.get(id), t = types.get(m[3]) || {};
  const c = $("card");
  c.innerHTML = `<h4></h4><div class="muted"></div><div class="row"><button id="tick"></button><button id="card-close">بستن</button></div>`;
  c.querySelector("h4").textContent = m[4];
  c.querySelector(".muted").textContent = t.fa || t.en || "";
  const dd = desc[String(id)];
  if (dd) {
    const box = document.createElement("div");
    box.className = "more";
    if (dd.i && dd.i.length) {
      const pics = document.createElement("div");
      pics.className = "pics";
      for (const n of dd.i) {
        const im = document.createElement("img");
        im.loading = "lazy";
        im.src = `${BASE}i/${game}/${n}.jpg`;
        if (dd.s) im.className = "spoiler";
        im.onclick = () => (im.classList.contains("spoiler") ? im.classList.remove("spoiler") : big(im.src));
        pics.appendChild(im);
      }
      box.appendChild(pics);
    }
    if (dd.d) {
      const tx = document.createElement("div");
      tx.className = "desc";
      tx.innerHTML = md(dd.d);
      box.appendChild(tx);
    }
    c.insertBefore(box, c.querySelector(".row"));
  }
  const tick = c.querySelector("#tick");
  const paint = () => { tick.textContent = done.has(id) ? "پیدا شده ✓" : "پیدا کردم"; tick.className = done.has(id) ? "done" : ""; };
  paint();
  tick.onclick = () => {
    const now = !done.has(id);
    now ? done.add(id) : done.delete(id);
    store.set("done." + game, [...done]);
    cloud.push(game, "m", [id], now);
    paint();
    redraw();
    cats(true);
  };
  c.querySelector("#card-close").onclick = () => { c.hidden = true; };
  c.hidden = false;
}

// sections › groups (a parent type) › categories (the types with markers)
function sectionOf(t) { return t.section || ((types.get(t.parent) || {}).section) || ""; }
// the descriptions' bits of markdown: **bold**, lines; everything else as text
function md(s) {
  const esc = s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return esc.replace(/\*\*(.+?)\*\*/g, "<b>$1</b>").replace(/\n/g, "<br>");
}
function big(src) {
  const v = $("viewer");
  v.querySelector("img").src = src;
  v.hidden = false;
}

function cats(keep) {
  if (!keep) focus = null;
  const list = $("cat-list");
  list.innerHTML = "";
  for (const s of data.sections) {
    const groups = data.types.filter((g) => g.section === s.id && !g.parent);
    const kids = data.types.filter((t) => t.n && sectionOf(t) === s.id);
    if (!kids.length) continue;
    list.appendChild(head(s.fa || s.en, kids, true));
    const order = [...groups.map((g) => [g, kids.filter((t) => t.parent === g.id)]), [null, kids.filter((t) => !t.parent || !groups.some((g) => g.id === t.parent))]];
    for (const [g, ts] of order) {
      if (!ts.length) continue;
      if (g) list.appendChild(head(g.fa || g.en, ts, false));
      for (const t of ts) row(t);
    }
  }
  // (owner 2026-11-28: "a whole section or group on or off at once, not one by one")
  function head(name, ts, top) {
    const h = document.createElement("label");
    h.className = "cat-head" + (top ? " top" : "");
    h.innerHTML = `<input type="checkbox"><span></span>`;
    h.querySelector("span").textContent = name;
    const box = h.querySelector("input"), n = ts.filter((t) => on.has(t.id)).length;
    box.checked = n === ts.length;
    box.indeterminate = n > 0 && n < ts.length;
    box.onchange = () => {
      for (const t of ts) box.checked ? on.add(t.id) : on.delete(t.id);
      store.set("on2." + game, [...on]);
      cats();
      redraw();
    };
    return h;
  }
  function row(t) {
    const got = data.markers.filter((m) => m[3] === t.id && done.has(m[0])).length;
    const r = document.createElement("label");
    r.className = "cat";
    r.innerHTML = `<input type="checkbox"><i style="${iconCss(t.icon || "@default", 26)}"></i><span></span><small></small>`;
    r.querySelector("span").textContent = t.fa || t.en;
    r.querySelector("small").textContent = got ? `${got}/${t.n}` : `${t.n}`;
    const box = r.querySelector("input");
    box.checked = on.has(t.id);
    box.onchange = () => { box.checked ? on.add(t.id) : on.delete(t.id); store.set("on2." + game, [...on]); cats(); redraw(); };
    list.appendChild(r);
  }
}

// (owner 2026-12-04: "the trophies with the map"): data.trophies [{n name, g p/g/s/b, h hidden, d Persian how, t the
// categories on the map}]; «روی نقشه» shows only those categories; «گرفتم» is kept on the device like «پیدا کردم»
const GRADE = { p: "پلاتینیوم", g: "طلا", s: "نقره", b: "برنز" };
let got = new Set();
// a trophy of one boss or person shown: only its own markers, until the categories are changed
let focus = null;
// a game of several maps keeps one trophy list (Witcher 3, Elden Ring, KCD2)
// 0.5.3 / 0.1.70 (N3, owner 2026-12-05: "deleting the app must not lose the ticks; the trophies and achievements got too,
// all on the server"): «پیدا کردم» and «گرفتم» kept with the member's account (gtr /map/done, through the app with its
// key); the phone's own copy stays for no internet and is merged both ways when the server answers.
const cloud = {
  url: (q) => BASE + "done?" + q,
  async pull(g) {
    try { const r = await fetch(this.url("game=" + encodeURIComponent(g)), { cache: "no-store" }); return r.ok ? await r.json() : null; } catch (e) { return null; }
  },
  push(g, kind, ids, on) {
    ids = [...ids].map(String);
    for (let i = 0; i < ids.length; i += 80) {
      const q = `game=${encodeURIComponent(g)}&kind=${kind}&on=${on ? 1 : 0}&` + ids.slice(i, i + 80).map((x) => "id=" + encodeURIComponent(x)).join("&");
      fetch(this.url(q), { cache: "no-store" }).catch(() => {});
    }
  },
};
const idOf = (x) => (/^\d+$/.test(x) ? Number(x) : x);
async function syncTicks() {
  const g = game, tk = trophKey();
  const m = await cloud.pull(g);
  if (m && g === game) {
    const theirs = new Set((m.m || []).map(idOf));
    const mine = [...done].filter((x) => !theirs.has(x));
    for (const x of theirs) done.add(x);
    store.set("done." + g, [...done]);
    cloud.push(g, "m", mine, true);
    redraw();
  }
  const t = tk === g ? m : await cloud.pull(tk);
  if (t && tk === trophKey()) {
    const theirs = new Set(t.t || []);
    const mine = [...got].filter((x) => !theirs.has(x));
    for (const x of theirs) got.add(x);
    store.set("troph." + tk, [...got]);
    cloud.push(tk, "t", mine, true);
    if (!$("troph").hidden) trophies();
  }
}

function trophKey() { return ((MAPS.get(game) || {}).g || {}).id || game; }
function trophies() {
  const list = $("troph-list"), all = data.trophies || [];
  const left = $("troph-left").checked, spoil = $("troph-spoil").checked;
  $("troph-n").textContent = `${all.filter((t) => got.has(t.n)).length}/${all.length}`;
  list.innerHTML = "";
  for (const t of all) {
    if (left && got.has(t.n)) continue;
    const r = document.createElement("div");
    r.className = "tr" + (got.has(t.n) ? " got" : "");
    r.innerHTML = `<div class="tr-top"><i class="tr-g"></i><b></b><small class="muted"></small></div><div class="tr-d"></div><div class="tr-row"></div>`;
    r.querySelector(".tr-g").classList.add(t.g);
    r.querySelector("b").textContent = (t.h && !spoil && !got.has(t.n)) ? "تروفی مخفی" : t.n;
    r.querySelector("small").textContent = GRADE[t.g] || "";
    const d = r.querySelector(".tr-d");
    d.textContent = t.d;
    if (t.h && !spoil && !got.has(t.n)) {
      d.classList.add("spoiler");
      d.title = "برای دیدن بزنید";
      d.onclick = () => { d.classList.remove("spoiler"); r.querySelector("b").textContent = t.n; };
    }
    const row = r.querySelector(".tr-row"), ts = (t.t || []).filter((id) => types.has(id));
    if (ts.length) {
      // (a trophy of one boss or person: only its own markers)
      const only = t.m ? new Set(t.m) : null;
      const ms = data.markers.filter((m) => only ? only.has(m[0]) : ts.includes(m[3]));
      const f = ms.filter((m) => done.has(m[0])).length;
      const b = document.createElement("button");
      b.textContent = "روی نقشه";
      b.onclick = () => showOn(ts, ms, only);
      row.appendChild(b);
      const c = document.createElement("span");
      c.className = "muted";
      c.textContent = `${f}/${ms.length} پیدا شده`;
      row.appendChild(c);
    }
    const g = document.createElement("label");
    g.className = "tr-got";
    g.innerHTML = `<input type="checkbox"> گرفتم`;
    const box = g.querySelector("input");
    box.checked = got.has(t.n);
    box.onchange = () => { box.checked ? got.add(t.n) : got.delete(t.n); store.set("troph." + trophKey(), [...got]); cloud.push(trophKey(), "t", [t.n], box.checked); trophies(); };
    row.appendChild(g);
    list.appendChild(r);
  }
}
function showOn(ts, ms, only) {
  on = new Set(ts);
  store.set("on2." + game, [...on]);
  $("troph").hidden = true;
  cats();
  focus = only;
  redraw();
  if (ms.length) map.fitBounds(L.latLngBounds(ms.map((m) => [m[1], m[2]])), { padding: [40, 40], maxZoom: 15 });
}

// (owner 2026-12-05: "the map's search comes back empty"): Persian written any way (ي/ك, the half-space, spaces) and
// the places' Persian descriptions too, not only their English names
const norm = (s) => String(s || "").toLowerCase().replace(/[يى]/g, "ی").replace(/ك/g, "ک").replace(/[ۀة]/g, "ه").replace(/[أإآ]/g, "ا")
  .replace(/[\u064B-\u065F\u0670]/g, "").replace(/[\u200c\u200d\s_\-'’.]+/g, " ").trim();
function search(q) {
  const r = $("results");
  q = norm(q);
  r.innerHTML = "";
  if (q.length < 2) { r.innerHTML = `<p class="muted">دست‌کم دو حرف بنویسید؛ فارسی یا انگلیسی.</p>`; return; }
  const hits = [];
  for (const m of data.markers) {
    const t = types.get(m[3]) || {};
    const d = (desc[String(m[0])] || {}).d || "";
    if (norm(m[4]).includes(q) || norm(t.fa).includes(q) || norm(t.en).includes(q) || norm(d).includes(q)) {
      hits.push(m);
      if (hits.length >= 60) break;
    }
  }
  if (!hits.length) r.innerHTML = `<p class="muted">چیزی پیدا نشد.</p>`;
  for (const m of hits) {
    const d = document.createElement("button");
    d.innerHTML = `<b dir="ltr"></b><small></small>`;
    d.querySelector("b").textContent = m[4];
    d.querySelector("small").textContent = (types.get(m[3]) || {}).fa || "";
    d.onclick = () => {
      findClose();
      chosen = m;
      on.add(m[3]);
      store.set("on2." + game, [...on]);
      map.flyTo([m[1], m[2]], Math.max(map.getZoom(), 15));
      // (only the last one asked for opens its card)
      map.once("moveend", () => { if (chosen === m) card(m[0]); });
      cats();
      redraw();
    };
    r.appendChild(d);
  }
}
function findClose() { clearTimeout(qt); $("q").blur(); $("find").hidden = true; }
$("open-q").onclick = () => {
  panels();
  $("find").hidden = false;
  search($("q").value);
  $("q").focus();
  $("q").select();
};
$("close-q").onclick = findClose;
$("find").onclick = (e) => { if (e.target === $("find")) findClose(); };
$("q").onkeydown = (e) => { if (e.key === "Escape") findClose(); else if (e.key === "Enter") $("q").blur(); };
// (one panel at a time)
function panels() { for (const id of ["cats", "troph", "dl", "cheats"]) $(id).hidden = true; }

// ---- (owner 2026-12-17: "a part for cheat codes, GTA VI's for now"): the codes of the game this map is of
function cheatsOf() {
  const g = (MAPS.get(game) || {}).g;
  return (data && data.cheats) || (g && CHEATS[g.id]) || null;
}
const WAY = { U: ["بالا", 0], R: ["راست", 90], D: ["پایین", 180], L: ["چپ", 270] };
function pad(c) {
  return [...c].map((w) => `<i><svg viewBox="0 0 24 24" style="transform:rotate(${WAY[w][1]}deg)"><path d="M12 19V5M6 11l6-6 6 6"/></svg></i>`).join("");
}
function cheats() {
  const c = cheatsOf(), list = $("cheats-list"), q = norm($("cheats-q").value);
  list.innerHTML = "";
  if (!c) return;
  const ol = $("cheats-how").querySelector("ol");
  ol.innerHTML = "";
  for (const t of c.how || []) { const li = document.createElement("li"); li.textContent = t; ol.appendChild(li); }
  $("cheats-warn").textContent = c.warn || "";
  $("cheats-warn").hidden = !c.warn;
  $("cheats-n").textContent = `${((MAPS.get(game) || {}).g || {}).name || ""}\u200f · ${fa(c.groups.reduce((n, g) => n + g.l.length, 0))} کد`;
  for (const g of c.groups) {
    const hits = g.l.filter((x) => !q || norm([x.n, x.e, x.d, g.n].join(" ")).includes(q));
    if (!hits.length) continue;
    const h = document.createElement("h3");
    h.textContent = g.n;
    list.appendChild(h);
    for (const x of hits) {
      const d = document.createElement("div");
      d.className = "cheat";
      d.innerHTML = `<b></b><small class="en" dir="ltr"></small><p class="what"></p><div class="pad" dir="ltr" role="img"></div><small class="lock"></small>`;
      d.querySelector("b").textContent = x.n;
      d.querySelector(".en").textContent = x.e;
      if (x.d) d.querySelector(".what").textContent = x.d; else d.querySelector(".what").remove();
      d.querySelector(".pad").innerHTML = pad(x.c);
      d.querySelector(".pad").setAttribute("aria-label", [...x.c].map((w) => WAY[w][0]).join("، "));
      d.querySelector(".lock").textContent = "شرط باز شدن: " + x.u;
      list.appendChild(d);
    }
  }
  if (!list.firstChild) list.innerHTML = `<p class="muted">کدی با این نام نیست.</p>`;
}
$("open-cheats").onclick = () => { panels(); $("cheats-q").value = ""; cheats(); $("cheats").hidden = false; $("cheats-body").scrollTop = 0; };
$("close-cheats").onclick = () => { $("cheats").hidden = true; };
$("cheats-q").oninput = () => cheats();

$("back").onclick = () => boxes((MAPS.get(game) || {}).g?.maps ? MAPS.get(game).g : null);
$("open-cats").onclick = () => { panels(); $("cats").hidden = false; };
$("open-troph").onclick = () => { panels(); trophies(); $("troph").hidden = false; };
$("close-troph").onclick = () => { $("troph").hidden = true; };

// ---- (owner 2026-12-05: "the whole map downloadable by whoever wants it, for speed"): every tile of this map, its
// zooms from the lowest to the sharpest the server has, kept on the phone (the app fetches them, a few at a time)
// (the phone: the app's GfMapApp; Gamefa PC: the same through its gfmap address, dl/...)
const app = window.GfMapApp ? {
  state: async (g) => window.GfMapApp.state(g),
  start: async (g, z, n, mb) => window.GfMapApp.start(g, z, n, mb),
  stop: async () => window.GfMapApp.stop(),
  drop: async (g) => window.GfMapApp.drop(g),
} : BASE ? {
  state: async (g) => (await fetch(`${BASE}dl/state?g=${g}`)).text(),
  start: async (g, z, n, mb) => fetch(`${BASE}dl/start?g=${g}&n=${n}&mb=${mb}&z=${encodeURIComponent(z)}`),
  stop: async () => fetch(`${BASE}dl/stop`),
  drop: async (g) => fetch(`${BASE}dl/drop?g=${g}`),
} : null;
let qt = 0;
let dlTimer = 0, dlSpec = null;
function tileSpec() {
  const v = data.view, area = map.options.maxBounds, out = [];
  let n = 0;
  for (let z = v.min; z <= v.native; z++) {
    const a = map.project(area.getNorthWest(), z).divideBy(256).floor(), b = map.project(area.getSouthEast(), z).divideBy(256).floor();
    const m = (1 << z) - 1, x0 = Math.max(0, a.x), x1 = Math.min(m, b.x), y0 = Math.max(0, a.y), y1 = Math.min(m, b.y);
    if (x1 < x0 || y1 < y0) continue;
    out.push([z, x0, x1, y0, y1]);
    n += (x1 - x0 + 1) * (y1 - y0 + 1);
  }
  return { zooms: out, n };
}
const fa = (x) => Number(x).toLocaleString("fa-IR");
async function dlShow() {
  if (!app || !game) return;
  let s;
  try { s = JSON.parse(await app.state(game)); } catch (e) { return; }
  const total = s.total || dlSpec.n, got = Math.min(s.got || 0, total);
  // (a tile ~7 KB: the size said before, the space checked by the app)
  const mb = Math.max(1, Math.round(total * 7 / 1024));
  $("dl-bar").firstChild.style.width = (total ? Math.round(100 * got / total) : 0) + "%";
  const go = $("dl-go");
  if (s.running) {
    $("dl-text").textContent = `در حال دانلود: ${fa(Math.round(100 * got / Math.max(1, total)))}٪ (${fa(got)} از ${fa(total)} تکه). می‌توانید از نقشه بیرون بروید؛ دانلود ادامه دارد.`;
    go.textContent = "توقف دانلود";
    go.onclick = async () => { await app.stop(); setTimeout(dlShow, 300); };
  } else {
    const full = s.done && got >= total;
    $("dl-text").textContent = full ? `این نقشه کامل روی دستگاه شما است (حدود ${fa(mb)} مگابایت).`
      : (s.error ? s.error + " " : "") + `این نقشه ${fa(total)} تکه است، حدود ${fa(mb)} مگابایت` + (got ? ` (${fa(got)} تکه از قبل روی دستگاه است).` : ".") + (s.free >= 0 ? ` جای خالی: ${fa(s.free)} مگابایت.` : "");
    go.textContent = full ? "بررسی و دانلود تکه‌های تازه" : (got ? "ادامهٔ دانلود" : "دانلود همهٔ نقشه");
    go.onclick = async () => { await app.start(game, JSON.stringify(dlSpec.zooms), dlSpec.n, mb); setTimeout(dlShow, 300); };
  }
  $("dl-drop").hidden = !got || s.running;
}
$("open-dl").onclick = () => {
  if (!app || !map) return;
  panels();
  dlSpec = tileSpec();
  $("dl").hidden = false;
  dlShow();
  clearInterval(dlTimer);
  dlTimer = setInterval(() => { if ($("dl").hidden) clearInterval(dlTimer); else dlShow(); }, 1000);
};
$("close-dl").onclick = () => { $("dl").hidden = true; };
$("dl-drop").onclick = () => {
  const b = $("dl-drop");
  // (twice to drop: the first tap asks)
  if (b.dataset.ask !== "1") { b.dataset.ask = "1"; b.textContent = "مطمئنید؟ دوباره بزنید تا حذف شود"; setTimeout(() => { b.dataset.ask = ""; b.textContent = "حذف نقشهٔ دانلودشده"; }, 4000); return; }
  b.dataset.ask = ""; b.textContent = "حذف نقشهٔ دانلودشده";
  app.drop(game).then(() => setTimeout(dlShow, 500));
};
$("troph-left").onchange = () => trophies();
$("troph-spoil").onchange = () => trophies();
$("close-cats").onclick = () => { $("cats").hidden = true; };
$("all-on").onclick = () => { on = new Set(data.types.filter((t) => t.n).map((t) => t.id)); store.set("on2." + game, [...on]); cats(); draw(); };
$("all-off").onclick = () => { on = new Set(); store.set("on2." + game, []); cats(); redraw(); };
$("hide-done").onchange = (e) => { hideDone = e.target.checked; store.set("hidedone." + game, hideDone); redraw(); };
$("q").oninput = (e) => { clearTimeout(qt); qt = setTimeout(() => search(e.target.value), 200); };

// the app's back key: the categories, the card, then the games' boxes; false: the app closes the map
$("viewer").onclick = () => { $("viewer").hidden = true; };
window.gfBack = function () {
  if (!$("error").hidden) { $("error").hidden = true; return true; }
  if (!$("viewer").hidden) { $("viewer").hidden = true; return true; }
  if (!$("find").hidden) { findClose(); return true; }
  if (!$("cheats").hidden) { $("cheats").hidden = true; return true; }
  if (!$("troph").hidden) { $("troph").hidden = true; return true; }
  if (!$("dl").hidden) { $("dl").hidden = true; return true; }
  if (!$("cats").hidden) { $("cats").hidden = true; return true; }
  if (!$("card").hidden) { $("card").hidden = true; return true; }
  if (!$("mapview").hidden) { $("back").onclick(); return true; }
  if (boxesOf) { boxes(); return true; }
  return false;
};

const last = store.get("game", "");
if (MAPS.has(last) && MAPS.get(last).g.on) open(last); else boxes();
