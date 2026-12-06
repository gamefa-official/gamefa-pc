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
  // a name and a colon near the start ("Jason: …", "EESAME Jason: …", "Kolt & Associates: …")
  const NAMED = /^.{1,46}?[A-Za-z]:\s/;

  const queue = []; // {en, fa, at, state: "asking" | "ready" | "failed", url, asked}
  const said = []; // [english, when] of the last 30 s
  let player = null;
  let curAt = 0; // when the line now spoken appeared
  let curRate = 1;
  let newestAt = 0; // when the newest dialogue line appeared
  let newestText = "";
  const st = { played: 0, skipped: 0, fast: 0, err: "" };

  function wanted() {
    let n = queue.length;
    if (newestAt > curAt + 300) n++;
    let s = n >= 4 ? 1.35 : n >= 2 ? 1.25 : n === 1 ? 1.15 : 1;
    const behind = curAt ? Date.now() - curAt : 0;
    if (behind > 5000) s = Math.max(s, 1.3);
    if (behind > 8000) s = Math.max(s, 1.4);
    if (behind > 12000 && n >= 2) s = Math.max(s, 1.45);
    return Math.min(s, 1.45);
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
    "no-persian": "ترجمهٔ فارسی جمله نبود",
    fetch: "صدا ساخته شد ولی دانلود نشد",
    disk: "روی دیسک نوشته نشد",
  };

  async function ask(p) {
    p.asked = Date.now();
    const r = await invoke("gamefa_dub_voice", { en: p.en, tr: p.fa }).catch(() => null);
    if (r && r.url) {
      p.url = r.url;
      p.state = "ready";
      invoke("gamefa_dub_ahead", { k: r.k }).catch(() => {});
    } else {
      p.state = "failed";
      st.err = (r && (WHY[r.why] || r.why)) || "خطا";
    }
    pump();
  }

  listen("translation", (e) => {
    const ev = e.payload || {};
    if (!on() || ev.error || !ev.en || !ev.segments || !ev.segments.length) return;
    if (ev.area === "help" || ev.area === "instructions" || ev.area === "__screen_reason") return;
    const en = String(ev.en);
    const fa = ev.segments.map((s) => (s[1] && String(s[1]).startsWith("icon:") ? "" : s[0])).join("").trim();
    if (!/[؀-ۿ]/.test(fa)) return;
    const now = Date.now();
    if (!similar(newestText, en)) {
      newestText = en;
      newestAt = now;
    }
    if (!NAMED.test(en)) return;
    // (the game shows a line for seconds and it is read again, sometimes a letter different: once)
    while (said.length && now - said[0][1] > 30000) said.shift();
    if (said.some((x) => similar(x[0], en))) return;
    said.push([en, now]);
    const p = { en, fa, at: now, state: "asking", url: "", asked: now };
    queue.push(p);
    ask(p);
    draw();
  });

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
