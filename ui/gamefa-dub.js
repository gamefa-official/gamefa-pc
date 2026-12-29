// Gamefa PC 0.1.30 (owner 2026-11-24: "add the dub to Windows too; many players complain the dub is late and not in
// step - see what can be done"): the Persian dub as on the phone (Android's Dub.kt). A named line ("Lucia: …") that
// the overlay shows is queued; its voice is asked for at once (this PC's copy, the game server, or made now by gtr
// /dub) while the lines before it play, so it starts without waiting; the voices play in order, none left out, a
// little faster (the pitch kept) while the dub is behind the subtitle: by the lines waiting and by how many seconds
// the spoken line is behind its subtitle. The lines likely to come next are fetched ahead (gtr /next).
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const $g = (id) => document.getElementById(id);

  const ON = "gamefa-dub-on";
  const VOL = "gamefa-dub-vol";
  const on = () => localStorage.getItem(ON) === "1"; // off until the player turns it on (as on the phone)
  const vol = () => {
    const v = Number(localStorage.getItem(VOL));
    return Number.isFinite(v) && localStorage.getItem(VOL) !== null ? Math.min(100, Math.max(0, v)) : 100;
  };

  // ---- 0.2.53 (owner 2026-12-23: "a player asks for the voices of the people of the street and of everything in GTA; the
  // default is good as it is, but let whoever wants it turn it on"): what is said besides the story's characters, each
  // under its own switch, all off until chosen (as Android's DubMore). The story comes first: these wait for it.
  const STORY = 0, STREET = 1, PLAIN = 2, TEXTS = 3;
  const MORE = { [STREET]: "gamefa-dub-street", [PLAIN]: "gamefa-dub-plain", [TEXTS]: "gamefa-dub-texts" };
  const more = (kind) => kind === STORY || localStorage.getItem(MORE[kind]) === "1";
  const TEXT_AREAS = ["phone", "instructions", "mission_card", "help"];
  const LATE = { [STORY]: 15000, [STREET]: 8000, [PLAIN]: 8000, [TEXTS]: 20000 };
  // may a line of this kind join the queue? the story's always; the others not while the story waits
  const joins = (kind) => kind === STORY || (kind === TEXTS ? !queue.length : queue.length < 2 && !queue.some((p) => p.kind === STORY));

  // ---- the same line read again (perhaps a letter off), as gtr's norm and the phone's similar()
  const QUOTES = { "‘": "'", "’": "'", "“": '"', "”": '"', "–": "-", "—": "-", " ": " " };
  const norm = (s) => s.replace(/[‘’“”–— ]/g, (c) => QUOTES[c]).replace(/[\s\u001c-\u001f]+/g, " ").trim().replace(/\.+$/, "").toLowerCase();
  function similar(a, b) {
    const x = norm(a);
    const y = norm(b);
    if (x === y) return true;
    const n = Math.max(x.length, y.length);
    if (!n || Math.abs(x.length - y.length) > n / 6) return false;
    let prev = Array.from({ length: y.length + 1 }, (_, i) => i);
    for (let i = 1; i <= x.length; i++) {
      const cur = [i];
      for (let j = 1; j <= y.length; j++) cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (x[i - 1] === y[j - 1] ? 0 : 1));
      prev = cur;
    }
    return prev[y.length] <= n / 6;
  }
  // 0.2.23 (owner 2026-12-16: "the dialogues must not come twice either"): the same line with some words not read the first
  // time, or read with the next words: nearly all the words of the shorter one, in their order, in the longer one, and the
  // shorter at least 60% of it; or the very same Persian.
  const bodyOf = (s) => { const c = s.slice(0, 48).indexOf(": "); return c >= 0 ? s.slice(c + 2) : s; };
  const wordsOf = (s) => bodyOf(s).toLowerCase().replace(/[‘’']/g, "").split(/[^a-z0-9]+/).filter(Boolean);
  // F288 (support #1863, Uncharted 4: "and not to beat on my inmates." then "andnot to beat ... But here we are" was said twice): two words read as one
  const parted = (w, like) => w.flatMap((x) => {
    const i = like.includes(x) ? -1 : like.findIndex((v, j) => j + 1 < like.length && v + like[j + 1] === x);
    return i < 0 ? [x] : [like[i], like[i + 1]];
  });
  function partOf(a, b) {
    const wa = wordsOf(a), wb = wordsOf(b);
    let x = parted(wa, wb), y = parted(wb, wa);
    const size = (w) => w.join("").length;
    if (size(x) > size(y)) [x, y] = [y, x];
    if (x.length < 3 || size(x) < 10 || size(x) < 0.6 * size(y)) return false;
    let row = new Array(y.length + 1).fill(0); // the longest run of words the two share, in order
    for (const w of x) {
      const next = [0];
      for (let j = 1; j <= y.length; j++) next[j] = w === y[j - 1] ? row[j - 1] + 1 : Math.max(row[j], next[j - 1]);
      row = next;
    }
    return row[y.length] >= 0.85 * x.length;
  }
  const faOf = (s) => bodyOf(s).replace(/[^\u0621-\u06ff0-9]+/g, "");
  const sameLine = (a, b) => similar(a.en, b.en) || partOf(a.en, b.en) || (faOf(a.fa).length >= 8 && faOf(a.fa) === faOf(b.fa));
  window.gfSameLine = sameLine; // (gamefa-help.js: the lines seen, each once)
  // a name and a colon near the start ("Jason: …", "EESAME Jason: …", "Kolt & Associates: …")
  const NAMED = /^.{1,46}?[A-Za-z]:\s/;

  // 0.2.15 (support 2026-12-08..11: "only the Spanish is dubbed"): with Speaker Names off the game still writes the
  // language ("Spanish: …"): the language tag alone is no speaker, and the player is told to turn the names on
  const LANGS = new Set("SPANISH ITALIAN FRENCH GERMAN PORTUGUESE RUSSIAN CHINESE MANDARIN CANTONESE JAPANESE KOREAN ARABIC HAITIAN CREOLE ENGLISH VIETNAMESE HINDI PERSIAN FARSI TURKISH HEBREW GREEK POLISH UKRAINIAN YIDDISH".split(" "));
  function languageTag(en) {
    const c = en.slice(0, 48).indexOf(":");
    if (c < 0) return false;
    const w = en.slice(0, c).toUpperCase().split(/[^A-Z]+/).filter((x) => x.length > 2 && x !== "SPEAKING");
    return w.length > 0 && w.every((x) => LANGS.has(x));
  }
  let plain = 0, withName = 0, noNames = false;
  function countNames(en, named) {
    if (named) withName++;
    else if (en.trim().split(/\s+/).length >= 3) plain++;
    if (plain + withName < 15) return;
    noNames = withName * 10 < plain;
    plain = withName = 0;
    draw();
  }

  // F299 (#1918, #1934, #1938, The Last of Us Part II): the name is on the first line of a turn only ("Ellie: Exactly." / "These
  // guys were just ..."): a line without one is said by whoever spoke last, a few seconds before (Android's WhoSaid.kt)
  const WHO_GAMES = new Set(["tlou2"]);
  const WHO = /^[^A-Z:]{0,6}([A-Z][A-Za-z.'-]{1,14}(?: [A-Z][A-Za-z.'-]{1,14}){0,2}):\s/;
  const lastWho = { name: "", at: 0 };
  function whoSaid(game, en, now) {
    if (!WHO_GAMES.has(game)) return en;
    const m = WHO.exec(en);
    if (m) {
      lastWho.name = m[1];
      lastWho.at = now;
      return en;
    }
    if (!lastWho.name || now - lastWho.at > 12000 || (en.match(/[a-z]/gi) || []).length < 2) return en;
    lastWho.at = now;
    return lastWho.name + ": " + en.replace(/^[<>«»‹›\s]+/, "");
  }
  window.gfWhoSaid = whoSaid;

  const queue = []; // {en, fa, at, state: "asking" | "ready" | "failed", url, asked}
  const said = []; // {en, fa, at, named} of the last 30 s
  let player = null;
  let curAt = 0; // when the line now spoken appeared
  let curRate = 1;
  let curKind = STORY;
  const texts = []; // {en, at}: the game's texts read out in the last 15 minutes (a goal stays on the screen for minutes)
  let newestAt = 0; // when the newest dialogue line appeared
  let newestText = "";
  const st = { played: 0, skipped: 0, fast: 0, err: "" };

  // Gamefa Test 0.2.8 (owner 2026-12-06: "the dub behind the dialogue: faster, so it catches up; the talk is very fast"):
  // each line waiting 0.15 faster, a voice 3 / 5 / 8 s behind its line at least 1.3 / 1.5 / 1.7, at most 1.7 (the pitch kept)
  const MAX_RATE = 1.7;
  function wanted() {
    if (curKind === TEXTS) return 1; // (a message read out has no picture to keep up with)
    let n = queue.length;
    if (newestAt > curAt + 300) n++;
    let s = 1 + 0.15 * Math.min(n, 4);
    const behind = curAt ? Date.now() - curAt : 0;
    if (behind > 3000) s = Math.max(s, 1.3);
    if (behind > 5000) s = Math.max(s, 1.5);
    if (behind > 8000) s = Math.max(s, 1.7);
    return Math.min(s, MAX_RATE);
  }

  function stopAll() {
    queue.length = 0;
    if (player) {
      player.pause();
      player = null;
    }
    draw();
  }

  function play(p) {
    const a = new Audio(p.url);
    player = a;
    curAt = p.at;
    curKind = p.kind;
    a.volume = vol() / 100;
    a.preservesPitch = true;
    curRate = wanted();
    a.playbackRate = curRate;
    if (curRate > 1) st.fast++;
    const next = () => {
      if (player === a) {
        player = null;
        pump();
      }
    };
    a.onended = next;
    a.onerror = () => {
      st.err = "پخش نشد";
      next();
    };
    a.play().then(() => st.played++).catch(next);
  }

  function pump() {
    while (!player && queue.length) {
      const p = queue[0];
      // (0.2.8: far behind, the oldest lines are not said at all. F226, support #1547: only when they are late (6 s, with
      // more than two waiting), not because two more came while a long one was playing; the voices go faster meanwhile)
      const behind = Date.now() - p.at;
      if (behind > LATE[p.kind] || (queue.length > 2 && behind > 6000) || queue.length > 6) {
        queue.shift();
        st.skipped++;
        continue;
      }
      if (p.state === "failed" || (p.state === "asking" && Date.now() - p.asked > 75000)) {
        queue.shift();
        st.skipped++;
        continue;
      }
      if (p.state === "asking") break;
      queue.shift();
      play(p);
    }
    draw();
  }

  const WHY = {
    net: "به سرور گیمفا وصل نشد (اینترنت؟)",
    day: "سقف ساخت صدای امروز شما پر شده",
    key: "ورود یا اشتراک معتبر نیست",
    login: "اول با حساب گیمفا وارد شوید",
    "no-speaker": "نام گوینده شناخته نشد",
    locals: "",
    long: "",
    "no-persian": "ترجمهٔ فارسی جمله نبود",
    fetch: "صدا ساخته شد ولی دانلود نشد",
    disk: "روی دیسک نوشته نشد",
  };

  async function ask(p) {
    p.asked = Date.now();
    const r = await invoke("gamefa_dub_voice", { en: p.en, tr: p.fa, all: p.kind !== STORY }).catch(() => null);
    if (r && r.url) {
      p.url = r.url;
      p.state = "ready";
      if (p.kind !== TEXTS) invoke("gamefa_dub_ahead", { k: r.k, all: more(STREET) || more(PLAIN) }).catch(() => {});
    } else {
      p.state = "failed";
      if (!r || (r.why !== "locals" && p.kind === STORY)) st.err = (r && (WHY[r.why] || r.why)) || "خطا";
    }
    pump();
  }

  // Gamefa Test 0.2.9 (owner 2026-12-06: "some lines are dubbed twice; each line once"): two speakers up together come as
  // one event, their lines "\n" apart; when a line joined the block, the whole block looked new and the first line was
  // said again. Each line is now its own (its English and its Persian, in the same place), said once.
  const textOf = (segs) => segs.map((s) => (s[1] && String(s[1]).startsWith("icon:") ? "" : s[0])).join("");
  const linesOf = (segs) => {
    const out = [[]];
    for (const s of segs || []) {
      if (s[0] === "\n" && !s[1]) out.push([]);
      else out[out.length - 1].push(s);
    }
    return out.map((l) => textOf(l).trim());
  };
  listen("translation", (e) => {
    const ev = e.payload || {};
    if (!on() || ev.error || !ev.en || !ev.segments || !ev.segments.length) return;
    // (0.2.10, owner 2026-12-06: "the text messages are not dubbed"): only spoken lines - never the phone's messages, the
    // message notices, the cards or the tips (as Android's GameAreas)
    // (0.2.53: the messages, the goal and the tips read out only for whoever turned that on)
    if (TEXT_AREAS.includes(ev.area)) {
      // (F265: Red Dead 2's goal is read too, and its menu has no such switch)
      if (more(TEXTS) && !(typeof profileGame === "function" && profileGame() !== "gta6")) readOut(ev);
      return;
    }
    if (["__screen_reason", "notices", "car_card"].includes(ev.area)) return;
    const ens = linesOf(ev.en_segments), fas = linesOf(ev.segments);
    if (ens.length > 1) {
      // (0.2.23: not as many Persian lines as English ones: the whole block was said as one, the lines already said too;
      // now each line by its own name, its Persian the server's)
      ens.forEach((en, i) => heard(en, ens.length === fas.length ? fas[i] : null));
    } else {
      heard(String(ev.en), textOf(ev.segments).trim());
    }
  });
  // (the locals, the tourists, 0.2.31 the drivers and the vagrants: as gtr's NO_DUB_WORDS; their names read a letter or two
  // off too, "Loca:", "Locak In Spanish:", "Tourtsts:")
  const NO_DUB = ["LOCAL", "LOCALS", "TOURIST", "TOURISTS", "VAGRANT", "VAGRANTS"];
  const NO_DUB_ALONE = ["DRIVER", "DRIVERS"]; // (the whole name: "Taxi Driver" keeps a voice)
  function lettersOff(a, b) {
    let row = Array.from({ length: b.length + 1 }, (_, i) => i);
    for (let i = 1; i <= a.length; i++) {
      const cur = [i];
      for (let j = 1; j <= b.length; j++) cur[j] = Math.min(row[j] + 1, cur[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      row = cur;
    }
    return row[b.length];
  }
  function oneOf(word, list) {
    const w = word.toUpperCase().replace(/0/g, "O").replace(/1/g, "L").replace(/[^A-Z]/g, "");
    if (w.length < 4 || /^(RIVER|DIVER)S?$/.test(w)) return false;
    return list.some((x) => Math.abs(w.length - x.length) <= 2 && lettersOff(w, x) <= (x.length >= 7 && w.length >= 6 ? 2 : 1));
  }
  function locals(en) {
    const c = en.slice(0, 48).search(/:\s/);
    if (c < 0) return false;
    const ws = en.slice(0, c).replace(/\s+in\s+\S+$/i, "").split(/\s+/).filter(Boolean);
    return ws.some((w) => oneOf(w, NO_DUB)) || (ws.length === 1 && oneOf(ws[0], NO_DUB_ALONE));
  }
  function put(p) {
    // (a line of the story is here: the street's and the texts still waiting give way, a text being read stops)
    if (p.kind === STORY) {
      for (let i = queue.length - 1; i >= 0; i--) if (queue[i].kind !== STORY) queue.splice(i, 1);
      if (player && curKind === TEXTS) {
        player.pause();
        player = null;
      }
    }
    queue.push(p);
    ask(p);
    draw();
  }
  function readOut(ev) {
    const ens = linesOf(ev.en_segments), fas = linesOf(ev.segments);
    const rows = ens.length > 1 && ens.length === fas.length ? ens.map((en, i) => [en, fas[i]]) : [[String(ev.en), textOf(ev.segments).trim()]];
    const now = Date.now();
    while (texts.length && now - texts[0].at > 15 * 60000) texts.shift();
    for (const [en, fa] of rows) {
      if ((en.match(/[a-z]/gi) || []).length < 2 || !/[؀-ۿ]/.test(fa) || !joins(TEXTS) || texts.some((x) => similar(x.en, en))) continue;
      texts.push({ en, at: now });
      put({ en, fa, at: now, state: "asking", url: "", asked: now, kind: TEXTS });
    }
  }
  // F279 (support #1834, #1835): one speaker right after another read as one line ("Mia: I figured it out. Lucia: You cannot
  // go…"): it was a new line, and what each had said was said again. Cut where a sentence ends and a name begins.
  const TURN = /(?<=[.!?…\]"'”’)–—-])\s+(?=[A-Z][\w.'’&-]*(?: [A-Z][\w.'’&-]*){0,2}:\s)/;
  const TURN_FA = /(?<=[.!?؟…\]"'”’»)–—-])\s+(?=[\u0621-\u06cc\u200c]+(?: [\u0621-\u06cc\u200c]+){0,2}:\s)/;
  function turns(en, fa) {
    const ens = NAMED.test(en) ? en.split(TURN) : [en];
    if (ens.length < 2) return [[en, fa]];
    const fas = fa === null ? [] : fa.split(TURN_FA);
    return ens.map((e, i) => [e, fas.length === ens.length ? fas[i] : null]);
  }
  function heard(en, fa) {
    if (!en || (fa !== null && !/[؀-ۿ]/.test(fa))) return;
    const each = turns(en, fa);
    if (each.length > 1) return void each.forEach(([e, f]) => heard(e, f));
    fa = fa || "";
    const now = Date.now();
    if (!similar(newestText, en)) {
      newestText = en;
      newestAt = now;
    }
    // (the game shows a line for seconds and it is read again, sometimes a letter different: once)
    const named = NAMED.test(en) && !languageTag(en);
    for (let i = said.length - 1; i >= 0; i--) if (now - said[i].at > 30000) said.splice(i, 1);
    // (read without its name's colon first, it had no voice: with the name it is said)
    // (0.2.53: nor when it was said already without its name: x.plain)
    const was = said.find((x) => (x.named || x.plain || !named) && sameLine(x, { en, fa }));
    // (F243, owner 2026-12-25: "the dialogues must not be repeated twice": the game paused with a line on the screen said it
    // again every 30 seconds; counted from the last time it was read)
    if (was) return void (was.at = now);
    const me = { en, fa, at: now, named };
    said.push(me);
    // (0.2.46, owner 2026-12-22: Resident Evil...): the other games' lines are said without a name too (gtr 0.56.0)
    const other = typeof profileGame === "function" && profileGame() !== "gta6";
    // (0.2.70: GTA VI's warning does not stay for the game chosen after it)
    if (!other) countNames(en, named);
    else if (noNames) { noNames = false; plain = withName = 0; draw(); }
    const plain1 = !named && (!other || languageTag(en));
    // (0.2.9, owner 2026-12-06: "the locals' voices not dubbed at all"): "Local:" / "Locals:" said only for whoever
    // turned them on (0.2.53)
    const kind = locals(en) ? STREET : plain1 ? PLAIN : STORY;
    if (!more(kind) || !joins(kind)) return;
    me.plain = kind === PLAIN;
    const by = kind === STORY && typeof profileGame === "function" ? whoSaid(profileGame(), en, now) : en;
    put({ en: by, fa, at: now, state: "asking", url: "", asked: now, kind });
  }

  // a newer subtitle while a voice plays: that voice faster at once (never slower mid-line)
  setInterval(() => {
    if (!player) return;
    const w = wanted();
    if (w > curRate + 0.01) {
      curRate = w;
      player.playbackRate = w;
    }
  }, 250);

  // ---- the box in «منبع ترجمه»
  function draw() {
    const el = $g("gamefa-dub-state");
    if (!el) return;
    if (!on()) {
      el.textContent = "دوبله خاموش است.";
      el.style.color = "";
      return;
    }
    if (noNames) {
      el.style.color = "#ec204b";
      el.textContent = "دوبله صدا ندارد، چون زیرنویس بازی نام گوینده ندارد: در بازی Settings › Subtitles › «Speaker Names» را روشن کنید.";
      return;
    }
    el.style.color = "";
    el.textContent =
      "پخش‌شده: " + st.played.toLocaleString("fa-IR") +
      (queue.length ? " · در صف: " + queue.length.toLocaleString("fa-IR") : "") +
      (st.skipped ? " · بی‌صدا مانده: " + st.skipped.toLocaleString("fa-IR") : "") +
      (st.err ? " · آخرین خطا: " + st.err : "");
  }
  const box = $g("gamefa-dub-on");
  box.checked = on();
  box.onchange = () => {
    localStorage.setItem(ON, box.checked ? "1" : "0");
    if (!box.checked) stopAll();
    draw();
  };
  for (const id of Object.values(MORE)) {
    const c = $g(id);
    c.checked = localStorage.getItem(id) === "1";
    c.onchange = () => localStorage.setItem(id, c.checked ? "1" : "0");
  }
  const slider = $g("gamefa-dub-vol");
  slider.value = vol();
  $g("gamefa-dub-vol-n").textContent = vol().toLocaleString("fa-IR") + "٪";
  slider.oninput = () => {
    localStorage.setItem(VOL, slider.value);
    $g("gamefa-dub-vol-n").textContent = Number(slider.value).toLocaleString("fa-IR") + "٪";
    if (player) player.volume = vol() / 100;
  };
  // three real lines of the game whose voices are on the server, played the way the dub plays them
  $g("gamefa-dub-test").onclick = async () => {
    const b = $g("gamefa-dub-test");
    b.disabled = true;
    const el = $g("gamefa-dub-state");
    el.textContent = "در حال گرفتن صدای آزمایشی…";
    const r = await invoke("gamefa_dub_voice", { en: "00000 Cal: Oh yeah, yeah.", tr: "" }).catch(() => null);
    if (r && r.url) {
      const a = new Audio(r.url);
      a.volume = vol() / 100;
      a.onended = () => draw();
      await a.play().catch(() => {});
      el.style.color = "#1f9d55";
      el.textContent = "✓ صدای آزمایشی پخش شد. اگر نشنیدید، بلندی صدای ویندوز و «بلندی صدا» را بررسی کنید.";
    } else {
      el.style.color = "#ec204b";
      el.textContent = "✗ صدای آزمایشی نیامد: " + ((r && (WHY[r.why] || r.why)) || "به سرور گیمفا وصل نشد") + ".";
    }
    setTimeout(() => (b.disabled = false), 3000);
  };
  draw();
})();
