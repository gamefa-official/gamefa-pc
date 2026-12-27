"use strict";
/** 0.2.78 (F254 on the phone, owner 2026-12-26 and 2026-12-27: "the rest for Windows, Mac and iPhone"): what helps a player besides the
 *  subtitles, on one page with three parts: «کجا بودم؟» (what was going on, from the lines this player has seen), «گیر کردم» (the next
 *  step, from the game's picture now) and the words (an English word of a line clicked: its meaning; kept; practised). gtr's /help
 *  answers, as for the phone (GameHelp.kt, Story.kt, Words.kt). The lines seen and the words are kept on this computer only. */
window.gfHelp = (() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const fa = (n) => String(n).replace(/[0-9]/g, (d) => "۰۱۲۳۴۵۶۷۸۹"[d]);
  const read = (k, or) => { try { return JSON.parse(localStorage.getItem(k)) ?? or; } catch { return or; } };
  const write = (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch (e) { console.warn("help", e); } };
  const mk = (tag, cls, ...kids) => { const e = document.createElement(tag); if (cls) e.className = cls; e.append(...kids.filter((x) => x != null)); return e; };
  const button = (text, click, main = true) => { const b = mk("button", main ? "gamefa-btn" : "btn", text); b.type = "button"; b.onclick = click; return b; };
  const game = () => (typeof profileGame === "function" ? profileGame() : "gta6");

  // ---- the lines this player has seen in each game: [English, Persian, when]
  const MAX = 400;
  const stories = {};
  const story = (g) => (stories[g] = stories[g] || read("gf-story-" + g, []));
  let saveLater = null;
  /** One line kept once: read again a moment later (a word more, its name late), the fuller one stays. */
  function put(l, en, tr, at) {
    const same = window.gfSameLine || ((a, b) => a.en === b.en);
    for (let i = l.length - 1; i >= Math.max(0, l.length - 4); i--) {
      if (at - l[i][2] > 60000 || !same({ en: l[i][0], fa: l[i][1] }, { en, fa: tr })) continue;
      if (en.length > l[i][0].length) l[i] = [en, tr, at];
      return;
    }
    l.push([en, tr, at]);
    if (l.length > MAX) l.splice(0, l.length - MAX);
  }
  const textOf = (segs) => segs.map((s) => (s[1] && String(s[1]).startsWith("icon:") ? "" : s[0])).join("");
  const linesOf = (segs) => {
    const out = [[]];
    for (const s of segs || []) if (s[0] === "\n" && !s[1]) out.push([]); else out[out.length - 1].push(s);
    return out.map((l) => textOf(l).trim());
  };
  const NOT_SAID = ["phone", "instructions", "mission_card", "help", "__screen_reason", "notices", "car_card"];
  listen("translation", (e) => {
    const ev = e.payload || {};
    if (ev.error || !ev.en || !ev.segments || !ev.segments.length || NOT_SAID.includes(ev.area)) return;
    const g = game(), l = story(g), ens = linesOf(ev.en_segments), fas = linesOf(ev.segments), at = Date.now();
    if (ens.length > 1 && ens.length === fas.length) ens.forEach((en, i) => { if (en && fas[i]) put(l, en, fas[i], at); });
    else {
      const en = String(ev.en).trim(), tr = textOf(ev.segments).trim();
      if (en && tr) put(l, en, tr, at);
    }
    if (!saveLater) saveLater = setTimeout(() => { saveLater = null; write("gf-story-" + g, story(g)); }, 5000);
  });

  // ---- the book of words: {w, base, kind, fa, en, tr, known}, the newest last
  const BOOK = "gf-words", FULL = 1000;
  const book = () => read(BOOK, []);
  const has = (base) => book().some((x) => x.base === base);
  const drop = (base) => write(BOOK, book().filter((x) => x.base !== base));
  function keep(x) {
    const l = book().filter((y) => y.base !== x.base);
    if (l.length >= FULL) return false;
    write(BOOK, [...l, { ...x, known: 0 }]);
    return true;
  }
  const answered = (base, knew) => write(BOOK, book().map((x) => (x.base === base ? { ...x, known: knew ? (x.known || 0) + 1 : 0 } : x)));
  /** the words of one practice: the least known first */
  const lesson = (all, n = 10) => all.map((x) => [x.known || 0, Math.random(), x]).sort((a, b) => a[0] - b[0] || a[1] - b[1]).slice(0, n).map((x) => x[2]);
  /** a line in pieces: [text, is it a word?], the speaker's name before ": " left out */
  function pieces(en) {
    const c = en.slice(0, 48).indexOf(": "), from = c >= 0 ? c + 2 : 0, out = from ? [[en.slice(0, from), false]] : [];
    let at = from;
    for (const m of en.slice(from).matchAll(/[A-Za-z]+(?:['’-][A-Za-z]+)*/g)) {
      const i = from + m.index;
      if (i > at) out.push([en.slice(at, i), false]);
      out.push([m[0], true]);
      at = i + m[0].length;
    }
    if (at < en.length) out.push([en.slice(at), false]);
    return out;
  }

  // ---- the page
  const PARTS = [["recap", "کجا بودم؟"], ["stuck", "گیر کردم"], ["words", "کلمه‌ها"]];
  let part = "recap", busy = false, all = false;
  const asked = {}, told = {}, meanings = {};
  const box = () => document.getElementById("gf-help-body");

  function draw() {
    const b = box();
    if (!b) return;
    const seg = mk("div", "gf-help-tabs");
    for (const [id, name] of PARTS) {
      const t = button(name, () => { part = id; draw(); }, false);
      t.classList.toggle("active", id === part);
      t.setAttribute("aria-pressed", String(id === part));
      t.dataset.part = id;
      seg.append(t);
    }
    b.replaceChildren(seg, ...(part === "words" ? words() : ask(part)));
  }

  function ask(kind) {
    const recap = kind === "recap", key = kind + game();
    const about = recap ? "از روی آخرین جمله‌هایی که در این بازی دیده‌اید می‌گوید داستان تا کجا رسیده بود. چیزی از ادامهٔ داستان لو نمی‌رود."
      : "تصویر همین لحظهٔ بازی را نگاه می‌کند و فقط قدم بعدی را می‌گوید. وقتی خود بازی روی صفحه است بزنید. گاهی ممکن است اشتباه کند؛ عکس روی سرور نمی‌ماند.";
    const q = mk("input", "gf-help-q");
    q.type = "text";
    q.maxLength = 300;
    q.dir = "auto";
    q.value = asked[kind] || "";
    q.placeholder = recap ? "مثلاً: قرار بود کجا برویم؟" : "مثلاً: این در چطور باز می‌شود؟";
    q.oninput = () => { asked[kind] = q.value; };
    const label = mk("label", "gf-help-label", "سؤال شما (لازم نیست)", q);
    const out = mk("div", "gf-help-out");
    const show = (text, bad) => { out.replaceChildren(...(text ? [mk("div", bad ? "callout gf-help-bad" : "card gf-help-said", text)] : [])); };
    const name = recap ? "برایم تعریف کن" : "قدم بعدی چیست؟";
    const go = button(name, async () => {
      if (busy) return;
      const l = story(game()).slice(recap ? -160 : -12);
      if (recap && l.length < 4) return show("هنوز جملهٔ کافی از این بازی ندیده‌اید. کمی با زیرنویس بازی کنید و دوباره بزنید.", true);
      busy = true;
      go.disabled = true;
      go.textContent = "کمی صبر کنید…";
      show("");
      try {
        const r = await invoke("gamefa_help", { ask: { kind, game: game(), q: q.value.trim(), lines: l.map((x) => [x[0]]) } });
        told[key] = r.text || "";
        show(told[key]);
      } catch (e) { show(String(e), true); }
      busy = false;
      go.disabled = false;
      go.textContent = name;
    });
    q.onkeydown = (e) => { if (e.key === "Enter") go.click(); };
    if (busy) { go.disabled = true; go.textContent = "کمی صبر کنید…"; }
    if (told[key]) show(told[key]);
    return [mk("p", "muted", about), label, go, out];
  }

  function words() {
    const mine = book().reverse(), out = [mk("p", "muted", "در جمله‌های پایین روی هر کلمهٔ انگلیسی بزنید تا معنی‌اش بیاید و اگر خواستید در دفتر بماند. دفتر فقط روی همین کامپیوتر است.")];
    if (mine.length >= 3) out.push(button("تمرین کلمه‌ها", practice));
    out.push(mk("h3", "", `دفتر من (${fa(mine.length)})`));
    if (!mine.length) out.push(mk("p", "muted", "هنوز کلمه‌ای نگه نداشته‌اید."));
    for (const x of all ? mine : mine.slice(0, 8)) {
      const w = mk("bdi", "", x.base);
      w.dir = "ltr";
      out.push(mk("div", "card gf-help-word", mk("div", "", mk("b", "", w), mk("div", "muted small", x.fa)), button("حذف", () => { drop(x.base); draw(); }, false)));
    }
    if (!all && mine.length > 8) out.push(button("نمایش همه", () => { all = true; draw(); }, false));
    out.push(mk("h3", "", "آخرین جمله‌های بازی"));
    const seen = story(game()).slice(-40).reverse();
    if (!seen.length) out.push(mk("p", "muted", "بعد از کمی بازی با زیرنویس، جمله‌ها اینجا می‌آیند."));
    for (const [en, tr] of seen) {
      const line = mk("div", "gf-help-en");
      line.dir = "ltr";
      for (const [text, word] of pieces(en)) {
        if (!word) { line.append(text); continue; }
        const b = mk("button", "", text);
        b.type = "button";
        b.onclick = () => meaning(text, en, tr);
        line.append(b);
      }
      out.push(mk("div", "card", line, mk("div", "muted small", tr)));
    }
    return out;
  }

  function dialog(...kids) {
    const d = mk("dialog", "gf-help-dialog", ...kids);
    d.dir = "rtl";
    d.onclose = () => d.remove();
    d.onclick = (e) => { if (e.target === d) d.close(); };
    document.body.append(d);
    d.showModal();
    return d;
  }

  async function meaning(word, en, tr) {
    const title = mk("h3", "", word), text = mk("p", "", "در حال پیدا کردن معنی…"), under = mk("div", "row");
    title.dir = "ltr";
    const d = dialog(title, text, under), low = word.toLowerCase();
    let r = meanings[low];
    try {
      r = r || (meanings[low] = await invoke("gamefa_help", { ask: { kind: "word", game: game(), word, en } }));
    } catch (e) { text.textContent = String(e); under.append(button("بستن", () => d.close(), false)); return; }
    if (!r.fa) { text.textContent = "این کلمه نام است یا معنی جدا ندارد."; under.append(button("بستن", () => d.close(), false)); return; }
    const base = r.base || low;
    if (base !== low) title.textContent = `${word}  (${base})`;
    text.textContent = r.fa;
    if (r.kind) text.after(mk("p", "muted small", r.kind));
    const there = has(base);
    under.append(button(there ? "از دفتر بردار" : "در دفتر نگه دار", () => {
      if (there) drop(base);
      else if (!keep({ w: low, base, kind: r.kind || "", fa: r.fa, en, tr })) { text.textContent = `دفتر پر است (${fa(FULL)} کلمه)؛ چند کلمه را حذف کنید.`; return; }
      d.close();
      if (part === "words") draw();
    }, !there), button("بستن", () => d.close(), false));
  }

  function practice() {
    const list = lesson(book());
    let i = 0, knew = 0;
    const d = dialog();
    const step = () => {
      if (i >= list.length) {
        d.replaceChildren(mk("h3", "", "تمام شد"), mk("p", "", `${fa(knew)} از ${fa(list.length)} کلمه را بلد بودید.`), button("بستن", () => d.close()));
        return;
      }
      const x = list[i], w = mk("h2", "", x.base), en = mk("p", "muted", x.en), under = mk("div");
      w.dir = en.dir = "ltr";
      const next = (yes) => { answered(x.base, yes); if (yes) knew++; i++; step(); };
      under.append(button("معنی را نشان بده", () => under.replaceChildren(mk("p", "gf-help-fa", x.fa), mk("p", "muted", x.tr),
        mk("div", "row", button("بلد بودم", () => next(true)), button("بلد نبودم", () => next(false), false)))));
      d.replaceChildren(mk("p", "muted small", `${fa(i + 1)} از ${fa(list.length)}`), w, en, under);
    };
    step();
  }

  document.querySelector('.tabs button[data-tab="gamehelp"]')?.addEventListener("click", draw);
  return { draw, put, pieces, lesson, story };
})();
