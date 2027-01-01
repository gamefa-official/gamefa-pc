"use strict";
/** 0.2.70 (owner 2026-12-25: "with Red Dead Redemption chosen, the voice of the phone's messages and such mean nothing; each game its own
 *  menu, opened when it is chosen; GTA VI's options must not come for God of War"): what each game has, in words; the same as on the
 *  phone (GameOwn.kt). GTA VI alone has switches of its own: its phone, its menus, its people of the street. */
const GF_OWN = (() => {
  const nameless = (g) => g === "witcher3" || g === "eldenring";
  const reads = {
    gta6: "زیرنویس گفت‌وگوها، پیامک‌ها، هدف مأموریت و راهنمای بازی؛ منوها و اعلان‌ها اگر روشنشان کنید.",
    witcher3: "زیرنویس گفت‌وگوها، جواب‌هایی که گرالت انتخاب می‌کند، داستان مأموریت‌ها، دفترچه (شخصیت‌ها، هیولاها، کتاب‌ها)، نامه‌ها و یادداشت‌ها.",
    rdr2: "زیرنویس گفت‌وگوها و نوشتهٔ مأموریت پایین صفحه.",
    re9: "زیرنویس گفت‌وگوها، پرونده‌ها، تابلوها، یادداشت‌ها و توضیح وسیله‌ها.",
  };
  const setup = {
    gta6: "زیرنویس انگلیسی و نام گوینده روشن باشند: Settings › Language › Speaker Names.",
    witcher3: "زیرنویس انگلیسی روشن باشد.",
    eldenring: "زیرنویس انگلیسی روشن باشد.",
    rdr2: "Settings › Display: «Subtitles» و «Subtitles Speaker Name» روشن باشند؛ بازی گزینه‌ای برای اندازهٔ زیرنویس ندارد، ولی اندازهٔ فارسی را در «ظاهر زیرنویس» عوض کنید.",
    kcd2: "Settings › Game Settings: گزینهٔ «Dialogue and cutscene subtitles» و «Speaker name» روشن باشند. «Speaker name» از اول خاموش است.",
    crimson: "زیرنویس انگلیسی روشن باشد؛ نام گوینده خودش می‌آید.",
    pbz: "زبان متن را English بگذارید (صدا و متن جدا تنظیم می‌شوند) و زیرنویس روشن باشد.",
  };
  return {
    switches: (g) => g === "gta6",
    rows: (g) => [
      ["فارسی می‌شود", reads[g] || "زیرنویس گفت‌وگوها."],
      ["دوبله", nameless(g) ? "یک صدای ثابت برای همه؛ زیرنویس این بازی نام گوینده ندارد."
        : "هر شخصیت با صدای خودش، وقتی نام گوینده کنار زیرنویس باشد؛ بدون نام، اگر از متن بازی معلوم باشد با صدای خودش، وگرنه با یک صدای ثابت."],
      ["در تنظیمات خود بازی", setup[g] || "زیرنویس انگلیسی و نام گوینده (Speaker Names) روشن باشند."],
    ],
  };
})();
/** 0.2.80: the guide's list of games, from the app's own (a new game is in it by itself) */
function drawGuideGames() {
  const ul = $("gf-guide-games");
  const games = (cfg.builtins || []).filter((b) => GF_GAMES.includes(b.game));
  if (!ul || ul.childElementCount === games.length) return;
  ul.replaceChildren(...games.map((b) => {
    const li = document.createElement("li"), n = document.createElement("b"), bdi = document.createElement("bdi");
    bdi.textContent = b.name;
    n.append(bdi, ":");
    li.append(n, " " + GF_OWN.rows(b.game)[0][1]);
    return li;
  }));
}
/** F310 (support #2024, #2025; the phone's OwnPlace.kt): a player's own copy whose place leaves out half of where this game writes its subtitles,
 *  or does not read them: told under the game's menu, and one press gives the game's own place back. Their copy stays among the profiles. */
