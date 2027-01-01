// gamefa (owner 2026-12-25: "we support all the ways, with full explanations, and the player picks"): Gamefa on the television,
// in an LG TV's own browser or its app installed from this computer. The ways, their steps and every text come from the shared
// code (core/tvinstall), the same in all the apps; this only shows them, under «نمایش روی» › the TVs.
(() => {
  const box = document.getElementById("gf-tv");
  const { invoke } = window.__TAURI__.core;
  if (!box) return;
  const esc = AS.esc;
  const s = { brands: [], brand: 0, open: "", app: "beside", at: {}, code: "", found: {}, looking: "", ask: "", running: false, state: null, timer: 0 };

  const way = (w, only) => `<details class="gft-way" data-kind="${esc(w.kind)}" ${only || s.open === w.kind ? "open" : ""}>
    <summary><span class="gft-try">آزمایشی</span><b>${esc(w.title)}</b><span class="muted small">${esc(w.who)}</span></summary>
    <div class="gft-in"><ol>${w.steps.map((t) => `<li>${esc(t)}</li>`).join("")}</ol>
      <ul>${w.notes.map((t) => `<li>${esc(t)}</li>`).join("")}</ul>
      <div class="callout">${esc(w.trial)}</div><div class="gft-work">${work(w)}</div></div></details>`;

  function work(w) {
    const join = `<button class="btn wide" data-do="join">وصل کردن تلویزیون</button>`;
    if (!w.install) return join;
    const mine = s.ask === w.kind || (s.ask === "lg_renew" && w.kind === "lg");
    if (mine && s.running) {
      const st = s.state || {};
      return `<p><b>${esc(st.say || "…")}</b></p><div class="gft-bar"><i style="width:${st.percent ?? 100}%;${st.percent == null ? "opacity:.35" : ""}"></i></div>
        ${st.open ? `<button class="btn wide" data-do="page">باز کردن صفحهٔ سامسونگ</button>` : ""}<button class="btn" data-do="stop">توقف</button>`;
    }
    if (mine && s.state && s.state.done) {
      const st = s.state;
      return `<div class="callout">${st.ok ? "✓ " + esc(st.say) + (s.ask === "lg_renew" ? "" : "<br>" + esc(w.after)) : `<span style="color:var(--err);white-space:pre-line">${esc(st.error)}</span>`}</div>
        ${st.ok ? join : ""}<button class="btn" data-do="again">${st.ok ? "برگشت" : "دوباره"}</button>`;
    }
    const f = s.found[w.kind];
    const list = s.looking === w.kind ? `<p class="hint">در حال گشتن در شبکهٔ خانه… (چند ثانیه)</p>`
      : !f ? "" : !f.length ? `<p class="hint">پیدا نشد. تلویزیون روشن و روی همین شبکه باشد و فیلترشکن خاموش؛ یا آدرسش را خودتان بنویسید.</p>`
      : `<div class="tv-list">${f.map((t) => `<div class="tv-row"><span class="tv-name">📺 ${esc(t.name)}</span><span class="muted small"><bdi dir="ltr">${esc(t.address)}</bdi> · ${t.ready ? "آمادهٔ نصب" : "مرحله‌های بالا را هنوز کامل نکرده"}</span><button class="btn" data-pick="${esc(t.address)}">انتخاب</button></div>`).join("")}</div>`;
    return `${w.apps.length ? `<div class="gft-seg">${w.apps.map(([id, name]) => `<button data-app="${esc(id)}" class="${s.app === id ? "on" : ""}">${esc(name)}</button>`).join("")}</div><p class="hint">${esc(w.apps_note)}</p>` : ""}
      <button class="btn wide" data-do="look" ${s.looking ? "disabled" : ""}>پیدا کردن تلویزیون</button>${list}
      <div class="field"><label>آدرس تلویزیون</label><input type="text" class="gft-at" dir="ltr" autocomplete="off" placeholder="192.168.1.30" value="${esc(s.at[w.kind] || "")}" /></div>
      ${w.code ? `<div class="field"><label>${esc(w.code)}</label><input type="text" class="gft-code" dir="ltr" autocomplete="off" placeholder="AB12CD" maxlength="12" value="${esc(s.code)}" /></div>` : ""}
      <button class="btn wide" data-do="install">نصب روی تلویزیون</button>${w.renew ? `<button class="btn wide" data-do="renew">${esc(w.renew)}</button>` : ""}`;
  }

  function draw() {
    if (!s.brands.length) { box.innerHTML = ""; return; }
    const ways = s.brands[s.brand].ways;
    box.innerHTML = `<h3>گرفتن گیمفا روی تلویزیون</h3>
      <p class="hint">گیمفا هنوز روی تلویزیون شما نیست؟ نوع تلویزیون را انتخاب کنید؛ همهٔ راه‌ها این‌جاست، هر کدام را دوست داشتید انتخاب کنید.</p>
      <div class="gft-seg">${s.brands.map((b, i) => `<button data-brand="${i}" class="${i === s.brand ? "on" : ""}">${esc(b.name)}</button>`).join("")}</div>
      ${ways.map((w) => way(w, ways.length === 1)).join("")}`;
  }
  /** only the part that changes, so the page doesn't jump and what is open stays open */
  function drawWork(kind) {
    const w = s.brands.flatMap((b) => b.ways).find((x) => x.kind === kind), at = box.querySelector(`[data-kind="${kind}"] .gft-work`);
    if (!w || !at) return;
    const html = work(w);
    if (at.dataset.html !== html) { at.innerHTML = html; at.dataset.html = html; }
  }

  async function start(kind, ask) {
    s.ask = ask;
    s.state = null;
    s.running = true;
    drawWork(kind);
    try {
      await invoke("gamefa_tv_start", { ask: { kind: ask, address: s.at[kind] || "", passphrase: s.code.trim(), app: s.app } });
      follow(kind);
    } catch (e) {
      s.running = false;
      s.state = { done: true, ok: false, error: String(e) };
      drawWork(kind);
    }
  }
  function follow(kind) {
    clearInterval(s.timer);
    s.timer = setInterval(async () => {
      let st;
      try { st = JSON.parse(await invoke("gamefa_tv_state")); } catch { return; }
      if (!st) return;
      s.state = st;
      if (st.done) { s.running = false; clearInterval(s.timer); }
      drawWork(kind);
    }, 500);
  }

  box.addEventListener("toggle", (e) => {
    if (!e.target.matches(".gft-way") || !e.target.open || s.open === e.target.dataset.kind) return;
    s.open = e.target.dataset.kind;
    box.querySelectorAll(".gft-way[open]").forEach((d) => { if (d !== e.target) d.open = false; });
  }, true);
  box.addEventListener("input", (e) => {
    const kind = e.target.closest("[data-kind]")?.dataset.kind;
    if (e.target.matches(".gft-at")) s.at[kind] = e.target.value.trim();
    if (e.target.matches(".gft-code")) s.code = e.target.value;
  });
  box.addEventListener("click", async (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    const kind = b.closest("[data-kind]")?.dataset.kind;
    if (b.dataset.brand) { s.brand = +b.dataset.brand; s.open = ""; draw(); return; }
    if (b.dataset.app) { s.app = b.dataset.app; drawWork(kind); return; }
    if (b.dataset.pick) { s.at[kind] = b.dataset.pick; drawWork(kind); return; }
    const what = b.dataset.do;
    if (what === "join") { document.getElementById("tv-find").click(); document.getElementById("tv-find").scrollIntoView({ block: "center" }); }
    if (what === "install") start(kind, kind);
    if (what === "renew") start(kind, "lg_renew");
    if (what === "stop") invoke("gamefa_tv_stop").catch(() => {});
    if (what === "page") invoke("gamefa_tv_page").catch(() => {});
    if (what === "again") { s.state = null; s.ask = ""; drawWork(kind); }
    if (what === "look") {
      s.looking = kind;
      drawWork(kind);
      let f = [];
      try { f = JSON.parse(await invoke("gamefa_tv_look", { kind })); } catch { /* none */ }
      s.looking = "";
      s.found[kind] = f;
      if (f.length === 1) s.at[kind] = f[0].address;
      drawWork(kind);
    }
  });

  // (the LG browser way opens this computer's own page: sharing at home goes on when that way is opened)
  box.addEventListener("click", (e) => { if (e.target.closest('[data-kind="lg_web"] summary') && typeof sharingReady === "function") sharingReady(); });
  // (this computer's address at home may be another one by now: asked again each time the page is opened)
  async function load() {
    if (s.running) return;
    try { s.brands = JSON.parse(await invoke("gamefa_tv_ways")) || []; } catch { return; }
    draw();
  }
  document.querySelectorAll('[data-tab="show"], [data-go="show"]').forEach((b) => b.addEventListener("click", load));
  load();
})();