function ownPlaceLost(mine, game) {
  const of = (a) => (a || []).find((x) => x.id === "subtitles");
  const g = of(game), m = of(mine);
  if (!g || !(g.h > 0) || !(g.w > 0)) return false;
  if (!m || m.enabled === false) return true;
  const held = (from, size, other, otherSize) => (Math.min(from + size, other + otherSize) - Math.max(from, other)) / size;
  return held(g.y, g.h, m.y, m.h) < 0.5 || held(g.x, g.w, m.x, m.w) < 0.5;
}
function drawPlace() {
  const p = activeProfile(), own = (cfg.builtins || []).find((b) => b.game === (p?.game || "gta6"));
  let meant = false;
  try { meant = !!localStorage.getItem("gf_place_meant_" + p?.id); } catch {}
  const lost = !!p && !!own && !isBuiltin(p) && !meant && ownPlaceLost(cfg.areas, own.areas);
  for (const menu of document.querySelectorAll(".gf-own")) {
    let box = menu.nextElementSibling;
    if (!box?.classList.contains("gf-place")) {
      if (!lost) continue;
      box = document.createElement("div");
      box.className = "gf-place";
      menu.after(box);
    }
    if (box.dataset.for === (lost ? p.id : "")) continue;
    box.dataset.for = lost ? p.id : "";
    box.hidden = !lost;
    if (!lost) { box.replaceChildren(); continue; }
    const b = document.createElement("b"), q = document.createElement("p"), row = document.createElement("div");
    b.textContent = "جای خواندن زیرنویس عوض شده";
    q.className = "muted small";
    q.textContent = "در نسخهٔ خودتان از تنظیمات این بازی، برنامه جایی غیر از جای معمول زیرنویس را می‌خواند؛ برای همین شاید هیچ جمله‌ای نیاید.";
    row.className = "row";
    for (const [text, cls, act] of [
      ["برگشت به جای پیشنهادی", "btn primary", () => useProfile(own.id)],
      ["همین‌طور خوب است", "btn", () => { try { localStorage.setItem("gf_place_meant_" + p.id, "1"); } catch {} drawPlace(); }],
    ]) {
      const e = document.createElement("button");
      e.type = "button";
      e.className = cls;
      e.textContent = text;
      e.onclick = act;
      row.append(e);
    }
    box.append(b, q, row);
  }
}
/** the chosen game's menu under its list; opened by choosing another game */
let gfOwnGame = "";
function drawOwn() {
  drawGuideGames();
  drawPlace();
  const game = activeProfile()?.game || "gta6";
  const chosen = gfOwnGame !== "" && gfOwnGame !== game;
  if (gfOwnGame === game) return;
  gfOwnGame = game;
  const gta = GF_OWN.switches(game);
  const name = (cfg.builtins || []).find((b) => b.game === game)?.name || game;
  for (const box of document.querySelectorAll(".gf-own")) {
    const rows = GF_OWN.rows(game).flatMap(([k, v]) => {
      const b = document.createElement("b"), p = document.createElement("p");
      b.textContent = k;
      p.textContent = v;
      p.className = "muted small";
      return [b, p];
    });
    const sum = document.createElement("summary");
    const bdi = document.createElement("bdi");
    bdi.textContent = name;
    sum.append("تنظیمات ", bdi);
    const row = document.createElement("div");
    row.className = "row";
    if (gta) for (const [text, tab, id] of [["دوبلهٔ بیشتر", "source", "gamefa-dub-more"], ["پیامک‌ها، هدف مأموریت و منوها", "areas", "gf-more-box"]]) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "btn";
      b.textContent = text;
      b.onclick = () => {
        if (document.body.dataset.mode !== "setup") setMode("setup");
        openTab(tab);
        const el = $(id);
        if (el.tagName === "DETAILS") el.open = true;
        el.scrollIntoView({ block: "center" });
      };
      row.append(b);
    }
    box.replaceChildren(sum, ...rows, ...(gta ? [row] : []));
    if (chosen) box.open = true;
  }
  // GTA VI's own options, only with GTA VI
  document.querySelectorAll("[data-gta]").forEach((el) => (el.hidden = !gta));
  if (!gta && document.body.dataset.tab === "pages") openTab("source");
  $("gamefa-dub-how").textContent = gta
    ? "پیش‌فرض: فقط جمله‌هایی که نام گوینده دارند دوبله می‌شوند (هر شخصیت یک صدا)."
    : GF_OWN.rows(game)[1][1];
}
