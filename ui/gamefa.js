// Gamefa (owner 2026-11-22, step 3 of the PC version): the app is used with a gamefa.com account, as the phone
// app: until the member logs in, a screen with «ورود با حساب گیمفا» covers the app; the login happens in the
// browser (gft-app-login 1.9.0 sends the key back to this app on 127.0.0.1). The account and «خروج» are under
// the translator's note.
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const gate = document.getElementById("gamefa-gate");
  const msg = document.getElementById("gamefa-gate-msg");
  const btn = document.getElementById("gamefa-login");
  const acct = document.getElementById("gamefa-account");

  // 0.2.88 (owner 2026-12-29: "in the information, under the account, the subscription number")
  let myNumber = 0;
  function numberLine() {
    const l = document.createElement("div");
    l.id = "gf-sub-number";
    l.style.cssText = "margin-top:8px;opacity:.8;user-select:text";
    l.textContent = myNumber ? "شمارهٔ اشتراک: \u2066" + myNumber + "\u2069" : "";
    l.hidden = !myNumber;
    return l;
  }
  function show(a) {
    gate.hidden = !!a.in;
    acct.innerHTML = "";
    if (!a.in) return;
    const t = document.createElement("span");
    t.textContent = "وارد شده‌اید با: " + (a.name || "حساب گیمفا");
    const out = document.createElement("button");
    out.className = "gamefa-btn gamefa-btn-mid";
    out.style.marginInlineStart = "12px";
    out.textContent = "خروج از حساب گیمفا";
    out.onclick = logOut;
    acct.append(t, out, numberLine());
    gold(subNow);
  }
  async function logOut() {
    await invoke("gamefa_logout");
    msg.textContent = "";
    btn.disabled = false;
    show({ in: false });
  }
  // 0.2.46 (owner 2026-12-22: "a golden tick for a member with a subscription, until it ends"); 0.2.48: drawn again with
  // every word of the server's, not only at the start
  let subNow = null;
  function gold(s) {
    const t = acct.querySelector("span");
    if (!t) return;
    t.querySelector(".gf-gold")?.remove();
    if (!s || !(s.until * 1000 > Date.now()) || s.trial) return;
    // 0.2.56 (owner 2026-12-23): the words «مشترک گیمفا» with a crown in place of the tick, as on the site and on Android
    const g = document.createElement("span");
    g.className = "gf-gold";
    g.innerHTML = '<svg viewBox="0 0 24 24" width="1.25em" height="1.25em" style="vertical-align:-.25em" aria-hidden="true"><path fill="#e0a100" d="M3 7.5l4.7 3.6L12 4.5l4.3 6.6L21 7.5 19.2 18H4.8z"/></svg> مشترک گیمفا';
    g.style.cssText = "margin-inline-start:.5em;color:#c98f00;font-size:.85em;font-weight:700;white-space:nowrap";
    t.append(g);
  }

  // Gamefa PC 0.1.24 (owner 2026-11-23: "the login does not come back and seems hung: a timeout, or a way to close it
  // and try again"): while it waits, the minutes left and «لغو و ورود دوباره»; the app also asks the site itself, so
  // it comes back even when the browser does not
  const cancelBtn = document.getElementById("gamefa-login-cancel");
  let waitTimer = 0;
  function stopWaiting(text) {
    clearInterval(waitTimer);
    cancelBtn.hidden = true;
    btn.disabled = false;
    if (text !== undefined) msg.textContent = text;
  }
  // (0.1.61, owner 2026-12-04: «ورود از طریق سایت»: [site] opens the site in the computer's browser, where the member
  // is logged in already: no number or password)
  async function webLogin(site = false) {
    btn.disabled = true;
    cancelBtn.hidden = false;
    msg.textContent = "در حال باز کردن صفحهٔ ورود…";
    const words = "سایت گیمفا در مرورگر باز شد. اگر در سایت وارد هستید «ورود و بازگشت به برنامه» را بزنید؛ اگر نه، اول در سایت وارد شوید. بعدش برنامه خودش وارد می‌شود.";
    if (site) say(words, false);
    try {
      await invoke("gamefa_login", { site });
    } catch (e) {
      stopWaiting("صفحهٔ ورود باز نشد: " + e + " دوباره امتحان کنید.");
      return;
    }
    const until = Date.now() + 10 * 60 * 1000;
    const tick = () => {
      const s = Math.max(0, Math.round((until - Date.now()) / 1000));
      msg.textContent = (site ? words + " " : "در پنجرهٔ «ورود به گیمفا» با شمارهٔ موبایل وارد شوید یا ثبت‌نام کنید؛ بعدش برنامه خودش وارد می‌شود. ") + "منتظر… " +
        Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
    };
    tick();
    clearInterval(waitTimer);
    waitTimer = setInterval(tick, 1000);
  }

  // ---- Gamefa PC 0.1.57 (owner 2026-11-29: "the phone login a part of the app itself, not a site page loading"): the
  // app's own screens - number, password, SMS code, sign-up (username, name, email, password like the site), a new
  // password after «فراموشی رمز» - each step the site's own (gamefa_native -> gft-app-login 1.9.8 gfapp/v1/native).
  // A step the app does not draw, or a site without 1.9.8, falls back to the site's page in a window (webLogin).
  const nat = document.createElement("div");
  nat.className = "gamefa-native";
  nat.hidden = true;
  btn.after(nat);
  const L = { phone: "", local: "", ticket: "", purpose: "", wait: 0, busy: false, stack: [], cur: null, err: null };
  // (owner 2026-12-23: the number beside «کد پیامک‌شده» came in reverse: in one piece, left to right, inside the sentence)
  const ltrNum = (n) => (n ? "\u2066" + n.replace(/ /g, "") + "\u2069" : "");
  let codeTimer = 0;
  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }
  function screen(key, again, title, words, body) {
    if (L.cur && L.cur[0] !== key) L.stack.push(L.cur);
    L.cur = [key, again];
    clearInterval(codeTimer);
    btn.hidden = true;
    nat.hidden = false;
    nat.innerHTML = "";
    msg.textContent = "";
    nat.append(el("h2", "gamefa-native-title", title));
    if (words) nat.append(el("p", "gamefa-native-words", words));
    L.err = {};
    body();
    const back = el("button", "link", L.stack.length ? "بازگشت" : "انصراف");
    back.onclick = () => { if (!L.busy) goBack(); };
    nat.append(back);
    const first = nat.querySelector("input");
    if (first) first.focus();
  }
  function goBack() {
    clearInterval(codeTimer);
    if (!L.stack.length) {
      L.cur = null;
      nat.hidden = true;
      nat.innerHTML = "";
      btn.hidden = false;
      msg.textContent = "";
      return;
    }
    L.cur = null;
    L.stack.pop()[1]();
  }
  function box(hint, type, key, ltr = true) {
    const i = el("input", "gamefa-native-input");
    i.type = type;
    i.placeholder = hint;
    i.dir = ltr ? "ltr" : "rtl";
    i.autocomplete = "off";
    nat.append(i);
    if (key) {
      const e = el("div", "gamefa-native-err");
      e.hidden = true;
      nat.append(e);
      L.err[key] = e;
    }
    return i;
  }
  function main(label, go) {
    const b = el("button", "gamefa-btn", label);
    b.onclick = () => { if (!L.busy) go(); };
    nat.append(b);
    nat.addEventListener("keydown", (ev) => { if (ev.key === "Enter" && ev.target.tagName === "INPUT" && !L.busy) go(); });
    return b;
  }
  function link(label, go) {
    const b = el("button", "link gamefa-native-link", label);
    b.onclick = () => { if (!L.busy) go(); };
    nat.append(b);
    return b;
  }
  function phoneScreen() {
    L.ticket = "";
    L.purpose = "";
    screen("phone", phoneScreen, "ورود یا ثبت‌نام", "شمارهٔ موبایلتان را بنویسید. اگر عضو گیمفا نیستید، بعد از کد پیامکی همین‌جا ثبت‌نام می‌کنید.", () => {
      const n = box("09123456789", "tel");
      if (L.phone) n.value = L.local || L.phone;
      main("ادامه", () => step("phone", { phone: n.value }));
      link("ورود با نام کاربری یا ایمیل", () => passScreen(true));
      link("ورود از طریق سایت (اگر در مرورگر در سایت گیمفا وارد شده‌اید)", () => webLogin(true));
    });
  }
  function passScreen(byName = false) {
    screen("pass" + byName, () => passScreen(byName), "ورود با رمز", byName ? "" : "رمز حساب گیمفای " + ltrNum(L.local) + " را بنویسید.", () => {
      const who = byName ? box("نام کاربری، ایمیل یا شمارهٔ موبایل", "text") : null;
      const pass = box("رمز", "password");
      main("ورود", () => step("password", { login: byName ? who.value : L.phone, password: pass.value }));
      if (!byName) {
        link("ورود با کد پیامکی", () => step("code", { phone: L.phone, otp: "1" }));
        link("رمز را فراموش کرده‌ام", () => step("code", { phone: L.phone, forgot: "1" }));
      } else {
        link("رمز را فراموش کرده‌ام", () => {
          phoneScreen();
          say("شمارهٔ موبایل حسابتان را بنویسید، بعد «ادامه» و «رمز را فراموش کرده‌ام» را بزنید.", false);
        });
      }
    });
  }
  function codeScreen() {
    const words = L.purpose === "register" ? "کد پیامک‌شده به " + ltrNum(L.local) + " را بنویسید؛ بعد حساب گیمفایتان را می‌سازید."
      : L.purpose === "forgot" ? "کد پیامک‌شده به " + ltrNum(L.local) + " را بنویسید؛ بعد رمز تازه می‌گذارید."
      : "کد پیامک‌شده به " + ltrNum(L.local) + " را بنویسید.";
    let again;
    screen("code", codeScreen, "کد پیامکی", words, () => {
      const c = box("کد", "text");
      c.inputMode = "numeric";
      main("تأیید", () => {
        const f = { phone: L.phone, code: c.value };
        if (L.ticket) f.ticket = L.ticket;
        if (L.purpose === "forgot") f.forgot = "1";
        step("verify", f);
      });
      again = link("", () => {
        if (Date.now() < L.wait) return;
        const f = { phone: L.phone };
        if (L.ticket) f.ticket = L.ticket;
        if (L.purpose === "forgot") f.forgot = "1";
        if (L.purpose === "otp") f.otp = "1";
        step("code", f);
      });
      link("شمارهٔ دیگر", () => { L.stack = []; L.cur = null; phoneScreen(); });
    });
    const tick = () => {
      const left = Math.ceil((L.wait - Date.now()) / 1000);
      again.textContent = left > 0 ? "ارسال دوبارهٔ کد تا " + left + " ثانیهٔ دیگر" : "ارسال دوبارهٔ کد";
      again.style.opacity = left > 0 ? "0.5" : "1";
      if (left <= 0) clearInterval(codeTimer);
    };
    tick();
    codeTimer = setInterval(tick, 1000);
  }
  function registerScreen() {
    screen("register", registerScreen, "ساخت حساب گیمفا", "مثل ثبت‌نام در سایت: نام کاربری (حرف و عدد انگلیسی و «_»)، نامی که بقیه می‌بینند، ایمیل و رمز.", () => {
      const u = box("نام کاربری (انگلیسی)", "text", "username");
      const n = box("نام نمایشی", "text", "name", false);
      const m = box("ایمیل", "email", "email");
      const p = box("رمز (دست‌کم ۸ نویسه)", "password", "password");
      main("ساخت حساب و ورود", () => step("register", { ticket: L.ticket, username: u.value.trim(), name: n.value.trim(), email: m.value.trim(), password: p.value }));
    });
  }
  function setpassScreen() {
    screen("setpass", setpassScreen, "رمز تازه", "یک رمز تازه برای حسابتان بگذارید (دست‌کم ۸ نویسه).", () => {
      const p = box("رمز تازه", "password", "password");
      main("ذخیره و ورود", () => step("setpass", { ticket: L.ticket, password: p.value }));
    });
  }
  function say(t, error = true) {
    msg.textContent = t;
    if (error) msg.style.removeProperty("color");
    else msg.style.setProperty("color", "#a7afbd", "important");
  }
  async function step(name, fields) {
    L.busy = true;
    for (const e of Object.values(L.err || {})) e.hidden = true;
    say("…", false);
    let j;
    try {
      j = await invoke("gamefa_native", { step: name, fields });
    } catch (e) {
      L.busy = false;
      say(String(e));
      return;
    }
    L.busy = false;
    const code = j.status || 0;
    if (code === 404 && j.code === "rest_no_route") {
      nat.hidden = true;
      btn.hidden = false;
      L.cur = null;
      L.stack = [];
      return webLogin();
    }
    if (code !== 200) {
      if (j.fields) for (const k of Object.keys(j.fields)) if (L.err[k]) { L.err[k].textContent = j.fields[k]; L.err[k].hidden = false; }
      if (j.wait > 0) L.wait = Date.now() + j.wait * 1000;
      say(j.message || "ورود ممکن نشد (خطای " + code + ")؛ کمی بعد دوباره امتحان کنید.");
      return;
    }
    if (j.phone) L.phone = j.phone;
    if (j.local) L.local = j.local.replace(/ /g, "");
    if ("ticket" in j) L.ticket = j.ticket || "";
    switch (j.step) {
      case "password": return passScreen();
      case "code":
        L.purpose = j.purpose || "";
        L.wait = Date.now() + (j.wait || 60) * 1000;
        return codeScreen();
      case "register": return registerScreen();
      case "setpass": return setpassScreen();
      case "emailsent":
        L.stack = []; L.cur = null;
        phoneScreen();
        return say("ایمیل تأیید به " + (j.email || "") + " فرستاده شد. روی لینک آن بزنید، بعد همین‌جا وارد شوید.", false);
      case "done":
        // the key is kept by gamefa_native; "gamefa-login" comes as from the window's login
        nat.hidden = true;
        nat.innerHTML = "";
        btn.hidden = false;
        L.cur = null;
        L.stack = [];
        say("");
        return;
      default:
        // addphone, confirmphone, mainphone: the site's page does these
        nat.hidden = true;
        btn.hidden = false;
        L.cur = null;
        L.stack = [];
        return webLogin();
    }
  }
  btn.onclick = () => phoneScreen();
  cancelBtn.onclick = async () => {
    await invoke("gamefa_login_cancel").catch(() => {});
    stopWaiting("لغو شد. هر وقت خواستید دوباره «ورود با حساب گیمفا» را بزنید.");
  };
  // Gamefa PC 0.1.24 (owner 2026-11-23: "there is no way to quit the PC app"): «خروج از برنامه» at the top and on the
  // login screen (full screen has no window frame to close)
  const site = document.getElementById("gamefa-site");
  if (site) site.onclick = () => invoke("gamefa_open_site").catch(() => {});
  const tg = document.getElementById("gamefa-telegram");
  if (tg) tg.onclick = () => invoke("gamefa_open_telegram").catch(() => {});
  for (const id of ["gamefa-quit-top", "gamefa-quit-gate"]) {
    const b = document.getElementById(id);
    if (b) b.onclick = () => invoke("gamefa_quit").catch(() => {});
  }
  listen("gamefa-login-failed", (e) => stopWaiting(String(e.payload || "ورود کامل نشد؛ دوباره امتحان کنید.")));

  listen("gamefa-login", (e) => {
    stopWaiting("");
    show({ in: true, name: e.payload });
  });
  // Gamefa PC 0.1.40 (owner 2026-11-24): the key the site no longer knows: the app has logged out by itself, and the
  // login screen says why
  listen("gamefa-logged-out", (e) => {
    stopWaiting("");
    show({ in: false });
    msg.textContent = String(e.payload || "ورود شما دیگر معتبر نیست؛ دوباره وارد شوید.");
  });
  invoke("gamefa_account").then(show).catch(() => show({ in: false }));

  // ---- updates (owner 2026-11-22: downloaded as soon as published; only «نصب» left, every start)
  const bar = document.getElementById("gamefa-update");
  const barText = document.getElementById("gamefa-update-text");
  const barBtn = document.getElementById("gamefa-update-install");
  // owner 2026-11-27: "if the install gave an error, the player can download again"
  const againBtn = document.getElementById("gamefa-update-again");
  const auto = document.getElementById("gamefa-auto");
  const newsBtn = document.getElementById("gamefa-update-news");
  const newsBox = document.getElementById("gamefa-update-news-box");
  let pending = null; // the newer version the bar offers, if any
  // owner 2026-11-23 ("the red bar must have an X to close it"): closed, it stays hidden until the app is
  // opened again (or «بررسی به‌روزرسانی» is pressed)
  let closed = false;
  document.getElementById("gamefa-update-close").onclick = () => {
    closed = true;
    clearTimeout(barTimer);
    bar.hidden = newsBox.hidden = true;
  };
  function showUpdate(u, asked) {
    if (!u || !u.version) return;
    pending = u;
    if (asked) closed = false;
    if (closed) return;
    barText.textContent = u.back
      ? "نسخهٔ اصلی گیمفا (" + u.version + ")" + (u.ready ? " دریافت شده؛ با «نصب» از نسخهٔ آزمایشی به آن برمی‌گردید." : " برای برگشت از نسخهٔ آزمایشی آماده است.")
      : u.ready
      ? "نسخهٔ تازهٔ گیمفا (" + u.version + ") دانلود شده و آمادهٔ نصب است."
      : "نسخهٔ تازهٔ گیمفا (" + u.version + ") آمد.";
    barBtn.textContent = u.ready ? "نصب" : "دانلود و نصب";
    barBtn.disabled = false;
    barBtn.hidden = false;
    againBtn.hidden = !u.ready;
    bar.hidden = false;
    // F266 (support #1765: "before installing, write what this version adds")
    newsBtn.hidden = true;
    if (newsBox.dataset.v !== u.version) newsBox.hidden = true;
    invoke("gamefa_update_news", { version: u.version }).then((l) => {
      if (pending !== u || !Array.isArray(l) || !l.length) return;
      newsBox.replaceChildren(...l.flatMap(([v, lines]) => {
        const h = document.createElement("b"), ul = document.createElement("ul");
        h.textContent = "نسخهٔ " + v;
        for (const x of lines) ul.append(Object.assign(document.createElement("li"), { textContent: x }));
        return [h, ul];
      }));
      newsBox.dataset.v = u.version;
      newsBtn.hidden = barBtn.hidden;
    }).catch(() => {});
  }
  newsBtn.onclick = () => (newsBox.hidden = !newsBox.hidden);

  // owner 2026-11-23: «بررسی به‌روزرسانی» by hand (in the header beside the version, and in «راهنما»):
  // pc.json asked now, a newer version downloaded and checked at once, then the bar's «نصب»
  const checkBtns = [document.getElementById("gamefa-check-top"), document.getElementById("gamefa-check")].filter(Boolean);
  const checkMsg = document.getElementById("gamefa-check-msg");
  let barTimer = 0;
  function barSay(t, keep) {
    clearTimeout(barTimer);
    barText.textContent = t;
    barBtn.hidden = true;
    againBtn.hidden = true;
    newsBtn.hidden = newsBox.hidden = true;
    bar.hidden = false;
    if (checkMsg) checkMsg.textContent = t;
    if (!keep) barTimer = setTimeout(() => (pending && !closed ? showUpdate(pending) : (bar.hidden = true)), 6000);
  }
  async function checkNow() {
    closed = false;
    checkBtns.forEach((b) => (b.disabled = true));
    barSay("در حال بررسی نسخهٔ تازه…", true);
    try {
      const r = await invoke("gamefa_update_check");
      if (r && r.latest) {
        barSay("گیمفا به‌روز است (نسخهٔ " + r.version + ") ✓");
      } else {
        clearTimeout(barTimer);
        showUpdate(r, true);
        if (checkMsg) checkMsg.textContent = "نسخهٔ " + r.version + " آماده است؛ «نصب» را در نوار قرمز بالا بزنید.";
      }
    } catch (e) {
      barSay(String(e));
    }
    checkBtns.forEach((b) => (b.disabled = false));
  }
  checkBtns.forEach((b) => (b.onclick = checkNow));
  barBtn.onclick = async () => {
    barBtn.disabled = true;
    barText.textContent = "در حال نصب… برنامه چند لحظهٔ دیگر دوباره باز می‌شود.";
    try {
      await invoke("gamefa_update_install");
    } catch (e) {
      barText.textContent = "نصب نشد: " + e + " — «دانلود دوباره» را بزنید، یا فایل نصب را از gamefa.net/app بگیرید.";
      barBtn.disabled = false;
      againBtn.hidden = false;
    }
  };
  againBtn.onclick = async () => {
    againBtn.disabled = true;
    await invoke("gamefa_update_forget").catch(() => {});
    againBtn.disabled = false;
    await checkNow();
  };
  // Gamefa PC 0.1.31 (owner 2026-11-24: "when a new version comes there is no download percent, only «wait»"): while
  // the new version downloads (by itself, by «بررسی به‌روزرسانی» or by «دانلود و نصب»), the bar says how far it is
  let dlWas = false;
  async function dlWatch() {
    const d = await invoke("gamefa_update_progress").catch(() => null);
    if (d && d.busy) {
      const mb = (x) => (x / 1048576).toLocaleString("fa-IR", { maximumFractionDigits: 1 });
      const pc = d.total ? Math.min(100, Math.floor((d.got * 100) / d.total)) : 0;
      const t = "در حال دانلود نسخهٔ تازهٔ گیمفا" + (d.version ? " (" + d.version + ")" : "") + "… " +
        (d.total ? pc.toLocaleString("fa-IR") + "٪ (" + mb(d.got) + " از " + mb(d.total) + " مگابایت)" : mb(d.got) + " مگابایت") +
        "؛ بعد از دانلود «نصب» می‌آید.";
      clearTimeout(barTimer);
      if (!closed) {
        barText.textContent = t;
        barBtn.hidden = true;
        againBtn.hidden = true;
        bar.hidden = false;
      }
      if (checkMsg) checkMsg.textContent = t;
      dlWas = true;
    } else if (dlWas) {
      dlWas = false;
      const r = await invoke("gamefa_update_status").catch(() => null);
      if (r && r.version) showUpdate(r);
      if (checkMsg && r && r.ready) checkMsg.textContent = "نسخهٔ " + r.version + " دانلود شد؛ «نصب» را در نوار قرمز بالا بزنید.";
    }
    setTimeout(dlWatch, dlWas ? 600 : 2000);
  }
  dlWatch();
  // Gamefa PC 0.1.35 (owner 2026-11-24: "a forced update in the apps; until updated, the app does not open"): gtr's
  // /dl/min.json "pc" (the last answer kept on this PC); "0.0.0" forces nothing
  const vNum = (v) => String(v || "0").split(".").map((x) => parseInt(x, 10) || 0);
  const below = (a, b) => {
    const x = vNum(a), y = vNum(b);
    for (let i = 0; i < 3; i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) < (y[i] || 0);
    return false;
  };
  const forced = document.getElementById("gamefa-forced");
  async function forcedCheck() {
    const m = await invoke("gamefa_min").catch(() => null);
    if (!m) return;
    const on = below(m.version, m.min);
    forced.hidden = !on;
    if (on && m.msg) document.getElementById("gamefa-forced-msg").textContent = m.msg;
  }
  forcedCheck();
  setInterval(forcedCheck, 30 * 60000);
  document.getElementById("gamefa-forced-go").onclick = async () => {
    const b = document.getElementById("gamefa-forced-go");
    const st = document.getElementById("gamefa-forced-state");
    b.disabled = true;
    st.textContent = "در حال بررسی نسخهٔ تازه…";
    const watch = setInterval(async () => {
      const d = await invoke("gamefa_update_progress").catch(() => null);
      if (d && d.busy) {
        const pc = d.total ? Math.min(100, Math.floor((d.got * 100) / d.total)) : 0;
        st.textContent = "در حال دانلود نسخهٔ تازه… " + pc.toLocaleString("fa-IR") + "٪ (" + (d.got / 1048576).toLocaleString("fa-IR", { maximumFractionDigits: 1 }) +
          (d.total ? " از " + (d.total / 1048576).toLocaleString("fa-IR", { maximumFractionDigits: 1 }) : "") + " مگابایت)";
      }
    }, 600);
    try {
      const r = await invoke("gamefa_update_check");
      clearInterval(watch);
      if (r && r.ready) {
        st.textContent = "در حال نصب… برنامه چند لحظهٔ دیگر دوباره باز می‌شود.";
        await invoke("gamefa_update_install");
      } else {
        st.textContent = "نسخهٔ تازه‌ای پیدا نشد؛ چند دقیقهٔ دیگر دوباره بزنید.";
      }
    } catch (e) {
      clearInterval(watch);
      st.textContent = "نشد: " + e + " — اینترنت را بررسی کنید و دوباره بزنید.";
    }
    b.disabled = false;
  };
  listen("gamefa-update", (e) => showUpdate(e.payload));
  // 0.2.70 (owner 2026-12-25): «بتا» beside the version's number, while it is newer than everyone's
  const betaWord = (on) => document.querySelectorAll(".gf-beta-word").forEach((s) => { s.hidden = !on; });
  const askBetaWord = () => invoke("gamefa_is_beta").then(betaWord).catch(() => {});
  listen("gamefa-beta-version", (e) => betaWord(e.payload));
  askBetaWord();
  invoke("gamefa_update_status").then((u) => {
    auto.checked = u.auto !== false;
    beta.checked = u.beta === true;
    showUpdate(u);
  }).catch(() => {});
  auto.onchange = () => invoke("gamefa_set_auto", { on: auto.checked }).catch(() => {});
  // 0.2.68 (owner 2026-12-25): «نسخهٔ آزمایشی (بتا)», then checked at once: on, the beta comes; off, one downloaded and
  // not installed yet goes (the bar with it), and everyone's version comes in place of an installed one
  const beta = document.getElementById("gamefa-beta");
  beta.onchange = async () => {
    beta.disabled = true;
    await invoke("gamefa_set_beta", { on: beta.checked }).catch(() => {});
    pending = null;
    await checkNow();
    askBetaWord();
    beta.disabled = false;
  };

  // ---- PS5 without Sony's sign-in (gamefa-chiaki), as the Android app: account, PS5, Pair Device PIN, «شروع»
  const $g = (id) => document.getElementById(id);
  // Gamefa for Mac (0.2.32): gamefa-chiaki (the separate window's remote) is Windows' only: on a Mac the PS5 plays
  // inside the app, its picture straight to the reader
  const IS_MAC = /Macintosh|Mac OS X/.test(navigator.userAgent);
  if (IS_MAC) {
    document.documentElement.classList.add("gf-mac");
    for (const id of ["gamefa-ps5-start-sep", "gamefa-ps5-start-small"]) $g(id).style.display = "none";
  }
  let chosenHost = "";
  let accountOk = false;
  // owner 2026-11-23: the step to do now red, the done ones green with ✓ and faded
  function ps5Steps() {
    const done = [accountOk, !!chosenHost, false];
    const now = done.indexOf(false);
    ["gamefa-step-account", "gamefa-step-ps5", "gamefa-step-pin"].forEach((id, i) => {
      const li = $g(id);
      if (!li) return;
      li.classList.toggle("gf-done", done[i]);
      li.classList.toggle("gf-now", i === now);
    });
  }
  async function ps5Draw() {
    const st = await invoke("gamefa_ps5_status").catch(() => null);
    if (!st) return;
    $g("gamefa-ps5-paired").hidden = !st.paired;
    $g("gamefa-ps5-steps").hidden = !!st.paired;
    $g("gamefa-ps5-name").textContent = st.nickname || "PS5";
    $g("gamefa-ps5-who").textContent = (st.online_id ? "با حساب " + st.online_id : "") + (st.host ? " · " + st.host : "");
    if (st.online_id && !$g("gamefa-psn-id").value) $g("gamefa-psn-id").value = st.online_id;
    if (st.account && !st.paired) $g("gamefa-psn-msg").textContent = "حساب " + st.online_id + " پیدا شد ✓";
    if (st.error) $g("gamefa-ps5-msg").textContent = st.error;
    accountOk = !!st.account;
    ps5Steps();
    $g("gamefa-ps5-res").value = String(st.resolution || 1080);
    $g("gamefa-ps5-fps").value = String(st.fps || 30);
    fpsWarn();
    // (gamefa-chiaki not here yet: fetched once, before anything else)
    $g("gamefa-chiaki-need").hidden = !!st.chiaki || IS_MAC;
    if (!st.chiaki && !IS_MAC) {
      $g("gamefa-ps5-paired").hidden = true;
      $g("gamefa-ps5-steps").hidden = true;
    }
    // (0.1.17: Sony's PS Remote Play chosen: only its two steps)
    const sony = st.app === "sony";
    document.querySelectorAll("#gamefa-ps5-apps button").forEach((b) => b.classList.toggle("on", (b.dataset.app === "sony") === sony));
    $g("gamefa-sony").hidden = !sony;
    if (sony) {
      for (const id of ["gamefa-chiaki-need", "gamefa-ps5-paired", "gamefa-ps5-steps"]) $g(id).hidden = true;
    }
    document.querySelector("#gamefa-ps5 .gamefa-quality").hidden = sony;
  }
  $g("gamefa-psn-find").onclick = async () => {
    const v = $g("gamefa-psn-id").value.trim();
    if (v.length < 3) { $g("gamefa-psn-msg").textContent = "آیدی PSN را بنویسید."; return; }
    $g("gamefa-psn-find").disabled = true;
    $g("gamefa-psn-msg").textContent = "در حال جستجو در PSN… (گاهی تا یک دقیقه طول می‌کشد؛ صبر کنید)";
    try {
      const name = await invoke("gamefa_ps5_account", { onlineId: v });
      $g("gamefa-psn-msg").textContent = "حساب " + name + " پیدا شد ✓";
      accountOk = true;
    } catch (e) {
      $g("gamefa-psn-msg").textContent = String(e);
      accountOk = false;
    }
    ps5Steps();
    $g("gamefa-psn-find").disabled = false;
  };
  $g("gamefa-ps5-search").onclick = async () => {
    const list = $g("gamefa-ps5-list");
    list.textContent = "در حال جستجو در شبکه…";
    const found = await invoke("gamefa_ps5_find").catch(() => []);
    list.innerHTML = "";
    if (!found.length) {
      list.textContent = "PS5 در این شبکه پیدا نشد. اول نگاه کنید کامپیوتر و PS5 به یک مودم یا وای‌فای وصل باشند (نه هات‌اسپات گوشی یا «شبکهٔ مهمان»)؛ PS5 روشن یا در حالت استراحت باشد و VPN خاموش باشد.";
      return;
    }
    for (const c of found) {
      const b = document.createElement("button");
      b.className = "btn";
      b.textContent = c.name + " (" + (c.status === "on" ? "روشن" : "استراحت") + ") · " + c.host;
      b.onclick = () => {
        chosenHost = c.host;
        list.querySelectorAll("button").forEach((x) => x.classList.toggle("active", x === b));
        $g("gamefa-ps5-msg").textContent = c.name + " انتخاب شد؛ حالا عدد Pair Device را بنویسید.";
        ps5Steps();
      };
      list.append(b);
    }
    if (found.length === 1) list.querySelector("button").click();
  };
  $g("gamefa-ps5-pair").onclick = async () => {
    if (!chosenHost) { $g("gamefa-ps5-msg").textContent = "اول «پیدا کردن PS5» را بزنید و PS5 را انتخاب کنید."; return; }
    $g("gamefa-ps5-pair").disabled = true;
    $g("gamefa-ps5-msg").textContent = "در حال وصل کردن… (تا یک دقیقه)";
    try {
      const nick = await invoke("gamefa_ps5_pair", { host: chosenHost, pin: $g("gamefa-ps5-pin").value });
      $g("gamefa-ps5-msg").textContent = nick + " وصل شد ✓";
      await ps5Draw();
    } catch (e) {
      $g("gamefa-ps5-msg").textContent = String(e);
    }
    $g("gamefa-ps5-pair").disabled = false;
  };
  // 0.1.63 (owner 2026-12-04): «شروع بازی (تمام‌صفحه)» as before, «شروع بازی (صفحهٔ کوچک)» a window of the game only that
  // can be made bigger or smaller
  // Gamefa Test 0.2.12 (owner 2026-12-06): mode "sep" (gamefa-chiaki full screen), "app" (in the app, full screen),
  // "small" (gamefa-chiaki in a small window)
  const START_BTNS = ["gamefa-ps5-start-sep", "gamefa-ps5-start", "gamefa-ps5-start-small"];
  const startGame = async (mode) => {
    START_BTNS.forEach((id) => ($g(id).disabled = true));
    $g("gamefa-ps5-start-msg").style.color = "";
    // Gamefa PC 0.1.48: the start waits until the picture comes or the PS5 says why not (at most about a minute);
    // its error has a reason and a list to check, one item a line
    $g("gamefa-ps5-start-msg").style.whiteSpace = "pre-line";
    $g("gamefa-ps5-start-msg").textContent = "در حال وصل شدن به PS5… (اگر در حالت استراحت باشد، اول بیدار می‌شود؛ تا حدود یک دقیقه صبر کنید)";
    try {
      if (mode === "app") {
        await invoke("gamefa_ps5_start", { full: true });
        $g("gamefa-ps5-start-msg").textContent = "بازی داخل همین برنامه تمام‌صفحه باز شد و زیرنویس فارسی روی همان می‌آید. بیرون آمدن از تمام‌صفحه: Esc.";
      } else {
        previewAsked = false; // (F241: each start with the preview off)
        applyPreview();
        const note = await invoke("gamefa_chiaki_start", { full: mode === "sep" });
        $g("gamefa-ps5-start-msg").textContent = (note ? note + "\n" : "") + (mode === "sep"
          ? "بازی در پنجرهٔ جدا تمام‌صفحه باز شد و زیرنویس فارسی روی همان می‌آید. برگشتن به گیمفا: Alt+Tab. بستن بازی: Ctrl+Q."
          : "بازی در یک پنجرهٔ جدای کوچک باز شد و زیرنویس فارسی روی همان می‌آید. با کشیدن گوشهٔ پنجره بزرگ یا کوچکش کنید. بستن بازی: Ctrl+Q.");
      }
    } catch (e) {
      // (F240: in red and on the screen, so that it is seen)
      $g("gamefa-ps5-start-msg").textContent = String(e);
      $g("gamefa-ps5-start-msg").style.color = "#ff5574";
      $g("gamefa-ps5-start-msg").scrollIntoView({ block: "nearest" });
    }
    START_BTNS.forEach((id) => ($g(id).disabled = false));
  };
  // F221: the network dropped the separate window: opened again by itself (up to six times), told here
  listen("gamefa-ps5-again", (e) => {
    const p = e.payload || {}, fa = (n) => Number(n).toLocaleString("fa-IR"), m = $g("gamefa-ps5-start-msg");
    m.style.whiteSpace = "pre-line";
    m.textContent = p.try ? `ارتباط با PS5 قطع شد؛ برنامه خودش دوباره وصل می‌شود (${fa(p.try)} از ${fa(p.of)})…` : p.back ? "دوباره به PS5 وصل شد؛ بازی و زیرنویس ادامه دارد." : p.failed ? "ارتباط با PS5 قطع شد و دوباره وصل نشد.\n" + p.failed : "";
  });
  // (the separate window's program, fetched the first time: its percent)
  listen("gamefa-chiaki", (e) => {
    $g("gamefa-ps5-start-msg").textContent = "دریافت برنامهٔ پنجرهٔ جدا (فقط بار اول، حدود ۱۰۰ مگابایت): " + Number(e.payload).toLocaleString("fa-IR") + "٪";
  });
  // W3 (owner 2026-12-06: "the PS5 inside the app, as VI Translator"): the picture comes in the app itself: Play, full
  // screen if asked
  listen("gamefa-play", (e) => {
    setMode("play");
    if (e.payload) setFullscreen(true);
  });
  // W4 (owner 2026-12-06): Xbox inside the app: the source becomes the app's own Xbox player, whose panel (sign-in with
  // a code, the console) shows under it; «شروع بازی Xbox»: Play, full screen
  const xboxSource = async () => {
    const src = await invoke("list_sources").catch(() => null);
    if (!src || !src.xbox_native) { $g("gamefa-xbox-msg").textContent = "ریموت Xbox روی این کامپیوتر در دسترس نیست."; return false; }
    const sel = document.getElementById("window_title");
    if (sel.value !== src.xbox_native) {
      if (![...sel.options].some((o) => o.value === src.xbox_native)) sel.add(new Option("Xbox", src.xbox_native));
      sel.value = src.xbox_native;
      sel.dispatchEvent(new Event("change"));
    }
    return true;
  };
  $g("gamefa-xbox-use").onclick = async () => {
    if (await xboxSource()) {
      $g("gamefa-xbox-msg").textContent = "زیر بخش «منبع» قدم‌ها آمد: «دریافت کد» را بزنید و بعد Xbox را انتخاب کنید.";
      document.getElementById("xbox-panel")?.scrollIntoView({ behavior: "smooth", block: "center" });
    }
  };
  $g("gamefa-xbox-play").onclick = async () => {
    if (!(await xboxSource())) return;
    const st = await invoke("xbox_status").catch(() => null);
    if (!st || !st.signed_in || !st.console) {
      $g("gamefa-xbox-msg").textContent = "اول «ریموت Xbox داخل گیمفا» را بزنید، با کد وارد شوید و Xbox را انتخاب کنید.";
      return;
    }
    setMode("play");
    setFullscreen(true);
  };
  $g("gamefa-ps5-start-sep").onclick = () => startGame("sep");
  $g("gamefa-ps5-start").onclick = () => startGame("app");
  $g("gamefa-ps5-start-small").onclick = () => startGame("small");
  $g("gamefa-ps5-forget").onclick = async () => {
    await invoke("gamefa_ps5_forget");
    chosenHost = "";
    $g("gamefa-ps5-list").innerHTML = "";
    $g("gamefa-psn-msg").textContent = "";
    $g("gamefa-ps5-msg").textContent = "";
    await ps5Draw();
  };
  $g("gamefa-chiaki-get").onclick = async () => {
    $g("gamefa-chiaki-get").disabled = true;
    $g("gamefa-chiaki-msg").textContent = "در حال دریافت…";
    try {
      await invoke("gamefa_chiaki_get");
      $g("gamefa-chiaki-msg").textContent = "آماده شد ✓";
    } catch (e) {
      $g("gamefa-chiaki-msg").textContent = String(e);
    }
    $g("gamefa-chiaki-get").disabled = false;
    await ps5Draw();
  };
  listen("gamefa-chiaki", (e) => ($g("gamefa-chiaki-msg").textContent = "در حال دریافت… " + e.payload + "٪"));
  const quality = () => invoke("gamefa_ps5_quality", { resolution: Number($g("gamefa-ps5-res").value), fps: Number($g("gamefa-ps5-fps").value) }).catch(() => {});
  // owner 2026-11-23: "GTA VI is 30 frames; anyone who picks 60 gets a warning: this game needs only 30"
  const fpsWarn = () => {
    let w = $g("gamefa-fps-warn");
    if (!w) {
      w = document.createElement("p");
      w.id = "gamefa-fps-warn";
      w.className = "muted small";
      w.style.color = "#ec204b";
      $g("gamefa-ps5-fps").closest(".gamefa-quality").after(w);
    }
    w.textContent = $g("gamefa-ps5-fps").value === "60" ? "⚠️ این بازی (GTA VI) فقط ۳۰ فریم است و ۳۰ فریم کافی است؛ ۶۰ فریم تصویر را بهتر نمی‌کند و فقط فشار بیشتری به شبکه و کامپیوتر می‌آورد." : "";
  };
  $g("gamefa-ps5-fps").addEventListener("change", fpsWarn);
  $g("gamefa-ps5-res").onchange = quality;
  $g("gamefa-ps5-fps").onchange = quality;
  // owner 2026-11-23: "Sony's own Remote Play as well as chiaki: the player chooses"
  document.querySelectorAll("#gamefa-ps5-apps button").forEach((b) => (b.onclick = async () => {
    await invoke("gamefa_ps5_app", { app: b.dataset.app }).catch(() => {});
    await ps5Draw();
  }));
  $g("gamefa-sony-use").onclick = async () => {
    try {
      await invoke("gamefa_use_sony");
      $g("gamefa-sony-msg").textContent = "گیمفا حالا از پنجرهٔ PS Remote Play می‌خواند ✓ اگر آن پنجره باز نیست، بازش کنید و به PS5 وصل شوید.";
    } catch (e) {
      $g("gamefa-sony-msg").textContent = String(e);
    }
  };

  // ---- the translation's source (owner 2026-11-23: "offline or online; offline, the whole offline file downloaded; only
  // the dub from the server")
  // Gamefa PC 0.1.24 (owner 2026-11-23: "on Android and Windows alike, the player must see the pack downloading"): a bar
  // at the bottom while the pack downloads (percent and MB), then «✓ … دانلود شد» for a few seconds
  const packBar = document.getElementById("gamefa-pack-bar");
  let packWas = false;
  let packHide = 0;
  let lastErr = "";
  let lastPack = "";
  let packAskUntil = 0;   // (0.1.67) the «re-download?» question stays in the pack's line until then
  function packState(st) {
    if (Date.now() < packAskUntil) return;
    const errEl = $g("gamefa-pack-err");
    errEl.hidden = !st.err;
    errEl.textContent = st.err ? "⚠ " + st.err : "";
    const mb = (st.bytes / 1048576).toFixed(0);
    // (0.1.28, owner 2026-11-23: "no green tick; a «check update» button for the offline translation"): a green tick that
    // stays while the pack is here, up to date at the last check, red when it is missing
    const el = $g("gamefa-pack-state");
    el.style.color = st.busy ? "" : st.bytes && st.version >= 2 && !st.err ? "#1f9d55" : st.bytes ? "" : "#ec204b";
    el.textContent = st.busy
      ? "در حال دانلود ترجمهٔ آفلاین…"
      : st.bytes
        ? (st.version >= 2 ? "✓ ترجمهٔ آفلاین روی کامپیوتر است: نسخهٔ کامل (نسخهٔ " + st.version + ")، " : "✓ بستهٔ آفلاین روی کامپیوتر است (نسخهٔ قدیمی؛ دکمهٔ ⟳ را بزنید)، ") + mb + " مگابایت" +
          (st.checked ? (st.err ? "" : "؛ به‌روز است") + " (آخرین بررسی " + new Date(st.checked * 1000).toLocaleTimeString("fa-IR") + ")" : "")
        : "✗ ترجمهٔ آفلاین هنوز روی این کامپیوتر نیست؛ دکمهٔ ⟳ (بررسی به‌روزرسانی) را بزنید.";
  }
  $g("gamefa-pack-now").onclick = async () => {
    $g("gamefa-pack-now").disabled = true;
    $g("gamefa-pack-state").textContent = "در حال بررسی… (چند ثانیه)";
    await invoke("gamefa_pack_now").catch(() => {});
    setTimeout(() => ($g("gamefa-pack-now").disabled = false), 8000);
  };
  // Gamefa PC 0.1.66 (owner 2026-12-04): the whole pack again, after a yes (no browser dialog: a second press)
  {
    const again = $g("gamefa-pack-again");
    let armed = 0;
    again.onclick = async () => {
      if (Date.now() - armed > 6000) {
        armed = Date.now();
        // (0.1.67: an icon now; the question goes in the pack's line, the icon turns red until it is pressed again)
        again.classList.add("armed");
        packAskUntil = Date.now() + 6000;
        $g("gamefa-pack-state").textContent = "مطمئنید؟ کل بسته (حدود ۱۵ مگابایت) دوباره دانلود می‌شود؛ برای تأیید دکمهٔ قرمز ⤓ را دوباره بزنید.";
        setTimeout(() => { if (Date.now() - armed >= 6000) again.classList.remove("armed"); }, 6100);
        return;
      }
      armed = 0;
      again.disabled = true;
      again.classList.remove("armed");
      packAskUntil = 0;
      $g("gamefa-pack-state").textContent = "در حال دریافت دوبارهٔ بسته… (چند ثانیه تا شروع)";
      await invoke("gamefa_pack_again").catch(() => {});
      setTimeout(() => (again.disabled = false), 15000);
    };
  }
  // Gamefa PC 0.1.28 (owner 2026-11-23): gtr's notice when a cap stops the online translation (once a day for the same
  // text, not when this PC is already offline), with the way to «منبع ترجمه»
  const capBar = $g("gamefa-cap-bar");
  $g("gamefa-cap-close").onclick = () => (capBar.hidden = true);
  $g("gamefa-cap-go").onclick = () => {
    capBar.hidden = true;
    document.querySelector('.modes button[data-mode="setup"]')?.click();
    document.querySelector('button[data-tab="source"]')?.click();
    setTimeout(() => $g("gamefa-source")?.scrollIntoView({ behavior: "smooth", block: "center" }), 150);
  };
  function capNotice(st) {
    if (!st.notice || st.on) return;
    const day = new Date().toISOString().slice(0, 10);
    const key = day + "|" + st.notice;
    if (localStorage.getItem("gamefa-cap-notice") === key) return;
    localStorage.setItem("gamefa-cap-notice", key);
    $g("gamefa-cap-text").textContent = st.notice;
    capBar.hidden = false;
  }
  // 0.2.61 (owner 2026-12-24): the server hears from the lines that another game is being played than the one chosen: said once
  // for each pair, with the button that puts it right
  const wrongBar = $g("gamefa-wrong-bar");
  let wrongNow = null;
  const wrongDone = new Set();
  $g("gamefa-wrong-close").onclick = () => {
    if (wrongNow) wrongDone.add(wrongNow.asked + ">" + wrongNow.game);
    wrongBar.hidden = true;
  };
  $g("gamefa-wrong-go").onclick = () => {
    if (wrongNow) playGame(wrongNow.game);
    wrongBar.hidden = true;
  };
  function wrongGame(w) {
    const now = activeProfile()?.game || "gta6";
    // (chosen right since then, or closed: nothing more is said)
    if (!w || w.asked !== now || !GF_GAMES.includes(w.game) || wrongDone.has(w.asked + ">" + w.game)) {
      wrongBar.hidden = true;
      return;
    }
    wrongNow = w;
    $g("gamefa-wrong-text").textContent = w.text + " ترجمه و دوبله اشتباه می‌آید.";
    $g("gamefa-wrong-go").textContent = "انتخاب " + w.name;
    wrongBar.hidden = false;
  }
  async function packWatch() {
    const st = await invoke("gamefa_offline_status").catch(() => null);
    if (st) {
      packState(st);
      capNotice(st);
      wrongGame(st.wrong);
      if (st.err !== lastErr || st.game + st.pack !== lastPack) {
        lastErr = st.err;
        lastPack = st.game + st.pack;
        sourceDraw();
      }
    }
    if (st && st.busy) {
      clearTimeout(packHide);
      const pc = st.total ? Math.min(100, Math.floor((st.got * 100) / st.total)) : 0;
      $g("gamefa-pack-text").textContent = "در حال دانلود بستهٔ ترجمهٔ آفلاین" + (st.lines > 50000 ? " (نسخهٔ کامل، " + st.lines.toLocaleString("fa-IR") + " جمله)" : "") +
        "… " + pc.toLocaleString("fa-IR") + "٪ (" + (st.got / 1048576).toFixed(1) + " از " + (st.total / 1048576).toFixed(1) + " مگابایت)";
      $g("gamefa-pack-fill").style.width = pc + "%";
      packBar.hidden = false;
      packWas = true;
    } else if (packWas) {
      packWas = false;
      $g("gamefa-pack-text").textContent = st && st.version >= 2 ? "✓ نسخهٔ کامل آفلاین دانلود شد (نسخهٔ " + st.version + ")" : "✓ بستهٔ آفلاین دانلود شد";
      $g("gamefa-pack-fill").style.width = "100%";
      packHide = setTimeout(() => (packBar.hidden = true), 8000);
      sourceDraw();
    }
    setTimeout(packWatch, packWas ? 700 : 3000);
  }
  packWatch();

  async function sourceDraw() {
    const st = await invoke("gamefa_offline_status").catch(() => null);
    if (!st) return;
    // (0.2.62: a game without an offline pack has the online translation only)
    st.on = st.on && st.pack !== false;
    document.querySelectorAll("#gamefa-source button").forEach((b) => {
      b.classList.toggle("on", (b.dataset.off === "1") === !!st.on);
      if (b.dataset.off === "1") b.hidden = st.pack === false;
    });
    $g("gamefa-pack-part").hidden = !st.on;
    const mb = (st.bytes / 1048576).toFixed(0);
    // (a game without a pack: nothing said of one)
    const has = st.pack !== false;
    document.querySelector('#gamefa-source button[data-off="0"] span').textContent = has ? "بسته روی کامپیوتر، و جملهٔ تازه از سرور گیمفا (پیشنهادی)" : "جمله‌ها از سرور گیمفا می‌آید و روی کامپیوتر می‌ماند";
    if (!has) return void ($g("gamefa-source-msg").textContent = "آنلاین: جمله‌هایی که روی همین کامپیوتر مانده فوری می‌آیند و جملهٔ تازه از سرور گیمفا.");
    $g("gamefa-source-msg").textContent = (st.on
      ? "آفلاین: جمله‌های بستهٔ روی همین کامپیوتر فوری و بدون اینترنت می‌آیند؛ جمله‌ای که در بسته نیست اگر اینترنت وصل باشد از سرور گیمفا ترجمه می‌شود و فقط بدون اینترنت انگلیسی می‌ماند. دوبله از سرور است (اینترنت لازم دارد)."
      : "آنلاین: جمله‌های بسته فوری از همین کامپیوتر می‌آیند و فقط جملهٔ تازه از سرور گیمفا پرسیده می‌شود.")
      + (st.busy ? " در حال دانلود بسته… (نوار پایین برنامه)" : st.bytes ? " بستهٔ روی کامپیوتر: " + mb + " مگابایت (جمله‌های تازه روزی یک بار بی‌صدا اضافه می‌شوند)." : " بسته هنوز دانلود نشده؛ چند ثانیه بعد از ورود خودش می‌آید.")
      // (Gamefa PC 0.1.23: «نسخهٔ کامل آفلاین» from version 2, every line of the pack in Persian)
      + (st.version >= 2 ? " ✓ نسخهٔ کامل آفلاین (نسخهٔ " + st.version + ")." : st.version ? " (نسخهٔ " + st.version + "؛ نسخهٔ کامل تا یک ساعت دیگر خودش می‌آید.)" : "");
  }
  document.querySelectorAll("#gamefa-source button").forEach((b) => (b.onclick = async () => {
    await invoke("gamefa_set_offline", { on: b.dataset.off === "1" }).catch(() => {});
    await sourceDraw();
  }));
  sourceDraw();

  // ---- the subscription (Gamefa PC 0.1.29; 0.2.48, owner 2026-12-23: "bought on Android, Windows did not bring it" and
  // "nobody may use it for free"): gamefa's server's word (/sub), the same on every device of the member; asked again when the
  // window comes back to the front, so a subscription bought or approved elsewhere shows at once
  let subAt = 0;
  const subDay = (t) => new Date(t * 1000).toLocaleDateString("fa-IR-u-ca-persian", { day: "numeric", month: "long", year: "numeric" });
  // 0.2.56: a newcomer's free hours (gtr 0.61.0): until when, or how many (as Android's SubShop.newcomer)
  const subHour = (t) => {
    const d = new Date(t * 1000);
    return d.toLocaleTimeString("fa-IR", { hour: "numeric", minute: "2-digit" }) + (d.toDateString() === new Date().toDateString() ? "" : " فردا");
  };
  const subHours = (t) => Math.max(1, Math.round((t - Date.now() / 1000) / 3600)).toLocaleString("fa-IR");
  function subDraw(s) {
    if (!s) return;
    subNow = s;
    myNumber = s.number || 0;
    const line = $g("gf-sub-number");
    if (line) line.replaceWith(numberLine());
    const text = $g("gamefa-sub-text");
    const note = $g("gamefa-sub-note");
    const paid = s.until * 1000 > Date.now();
    const say = (t, color, n) => {
      text.textContent = t;
      text.style.color = color;
      note.textContent = n;
    };
    if (s.stale) say("✗ یک بار به اینترنت وصل شوید", "#ec204b", "مدتی است وضعیت اشتراک شما از سرور گیمفا پرسیده نشده است. به اینترنت وصل شوید و «بررسی اشتراک» را بزنید.");
    else if (paid && s.newcomer && s.begun) say("آزمایش رایگان شما باز است ✓", "#1f9d55", "تا ساعت " + subHour(s.until) + " زیرنویس و دوبله کار می‌کند. برای بعد از آن اشتراک بخرید.");
    else if (paid && s.newcomer) say(subHours(s.until) + " ساعت آزمایش رایگان دارید ✓", "#1f9d55", "زمانش از اولین ورود شما بعد از نصب حساب می‌شود، چه بازی کنید چه نکنید. برای بعد از آن اشتراک بخرید.");
    else if (paid && s.trial) say("رسید شما در حال بررسی است ✓", "#1f9d55", "تا ساعت " + new Date(s.trial * 1000).toLocaleTimeString("fa-IR", { hour: "numeric", minute: "2-digit" }) + " (" + subDay(s.trial) + ") همه چیز باز است؛ بعد از تأیید، اشتراک خودش شروع می‌شود.");
    else if (paid) say("اشتراک شما فعال است ✓", "#1f9d55", "تا " + subDay(s.until) + " (" + Math.max(1, Math.ceil((s.until * 1000 - Date.now()) / 86400000)).toLocaleString("fa-IR") + " روز دیگر)؛ روی موبایل هم با همین حساب فعال است.");
    else if (s.free) say("ترجمه فعلاً برای همه رایگان است 🎉", "#1f9d55", "ترجمه بعداً برای مشترک‌ها خواهد بود. تا آن موقع بدون اشتراک از همهٔ امکانات استفاده کنید.");
    else if (s.waiting) say("رسید شما هنوز تأیید نشده است", "#ec204b", "مهلت موقت تمام شد؛ بعد از تأیید گیمفا، ترجمه خودش باز می‌شود.");
    else say("✗ اشتراک ندارید", "#ec204b", "برای زیرنویس و دوبلهٔ فارسی (آنلاین و آفلاین) باید اشتراک بخرید. اگر با موبایل خریده‌اید، این‌جا هم با همان حساب وارد شوید.");
    $g("gamefa-sub-bar").hidden = !!s.active;
    if (s.active) $g("gamefa-subgate").hidden = true;
    gold(s);
  }
  const subAsk = (now) => {
    if (now) subAt = Date.now();
    return invoke("gamefa_sub", { now }).then(subDraw).catch(() => {});
  };
  subAsk(false);
  setTimeout(() => subAsk(false), 15000);
  setInterval(() => subAsk(false), 60000); // (the app itself asks the server every few minutes)
  addEventListener("focus", () => {
    if (Date.now() - subAt < 30000 || !subNow || !gate.hidden) return;
    subAsk(true).then(() => $g("gf-sec-subscription").open && !pay.busy && !pay.file && shopLoad());
  });
  listen("gamefa-login", () => setTimeout(() => subAsk(true), 1500));
  $g("gamefa-sub-check").onclick = async () => {
    $g("gamefa-sub-check").disabled = true;
    $g("gamefa-sub-msg").textContent = "در حال پرسیدن از سرور گیمفا…";
    await subAsk(true);
    if (!pay.busy && !pay.file) await shopLoad();
    $g("gamefa-sub-msg").textContent = "";
    $g("gamefa-sub-check").disabled = false;
  };
  // the message of the phone's (0.6.31): before a game is started without a subscription, with the way to buy one
  const subClosed = () => !!subNow && !subNow.active;
  function subGate() {
    $g("gamefa-subgate-text").textContent = subNow.stale ? "مدتی است برنامه به اینترنت وصل نشده است؛ یک بار وصل شوید تا اشتراک شما بررسی شود."
      : subNow.waiting ? "مهلت موقت شما تمام شد و رسیدتان هنوز در انتظار تأیید گیمفاست. بعد از تأیید، ترجمه باز می‌شود."
      : "برای استفاده از زیرنویس و دوبلهٔ فارسی باید اشتراک بخرید. اگر با موبایل خریده‌اید، این‌جا هم با همان حساب وارد شوید.";
    $g("gamefa-subgate-go").textContent = subNow.stale || subNow.waiting ? "دیدن وضعیت" : "خرید اشتراک";
    $g("gamefa-subgate").hidden = false;
  }
  document.addEventListener("click", (e) => {
    if (!subClosed() || !e.target.closest('.modes button[data-mode="play"], .gf-start3, #gamefa-xbox-play')) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    subGate();
    // (approved a moment ago: the message goes by itself)
    if (Date.now() - subAt > 10000) subAsk(true);
  }, true);
  $g("gamefa-subgate-close").onclick = () => ($g("gamefa-subgate").hidden = true);
  $g("gamefa-subgate-go").onclick = () => {
    $g("gamefa-subgate").hidden = true;
    $g("gamefa-sub-go").click();
  };
  $g("gamefa-sub-go").onclick = () => {
    document.querySelector('.modes button[data-mode="setup"]')?.click();
    document.querySelector('button[data-tab="guide"]')?.click();
    $g("gf-sec-subscription").open = true;
    setTimeout(() => $g("gamefa-sub-box")?.scrollIntoView({ behavior: "smooth", block: "center" }), 150);
  };

  // ---- the guide's two tabs (Gamefa PC 0.1.61, owner 2026-12-04: "the first tab the app's info, update and sending a
  // report to support; the second the guides; much tidier"): each part belongs to one tab; a part opened from elsewhere
  // (a support answer, the subscription) brings its tab along
  const GF_APP_SECS = ["gf-sec-account", "gf-sec-support", "gf-sec-news", "gf-sec-subscription", "gf-sec-update", "gf-sec-changes"];
  const gfGroup = (el) => (GF_APP_SECS.includes(el.id) || el.classList.contains("gf-in-app") ? "app" : "help");
  function gfGtab(name) {
    document.querySelectorAll("#tab-guide .gf-gtab").forEach((b) => b.classList.toggle("on", b.dataset.gtab === name));
    document.querySelectorAll("#tab-guide details.gf-sec, #tab-guide .gf-in-app, #tab-guide .gf-in-help").forEach((el) => {
      el.hidden = (el.classList.contains("gf-in-help") ? "help" : gfGroup(el)) !== name;
    });
    const v = $g("app-version")?.textContent || "";
    if ($g("gamefa-about-ver")) $g("gamefa-about-ver").textContent = v.replace(/^v/i, "");
  }
  document.querySelectorAll("#tab-guide .gf-gtab").forEach((b) => b.addEventListener("click", () => gfGtab(b.dataset.gtab)));
  document.querySelectorAll("#tab-guide details.gf-sec").forEach((d) => d.addEventListener("toggle", () => {
    if (d.open && d.hidden) gfGtab(gfGroup(d));
  }));
  gfGtab("app");
  setTimeout(() => gfGtab(document.querySelector("#tab-guide .gf-gtab.on")?.dataset.gtab || "app"), 1500);

  // ---- the guide (Gamefa PC 0.1.32, owner 2026-11-24: "each part a button that opens its curtain"): one part open at a
  // time, brought to the top when it opens
  document.querySelectorAll("#tab-guide details.gf-sec").forEach((d) => d.addEventListener("toggle", () => {
    if (!d.open) return;
    document.querySelectorAll("#tab-guide details.gf-sec").forEach((o) => o !== d && (o.open = false));
    // (0.1.36, owner 2026-11-24: "to the top of the part that opened, not in the middle": after the others have closed)
    requestAnimationFrame(() => requestAnimationFrame(() => d.scrollIntoView({ behavior: "smooth", block: "start" })));
  }));

  // ---- support (owner 2026-11-23: "sending a message to support and getting its answer in the Windows app too; support
  // apart in the guide, its answer there; a number or a message at the top when it is answered")
  const KEPT = "gamefa-replies";
  const kept = () => {
    try { return JSON.parse(localStorage.getItem(KEPT) || "[]"); } catch { return []; }
  };
  let fresh = [];
  let barClosed = false;
  function drawReplies() {
    const box = $g("gamefa-support-replies");
    box.innerHTML = "";
    const all = [...fresh, ...kept().filter((k) => !fresh.some((f) => f.id === k.id))].slice(0, 20);
    for (const r of all) {
      const d = document.createElement("div");
      d.className = "gf-reply" + (fresh.some((f) => f.id === r.id) ? " new" : "");
      const qq = document.createElement("div");
      qq.className = "muted small";
      qq.textContent = "پیام شما: " + (r.question || "");
      const a = document.createElement("div");
      a.className = "gf-a";
      a.textContent = "پشتیبانی: " + (r.text || "");
      d.append(qq, a);
      box.append(d);
    }
    const n = fresh.length;
    $g("gamefa-guide-badge").hidden = !n;
    $g("gamefa-guide-badge").textContent = String(n);
    if ($g("gamefa-gtab-badge")) { $g("gamefa-gtab-badge").hidden = !n; $g("gamefa-gtab-badge").textContent = String(n); }
    $g("gamefa-support-badge").hidden = !n;
    $g("gamefa-support-badge").textContent = String(n);
    $g("gamefa-reply-bar").hidden = !n || barClosed;
  }
  async function checkReplies() {
    try {
      const r = await invoke("gamefa_support_replies");
      const got = (r && r.replies) || [];
      if (got.some((x) => !fresh.some((f) => f.id === x.id))) barClosed = false;
      fresh = got;
      drawReplies();
    } catch {}
  }
  // (read: kept on this PC, and the server stops sending them; a few seconds after the guide is opened)
  let seenTimer = 0;
  function markSeen() {
    if (!fresh.length) return;
    const all = [...fresh, ...kept().filter((k) => !fresh.some((f) => f.id === k.id))];
    try { localStorage.setItem(KEPT, JSON.stringify(all.slice(0, 50))); } catch {}
    for (const r of fresh) invoke("gamefa_reply_seen", { id: r.id }).catch(() => {});
    fresh = [];
    setTimeout(drawReplies, 4000);
  }
  function openSupport() {
    supportPart("message");
    document.querySelector('.modes button[data-mode="setup"]')?.click();
    document.querySelector('button[data-tab="guide"]')?.click();
    $g("gf-sec-support").open = true;
    setTimeout(() => $g("gamefa-support").scrollIntoView({ behavior: "smooth", block: "start" }), 100);
  }
  document.querySelector('button[data-tab="guide"]')?.addEventListener("click", () => {
    // (0.1.32: the guide's parts are closed; a new answer opens «پشتیبانی», so it is seen before it is marked read)
    if (fresh.length) $g("gf-sec-support").open = true;
    clearTimeout(seenTimer);
    seenTimer = setTimeout(markSeen, 5000);
  });
  $g("gamefa-reply-open").onclick = openSupport;
  $g("gamefa-reply-close").onclick = () => {
    barClosed = true;
    $g("gamefa-reply-bar").hidden = true;
  };
  // Gamefa PC 0.1.22 (owner 2026-11-23: "the support history is not in the PC app"): every answer, seen or not, the
  // newest first, with its question and day (gtr /replies?all=1, as the phone's «تاریخچهٔ جواب‌های پشتیبانی»)
  $g("gamefa-support-history-btn").onclick = async () => {
    const box = $g("gamefa-support-history");
    if (!box.hidden) {
      box.hidden = true;
      return;
    }
    const msg = $g("gamefa-support-history-msg");
    msg.textContent = "در حال گرفتن…";
    try {
      const r = await invoke("gamefa_support_history");
      const all = (r && r.replies) || [];
      box.innerHTML = "";
      const day = (t) => {
        try {
          return new Date(t * 1000).toLocaleString("fa-IR", { timeZone: "Asia/Tehran", dateStyle: "medium", timeStyle: "short" });
        } catch {
          return "";
        }
      };
      for (const x of all) {
        const d = document.createElement("div");
        d.className = "gf-reply";
        const qq = document.createElement("div");
        qq.className = "muted small";
        qq.textContent = "پیام شما" + (x.asked ? " (" + day(x.asked) + ")" : "") + ": " + (x.question || "");
        const a = document.createElement("div");
        a.className = "gf-a";
        a.textContent = "پشتیبانی" + (x.at ? " (" + day(x.at) + ")" : "") + ": " + (x.text || "");
        d.append(qq, a);
        box.append(d);
      }
      msg.textContent = all.length ? all.length + " جواب" : "هنوز جوابی از پشتیبانی نگرفته‌اید.";
      box.hidden = !all.length;
    } catch (e) {
      msg.textContent = String(e);
    }
  };
  // ---- Gamefa PC 0.2.24 (owner 2026-12-17: "players can send a picture or a video up to 10 MB too; kept 15 days"): the
  // files go first, in pieces (a piece lost on a weak connection is sent again alone), then the message names them
  const ATT_MAX = 10 * 1024 * 1024, ATT_FILES = 3, ATT_PIECE = 190 * 1024;
  let atts = []; // {file, id}
  let attBusy = false;
  const faNum = (n) => String(n).replace(".", "٫").replace(/[0-9]/g, (d) => "۰۱۲۳۴۵۶۷۸۹"[d]);
  const isVideo = (f) => f.type.startsWith("video/") || /\.mkv$/i.test(f.name);
  function drawAtts() {
    const box = $g("gamefa-attach-list");
    box.querySelectorAll("img").forEach((i) => URL.revokeObjectURL(i.src));
    box.innerHTML = "";
    for (const x of atts) {
      const d = document.createElement("div");
      d.className = "gf-att";
      if (isVideo(x.file)) d.append("🎬");
      else {
        const i = document.createElement("img");
        i.alt = "";
        i.src = URL.createObjectURL(x.file);
        d.append(i);
      }
      const n = document.createElement("bdi");
      n.textContent = x.file.name;
      const m = document.createElement("span");
      m.className = "muted small";
      m.textContent = faNum(Math.max(0.1, x.file.size / 1048576).toFixed(1)) + " مگابایت";
      const b = document.createElement("button");
      b.textContent = "✕";
      b.title = "حذف";
      b.onclick = () => {
        if (attBusy) return;
        atts = atts.filter((y) => y !== x);
        drawAtts();
      };
      d.append(n, m, b);
      box.append(d);
    }
    $g("gamefa-attach-add").disabled = attBusy || atts.length >= ATT_FILES;
  }
  $g("gamefa-attach-add").onclick = () => $g("gamefa-attach-file").click();
  $g("gamefa-attach-file").onchange = () => {
    let said = "";
    for (const f of $g("gamefa-attach-file").files) {
      if (atts.length >= ATT_FILES) said = "حداکثر ۳ عکس یا ویدیو با هر پیام.";
      else if (!f.type.startsWith("image/") && !isVideo(f)) said = "فقط عکس یا ویدیو می‌شود فرستاد.";
      else if (!f.size) said = "این فایل خالی است.";
      else if (f.size > ATT_MAX) said = "«" + f.name + "» بیشتر از ۱۰ مگابایت است؛ ویدیو را کوتاه‌تر کنید (چند ثانیه از همان لحظهٔ مشکل کافی است).";
      else atts.push({ file: f, id: "" });
    }
    $g("gamefa-attach-file").value = "";
    $g("gamefa-support-msg").textContent = said;
    drawAtts();
  };
  const b64 = (blob) => new Promise((ok, no) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result).split(",")[1] || "");
    r.onerror = () => no("فایل خوانده نشد؛ آن را حذف و دوباره انتخاب کنید.");
    r.readAsDataURL(blob);
  });
  async function sendAtt(x, say) {
    let id = "", at = 0, tries = 0;
    for (;;) {
      say(Math.floor((at * 100) / x.file.size));
      const piece = await b64(x.file.slice(at, at + ATT_PIECE));
      const r = await invoke("gamefa_support_attach", { id, size: x.file.size, at, piece });
      if (r.done) {
        x.id = r.id;
        return;
      }
      if (typeof r.got === "number") {
        id = r.id;
        at = r.got;
      }
      if (!r.retry) tries = 0;
      else if (++tries > 6) throw "عکس یا ویدیو فرستاده نشد؛ اینترنت را بررسی کنید و دوباره «ارسال» را بزنید.";
      else await new Promise((ok) => setTimeout(ok, 1000 * tries));
    }
  }
  // ---- buying the subscription (Gamefa PC 0.2.43, owner 2026-12-19/22): a plan, the money sent card to card, a picture of
  // the receipt; it starts when gamefa approves it. Shown where the server has opened it to this member
  const shop = $g("gamefa-shop");
  const elt = (tag, text, cls) => {
    const x = document.createElement(tag);
    if (text) x.textContent = text;
    if (cls) x.className = cls;
    return x;
  };
  const faMoney = (n) => n.toLocaleString("fa-IR");
  const faDay = (t) => new Date(t * 1000).toLocaleDateString("fa-IR-u-ca-persian", { day: "numeric", month: "long", year: "numeric" });
  const card4 = (n) => n.replace(/(.{4})(?=.)/g, "$1 ");
  // 0.2.54 (owner 2026-12-23: "sheba or account to account too, 4 of them, and I write the title myself"; the bank's logo; the
  // payment's kind said with the receipt): gtr 0.65.0's `pay`; the cards alone from a server before it
  const payTo = (j) => j.pay || {
    how: "مبلغ را کارت‌به‌کارت کنید:", ask: "", ways: [],
    places: (j.cards || (j.card ? [j.card] : [])).map((x) => ({ title: "بانک " + x.bank, who: "بانک " + x.bank + " · به نام " + x.owner, logo: "", numbers: [{ label: "شمارهٔ کارت", number: x.number, show: card4(x.number), note: "" }] })),
  };
  const payLogo = (p, size) => {
    if (!/^data:image\/(png|jpeg|webp);base64,/.test(p.logo || "")) return "";
    const i = elt("img");
    i.alt = "";
    i.src = p.logo;
    i.style.cssText = `width:${size}px;height:${size}px;object-fit:contain;background:#fff;border-radius:9px;padding:3px;box-sizing:border-box;vertical-align:middle;margin-inline-end:8px`;
    return i;
  };
  // 0.2.56 (owner 2026-12-23: "my Telegram id for the subscription only"): a button where the owner has written one in the panel
  const tgHelp = (j) => {
    const id = (/^https:\/\/t\.me\/(\w{4,40})$/.exec(j.support?.url || "") || [])[1];
    if (!id) return [];
    const p = elt("p");
    const b = elt("button", "پشتیبانی تلگرامی (فقط اشتراک)", "gamefa-btn gamefa-btn-tiny");
    b.onclick = () => invoke("gamefa_open_telegram", { id }).catch((e) => (b.textContent = String(e)));
    p.append(b);
    return [p];
  };
  const pay = { plan: "m12", to: 0, way: "", file: null, id: "", card: "", busy: false };
  // 0.2.74 (owner 2026-12-25: "the member must be able to see their own receipt, with a button on the subscription page"): the picture
  // under the button; pressed again it goes
  function seeReceipt(p) {
    const box = elt("div");
    const b = elt("button", "دیدن رسید", "gamefa-btn gamefa-btn-tiny");
    const out = elt("div");
    b.onclick = async () => {
      if (out.firstChild) {
        out.innerHTML = "";
        b.textContent = "دیدن رسید";
        return;
      }
      b.disabled = true;
      b.textContent = "در حال گرفتن عکس…";
      try {
        const i = elt("img");
        i.alt = "رسید";
        i.style.cssText = "display:block;max-width:min(100%,420px);border-radius:10px;margin-top:8px";
        i.src = await invoke("gamefa_sub_receipt", { id: p.id });
        await i.decode().catch(() => Promise.reject("عکس این رسید روی این کامپیوتر باز نمی‌شود."));
        out.append(i);
        b.textContent = "بستن رسید";
      } catch (e) {
        out.append(elt("p", String(e), "small"));
        b.textContent = "بستن";
      }
      b.disabled = false;
    };
    box.append(b, out);
    return box;
  }
  function shopDraw(j, said) {
    shop.innerHTML = "";
    shop.hidden = !!j.closed;
    if (j.closed) return;
    // 0.2.67 (F219): the login ended (another computer took its place): why, and the way back in
    if (j.gone) {
      const again = elt("button", "ورود دوباره", "gamefa-btn");
      again.onclick = logOut;
      shop.append(elt("p", j.gone), again);
      return;
    }
    // 0.2.49 (owner 2026-12-23: "once it is active: no card numbers and no receipt until it ends; only the dates")
    const mine = j.active && !j.trial;
    shop.append(elt("p", mine ? "اشتراک من" : "خرید اشتراک", "gf-shop-t"));
    shop.firstChild.style.fontWeight = "bold";
    if (mine) {
      const m = j.mine || {};
      const t = elt("div", "", "gf-paycard");
      for (const [what, v] of [["مدت", m.plan], ["مبلغ", m.amount || (m.price && faMoney(m.price) + " تومان")], ["تاریخ واریز", m.paid_at && faDay(m.paid_at)],
        ["شروع اشتراک", m.start && faDay(m.start)], ["پایان اشتراک", faDay(j.until)],
        ["باقی‌مانده", faNum(Math.max(1, Math.ceil((j.until * 1000 - Date.now()) / 86400000))) + " روز"], ["شمارهٔ اشتراک", j.number && String(j.number)]]) {
        if (!v) continue;
        const l = elt("div");
        l.style.cssText = "display:flex;justify-content:space-between;gap:12px;padding:4px 0";
        l.append(elt("span", what, "muted"), elt("b", v));
        t.append(l);
      }
      const seen = (j.pays || []).find((p) => p.pic);
      shop.append(t, ...(seen ? [seeReceipt(seen)] : []), ...tgHelp(j), elt("p", "با همین حساب روی یک موبایل، یک کامپیوتر و یک تلویزیون (برنامهٔ گیمفا بدون گوشی) کار می‌کند. بعد از پایان اشتراک، خرید دوباره همین‌جا باز می‌شود.", "muted small"));
      return;
    }
    const msg = elt("p", said || "", "small");
    const where = payTo(j);
    // 0.2.56: a newcomer's free hours, the shop open meanwhile
    if (j.newcomer && j.newcomer.until * 1000 > Date.now()) {
      const free = elt("p", j.newcomer.start
        ? "آزمایش رایگان شما تا ساعت " + subHour(j.newcomer.until) + " باز است ✓ زیرنویس و دوبله کار می‌کند. برای بعد از آن، همین‌جا اشتراک بخرید."
        : subHours(j.newcomer.until) + " ساعت آزمایش رایگان دارید ✓ زمانش از اولین ورود شما بعد از نصب حساب می‌شود، چه بازی کنید چه نکنید. برای بعد از آن، همین‌جا اشتراک بخرید.");
      free.style.cssText = "color:#1f9d55;font-weight:700";
      shop.append(free);
    }
    if (j.waiting) shop.append(elt("p", j.trial
      ? "رسید شما رسید ✓ تا ساعت " + new Date(j.trial * 1000).toLocaleTimeString("fa-IR", { hour: "numeric", minute: "2-digit" }) + " (" + faDay(j.trial) + ") می‌توانید از همه چیز استفاده کنید تا گیمفا رسید را بررسی کند. بعد از تأیید، اشتراک خودش شروع می‌شود."
      : "رسید شما رسید و در انتظار تأیید گیمفاست. بعد از تأیید، اشتراک خودش شروع می‌شود."));
    else if (!where.places.length) shop.append(elt("p", "جای واریز گیمفا هنوز ثبت نشده است (پیشخوان: «اشتراک» › «کارت‌ها و تنظیمات»).", "muted small"));
    else {
      // (owner 2026-12-23: "write in red: send the receipt's picture right here, so the subscription is activated")
      const red = elt("p", "لطفاً عکس رسید واریزی را در همین قسمت ارسال کنید تا اشتراک شما فعال شود.");
      red.style.cssText = "color:#ec204b;font-weight:700";
      shop.append(red);
      // 0.2.55 (owner 2026-12-23: "under the red title write: as far as possible by sheba or inside the bank"): gtr's words
      if (where.ask) {
        const wish = elt("p", where.ask);
        wish.style.cssText = red.style.cssText;
        shop.append(wish);
      }
      shop.append(elt("p", "۱. مدت اشتراک را انتخاب کنید:"));
      const plans = elt("div", "", "gf-plans");
      const sum = elt("b");
      const rial = elt("span");
      const copied = async (b, t) => {
        const was = b.dataset.t || (b.dataset.t = b.textContent);
        const ok = await navigator.clipboard.writeText(t).then(() => true, () => false);
        b.textContent = ok ? "کپی شد ✓" : "کپی نشد";
        setTimeout(() => (b.textContent = was), 2000);
      };
      const copyRial = elt("button", "کپی مبلغ به ریال", "gamefa-btn gamefa-btn-tiny");
      const here = () => where.places[pay.to < where.places.length ? pay.to : 0] || {};
      const mark = () => {
        const at = here();
        const p = j.plans.find((x) => x.id === (at.plan || pay.plan)) || j.plans[0];
        pay.plan = p.id;
        [...plans.children].forEach((b) => b.classList.toggle("on", b.dataset.id === p.id));
        // (the banks' apps ask for the amount in rials: both said, the rials copied)
        // 0.2.78 (owner 2026-12-27: "PayPal too, 5 dollars, for a year only"): such a place has its own money, plan and way
        sum.textContent = at.amount || faMoney(p.price) + " تومان";
        rial.textContent = " = " + faMoney(p.price * 10) + " ریال";
        rial.hidden = copyRial.hidden = !!at.amount;
        copyRial.onclick = () => copied(copyRial, String(p.price * 10));
      };
      for (const p of j.plans) {
        const b = elt("button");
        b.dataset.id = p.id;
        b.append(elt("b", p.name), faMoney(p.price) + " تومان");
        b.onclick = () => {
          if (pay.busy) return;
          pay.plan = p.id;
          if (here().plan && here().plan !== p.id) showCard(Math.max(0, where.places.findIndex((x) => !x.plan)));
          else mark();
        };
        plans.append(b);
      }
      const l3 = elt("p", "مبلغ: ");
      l3.append(sum, rial, " ", copyRial);
      const to = where.places.map((x) => {
        const box = elt("div", "", "gf-paycard");
        const l1 = elt("div");
        l1.append(payLogo(x, 48), elt("b", x.who));
        box.append(l1);
        // 0.2.55 (owner 2026-12-23: "an icon before the card's, the sheba's and the account's number, not the copy button; and write: to
        // copy, press the icon")
        // (owner 2026-12-29: not over PayPal's: "contact the support" and the id, nothing more; only what was copied is said there)
        const tip = x.way ? "" : "برای کپی، روی آیکن کنار شماره بزنید.";
        const hint = elt("div", tip, "muted small");
        hint.style.textAlign = "center";
        // (gtr 0.82.2, PayPal's «با پشتیبانی تماس بگیرید»: words, nothing to copy)
        // 0.2.87 (owner 2026-12-29, PayPal: "no copy button there, only a button that opens the support's Telegram")
        const tgOf = (n) => (/^https:\/\/t\.me\/(\w{4,40})$/.exec(n.number || "") || [])[1];
        if (x.numbers.some((n) => n.copy !== false && !tgOf(n))) box.append(hint);
        for (const n of x.numbers) {
          const num = elt("bdi", n.show);
          num.dir = "ltr";
          // (owner 2026-12-23: "the sheba small, without spaces, on one line")
          num.style.cssText = "text-align:center;" + (n.show.length > 22 ? "white-space:nowrap;font-size:clamp(12px,1.2vw,16px)" : "white-space:nowrap;font-size:clamp(13px,1.15vw,18px)");
          const copy = elt("button", "", "gf-copy");
          copy.title = "کپی " + n.label;
          copy.setAttribute("aria-label", copy.title);
          const sign = (d) => (copy.innerHTML = `<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${d}"/></svg>`);
          const SHEETS = "M8 8h12v12H8zM4 16V5a1 1 0 0 1 1-1h11";
          sign(SHEETS);
          copy.onclick = async () => {
            const ok = await navigator.clipboard.writeText(n.number).then(() => true, () => false);
            sign(ok ? "M5 13l4 4L19 7" : "M6 6l12 12M18 6L6 18");
            hint.textContent = ok ? n.label + " کپی شد ✓" : "کپی نشد؛ آن را با ماوس انتخاب کنید.";
            setTimeout(() => {
              sign(SHEETS);
              hint.textContent = tip;
            }, 2000);
          };
          const row = elt("div");
          row.style.cssText = "display:flex;align-items:center;justify-content:center;gap:10px";
          const tg = tgOf(n);
          if (tg) {
            const go = elt("button", "باز کردن تلگرام پشتیبانی", "gamefa-btn");
            go.style.marginTop = "6px";
            go.onclick = () => invoke("gamefa_open_telegram", { id: tg }).catch((e) => (go.textContent = String(e)));
            row.append(go);
          } else {
            if (n.copy !== false) row.append(copy);
            row.append(num);
          }
          const l = elt("div");
          l.style.cssText = "margin-top:8px;text-align:center";
          l.append(elt("span", tg ? n.label.replace(/؛ آیدی$/, "") : n.label, "muted small"), row);
          if (n.note) l.append(elt("div", n.note, "muted small"));
          box.append(l);
        }
        return box;
      });
      // 0.2.50 (owner 2026-12-23: "the cards as tabs, not all at once"); 0.2.54: his own titles, the bank's logo
      const tabs = elt("div", "", "gf-plans");
      const showCard = (n) => {
        pay.to = n < to.length ? n : 0;
        to.forEach((b, i) => (b.hidden = i !== pay.to));
        [...tabs.children].forEach((b, i) => {
          b.classList.toggle("on", i === pay.to);
          b.setAttribute("aria-pressed", i === pay.to);
        });
        mark();
        askWay();
      };
      if (to.length > 1) to.forEach((_, i) => {
        const b = elt("button");
        const t = elt("b", where.places[i].title);
        const g = payLogo(where.places[i], 30);
        if (g) t.prepend(g);
        b.append(t);
        b.onclick = () => !pay.busy && showCard(i);
        tabs.append(b);
      });
      // 0.2.54: how it was sent (a sheba keeps the app open longer): asked where there is more than one way
      const ways = elt("div", "", "gf-plans");
      const whichWay = elt("p");
      const picStep = elt("p");
      const kinds = where.ways.filter((w) => !where.places.some((x) => x.way === w.id));
      const askWay = () => {
        ways.hidden = whichWay.hidden = !!here().way || kinds.length < 2;
        const n = j.back_days ? 4 : 3;
        whichWay.textContent = faNum(n) + ". واریز را با کدام روش انجام دادید؟";
        picStep.textContent = faNum(whichWay.hidden ? n : n + 1) + ". عکس رسید:";
      };
      const markWay = () => [...ways.children].forEach((b) => {
        b.classList.toggle("on", b.dataset.way === pay.way);
        b.setAttribute("aria-pressed", b.dataset.way === pay.way);
      });
      for (const w of kinds) {
        const b = elt("button");
        b.dataset.way = w.id;
        b.append(elt("b", w.name));
        if (w.note) b.append(elt("span", w.note, "small"));
        b.onclick = () => {
          if (pay.busy) return;
          pay.way = w.id;
          msg.textContent = "";
          markWay();
        };
        ways.append(b);
      }
      markWay();
      showCard(pay.to || 0);
      const card = elt("input");
      card.type = "text";
      card.dir = "ltr";
      card.inputMode = "numeric";
      card.maxLength = 25;
      card.placeholder = "۱۶ رقم روی کارت خودتان";
      card.value = pay.card;
      card.oninput = () => (pay.card = card.value);
      const file = elt("input");
      file.type = "file";
      file.accept = "image/*";
      file.hidden = true;
      // 0.2.62 (owner 2026-12-24: "bigger, about as the sending one; and sending with no picture opens the choice")
      const pick = elt("button", pay.file ? "عوض کردن عکس" : "🖼 انتخاب عکس رسید", "gamefa-btn gamefa-btn-pick");
      const pic = elt("div");
      const showPic = () => {
        pic.querySelectorAll("img").forEach((i) => URL.revokeObjectURL(i.src));
        pic.innerHTML = "";
        if (!pay.file) return;
        const i = elt("img");
        i.alt = "رسید";
        i.src = URL.createObjectURL(pay.file);
        i.style.cssText = "max-width:220px;max-height:260px;border-radius:10px;margin-top:8px";
        pic.append(i);
      };
      showPic();
      pick.onclick = () => !pay.busy && file.click();
      file.onchange = () => {
        const f = file.files[0];
        file.value = "";
        if (!f) return;
        if (!f.type.startsWith("image/")) return void (msg.textContent = "فقط عکس رسید را انتخاب کنید.");
        if (f.size > ATT_MAX) return void (msg.textContent = "این عکس بیشتر از ۱۰ مگابایت است؛ از آن اسکرین‌شات بگیرید.");
        pay.file = f;
        pay.id = "";
        msg.textContent = "عکس رسید انتخاب شد ✓ حالا «پرداخت کردم، ارسال رسید» را بزنید.";
        pick.textContent = "عوض کردن عکس";
        showPic();
      };
      const send = elt("button", "پرداخت کردم، ارسال رسید", "gamefa-btn");
      send.onclick = async () => {
        if (pay.busy) return;
        const d = pay.card.replace(/[۰-۹]/g, (c) => "۰۱۲۳۴۵۶۷۸۹".indexOf(c)).replace(/[٠-٩]/g, (c) => "٠١٢٣٤٥٦٧٨٩".indexOf(c)).replace(/\D/g, "");
        if (j.back_days && d.length !== 16) return void (msg.textContent = "۱۶ رقم کارتی را که با آن پرداخت کردید بنویسید.");
        const sent = here().way || (kinds.length === 1 ? kinds[0].id : kinds.some((w) => w.id === pay.way) ? pay.way : "");
        if (kinds.length && !sent) return void (msg.textContent = "نوع واریز را انتخاب کنید: " + kinds.map((w) => w.name).join("، ") + ".");
        if (!pay.file) {
          msg.textContent = "عکس رسید را انتخاب کنید.";
          file.click();
          return;
        }
        pay.busy = send.disabled = true;
        try {
          if (!pay.id) {
            const x = { file: pay.file, id: "" };
            await sendAtt(x, (p) => (msg.textContent = "در حال فرستادن عکس رسید: " + faNum(p) + "٪"));
            pay.id = x.id;
          }
          msg.textContent = "در حال ثبت…";
          const r = await invoke("gamefa_sub_shop", { pay: { plan: pay.plan, attach: pay.id, way: sent, ...(j.back_days ? { card: d } : {}) } });
          Object.assign(pay, { file: null, id: "", card: "", way: "", busy: false });
          shopDraw(r, "رسید شما ثبت شد ✓");
          subAsk(true);
        } catch (e) {
          pay.id = ""; // (the picture goes again with the next try)
          pay.busy = send.disabled = false;
          msg.textContent = String(e);
        }
      };
      shop.append(plans, elt("p", "۲. " + where.how), l3, ...(to.length > 1 ? [tabs] : []), ...to,
        ...(j.back_days ? [elt("p", faNum(3) + ". شمارهٔ کارتی که با آن پرداخت کردید (فقط برای برگرداندن پول):"), card] : []),
        whichWay, ways, picStep, pick, file, pic, elt("p"), send);
    }
    shop.append(msg, elt("p", "اشتراک بعد از بررسی رسید شروع می‌شود." + (j.back_days ? " تا " + faNum(j.back_days) + " روز بعد از تأیید، با پیام به پشتیبانی کل پول به همان کارت برمی‌گردد. شمارهٔ کارت و عکس رسید بعد از این مهلت پاک می‌شوند." : ""), "muted small"));
    if (j.pays?.length) {
      const l = elt("details");
      l.append(elt("summary", "پرداخت‌های من"));
      for (const p of j.pays) l.append(elt("p", faDay(p.at) + "، " + p.plan + " (" + (p.amount || faMoney(p.price) + " تومان") + ") · " + p.text + (p.why ? ": " + p.why : ""), "small"), ...(p.pic ? [seeReceipt(p)] : []));
      shop.append(l);
    }
    const again = elt("button", "تازه کردن", "gamefa-btn gamefa-btn-tiny");
    again.onclick = () => !pay.busy && shopLoad();
    shop.append(...tgHelp(j), again);
  }
  function shopLoad() {
    return invoke("gamefa_sub_shop", { pay: null }).then((j) => shopDraw(j), (e) => {
      shop.innerHTML = "";
      shop.append(elt("p", String(e), "small"));
      const again = elt("button", "تلاش دوباره", "gamefa-btn gamefa-btn-tiny");
      again.onclick = shopLoad;
      shop.append(again);
      shop.hidden = false;
    });
  }
  $g("gf-sec-subscription").addEventListener("toggle", (e) => {
    if (!e.target.open || pay.busy) return;
    subAsk(true);
    shopLoad();
  });
  listen("gamefa-login", () => $g("gf-sec-subscription").open && setTimeout(shopLoad, 1500));
  {
    // Gamefa PC 0.2.47: the choice of server (0.2.52: in the main app too)
    const names = { auto: "خودکار", ir: "ایران", tr: "ترکیه" };
    const srv = (j) => {
      $g("gamefa-server").value = j.choice;
      const other = (j.choice === "tr" && j.now !== "tr") || (j.choice === "ir" && j.now === "tr");
      $g("gamefa-server-now").textContent = "الان: " + names[j.now] + (j.ms > 0 ? " (" + j.ms + " میلی‌ثانیه)" : "")
        + (other ? " · سرور انتخابی جواب نمی‌دهد؛ تا برگشتنش از سرور دیگر استفاده می‌شود." : "");
    };
    $g("gamefa-server-box").hidden = false;
    $g("gf-sec-account").addEventListener("toggle", (e) => e.target.open && invoke("gamefa_server", { choice: null }).then(srv).catch(() => {}));
    $g("gamefa-server").onchange = () => {
      const sel = $g("gamefa-server");
      sel.disabled = true;
      $g("gamefa-server-now").textContent = "در حال بررسی…";
      invoke("gamefa_server", { choice: sel.value }).then(srv, (e) => { $g("gamefa-server-now").textContent = String(e); })
        .finally(() => { sel.disabled = false; });
    };
  }

  $g("gamefa-support-send").onclick = async () => {
    const t = $g("gamefa-support-text").value.trim();
    const msg = $g("gamefa-support-msg");
    if (t.length < 3) {
      msg.textContent = "اول مشکلتان را بنویسید (چند کلمه).";
      return;
    }
    $g("gamefa-support-send").disabled = true;
    attBusy = true;
    drawAtts();
    try {
      for (const [n, x] of atts.entries()) {
        if (x.id) continue;
        const what = (isVideo(x.file) ? "ویدیو" : "عکس") + (atts.length > 1 ? " " + faNum(n + 1) + " از " + faNum(atts.length) : "");
        await sendAtt(x, (p) => (msg.textContent = "در حال فرستادن " + what + ": " + faNum(p) + "٪"));
      }
      msg.textContent = "در حال ارسال…";
      await invoke("gamefa_support_send", { message: t, attach: atts.map((x) => x.id) });
      $g("gamefa-support-text").value = "";
      atts = [];
      msg.textContent = "پیام شما رسید ✓ جواب همین‌جا می‌آید.";
    } catch (e) {
      msg.textContent = String(e);
    }
    attBusy = false;
    drawAtts();
    $g("gamefa-support-send").disabled = false;
  };
  // Gamefa PC 0.2.87 (owner 2026-12-29: "a part for the names of suggested games, so I see which one is asked for most; in support, two
  // tabs"): the games this member would like, up to the server's own number of them (gtr 0.83.0 /wish)
  const wish = { busy: false, has: false };
  const drawWish = (j) => {
    const box = $g("gamefa-wish-list");
    box.replaceChildren();
    if (!j.mine.length) return;
    box.append(elt("p", `پیشنهادهای شما (${faNum(j.mine.length)} از ${faNum(j.max)})`));
    for (const g of j.mine) {
      const row = elt("div");
      row.style.cssText = "display:flex;align-items:center;gap:10px;margin:6px 0;padding:8px 12px;border:1px solid var(--line);border-radius:10px";
      const name = elt("bdi", g.name);
      name.style.cssText = "flex:1;font-weight:bold";
      const del = elt("button", "برداشتن", "gamefa-btn gamefa-btn-tiny");
      del.onclick = () => askWish({ del: g.id });
      row.append(name, ...(g.have ? [elt("span", "✓ در برنامه هست", "muted small")] : []), del);
      box.append(row);
    }
  };
  async function askWish(what) {
    if (wish.busy) return;
    wish.busy = true;
    const msg = $g("gamefa-wish-msg");
    msg.textContent = what.add || what.del ? "کمی صبر کنید…" : "در حال گرفتن…";
    try {
      const j = await invoke("gamefa_wish", { add: what.add || "", del: what.del || "" });
      wish.has = true;
      msg.textContent = j.error || j.said || "";
      if (what.add && !j.error) $g("gamefa-wish-name").value = "";
      drawWish(j);
    } catch (e) {
      msg.textContent = String(e);
    }
    wish.busy = false;
  }
  const addWish = () => {
    const name = $g("gamefa-wish-name").value.trim();
    if (name.length < 2) $g("gamefa-wish-msg").textContent = "اول اسم بازی را بنویسید.";
    else askWish({ add: name });
  };
  $g("gamefa-wish-add").onclick = addWish;
  $g("gamefa-wish-name").onkeydown = (e) => { if (e.key === "Enter" && !e.isComposing) addWish(); };
  const supportPart = (part) => {
    $g("gamefa-support-tabs").querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.part === part));
    $g("gamefa-support-message").hidden = part !== "message";
    $g("gamefa-wish").hidden = part !== "wish";
    if (part === "wish" && !wish.has) askWish({});
  };
  $g("gamefa-support-tabs").querySelectorAll("button").forEach((b) => (b.onclick = () => supportPart(b.dataset.part)));

  drawReplies();
  setTimeout(checkReplies, 8000);
  setInterval(checkReplies, 10 * 60 * 1000);

  ps5Draw();
})();

// Gamefa (owner 2026-11-25, F035: "the subtitle's place and font: every app should have it, TV, Android and Windows"):
// «ظاهر زیرنویس» on the «نمایش» tab: a size, a font, a colour and a place for the dialogue's Persian, kept in the
// settings (gamefa_look) and put by the core on GTA VI's subtitles in whatever profile is in use.
(() => {
  const ids = ["size", "font", "color", "place", "bg", "shift"];
  const el = (k) => document.getElementById("gf-look-" + k);
  const defaults = { size: "m", font: "noto", color: "#ffffff", place: "game", bg: "", shift: "0" };
  function fill() {
    if (typeof cfg === "undefined" || !cfg) return false;
    const l = cfg.gamefa_look || {};
    for (const k of ids) el(k).value = l[k] == null || l[k] === "" ? defaults[k] : String(l[k]);
    el("stay").value = String(cfg.gamefa_stay_s || 0);
    return true;
  }
  for (const k of ids) {
    el(k).addEventListener("change", () => {
      if (!cfg) return;
      const l = {};
      for (const j of ids) l[j] = j === "shift" ? parseInt(el(j).value, 10) || 0 : el(j).value;
      cfg.gamefa_look = l;
      save();
    });
  }
  // 0.2.55 (owner 2026-12-23: "let the player set how long the subtitles stay"): the core's gamefa_stay_s
  el("stay").addEventListener("change", () => {
    if (!cfg) return;
    cfg.gamefa_stay_s = parseInt(el("stay").value, 10) || 0;
    save();
  });
  document.getElementById("gf-look-reset").addEventListener("click", () => {
    if (!cfg) return;
    cfg.gamefa_stay_s = 0;
    cfg.gamefa_look = null;
    fill();
    save();
  });
  document.querySelector('.tabs button[data-tab="show"]')?.addEventListener("click", fill);
  const wait = setInterval(() => fill() && clearInterval(wait), 500);
})();

// Gamefa PC 0.1.61 (owner 2026-12-04: "the maps in the Windows app too"): «نقشه» on the rail - the games' map
// (GTA VI, RDR2, Elden Ring, The Witcher 3, Cyberpunk 2077, KCD2, Crimson Desert). Owner 2026-12-04: "inside the app,
// not a new window; a button to open it apart": the map page (ui/map) in the app itself, its data from the gfmap
// protocol; «باز کردن در پنجرهٔ جدا» opens the same map in a window of its own.
(() => {
  const b = document.getElementById("gamefa-map-btn");
  const pane = document.getElementById("gf-map-pane");
  const frame = document.getElementById("gf-map-frame");
  if (!b || !pane || !frame) return;
  const base = /Windows/.test(navigator.userAgent) ? "http://gfmap.localhost/" : "gfmap://localhost/";
  b.addEventListener("click", () => {
    pane.hidden = false;
    if (!frame.getAttribute("src")) frame.setAttribute("src", "map/index.html?base=" + encodeURIComponent(base));
  });
  document.getElementById("gf-map-apart")?.addEventListener("click", () => {
    window.__TAURI__.core.invoke("gamefa_map_open").catch(() => {});
  });
  // (the app's Esc: the map's own back first - its card, its categories, then the games' boxes)
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || document.body.dataset.tab !== "map") return;
    try { frame.contentWindow.gfBack && frame.contentWindow.gfBack(); } catch (x) {}
  });
})();


// Gamefa PC 0.2.46 (owner 2026-12-22: "news in place of the poll"): «اخبار», asked from the server when the section opens
(() => {
  const sec = document.getElementById("gf-sec-news");
  const box = document.getElementById("gamefa-news");
  if (!sec || !box) return;
  const invoke = window.__TAURI__.core.invoke;
  const el = (tag, text, css) => {
    const x = document.createElement(tag);
    if (text) x.textContent = text;
    if (css) x.style.cssText = css;
    return x;
  };
  let asking = false;
  async function load() {
    if (asking) return;
    asking = true;
    box.replaceChildren(el("p", "در حال گرفتن…"));
    try {
      const j = await invoke("gamefa_news");
      box.replaceChildren(...(j.items || []).map((n) => {
        const a = el("article", "", "padding:8px 0 12px;border-bottom:1px solid rgba(255,255,255,.1)");
        const ul = el("ul", "", "margin:4px 0 0");
        ul.append(...(n.points || []).map((p) => el("li", p)));
        a.append(el("p", n.title, "font-weight:700;margin:0"), el("p", n.day, "opacity:.65;font-size:.85em;margin:2px 0 6px"), el("p", n.text, "margin:0"), ul);
        return a;
      }));
    } catch (e) {
      box.replaceChildren(el("p", String(e)));
    }
    asking = false;
  }
  sec.addEventListener("toggle", () => { if (sec.open) load(); });
})();

// Gamefa Test 0.2.2 (owner 2026-12-06: "the source with four tabs, PS5, Xbox, PC and capture, each on its own: one with
// an Xbox needn't see the whole PS5 part"): the tab chosen last, else the one of the picture source in use
(() => {
  const tab = document.getElementById("tab-source");
  const bar = document.getElementById("gf-src-tabs");
  if (!tab || !bar) return;
  const KEY = "gfSrcTab";
  const pick = (k, keep) => {
    tab.dataset.gfsrcOn = k;
    bar.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.src === k));
    if (keep) try { localStorage.setItem(KEY, k); } catch (e) {}
    // (0.2.38: «تنظیمات پیشرفتهٔ تصویر» shows only this tab's console)
    try { if (typeof STREAM_ITEMS !== "undefined" && STREAM_ITEMS.length) renderStreaming(); } catch (e) {}
  };
  const fromSource = () => {
    const v = (document.getElementById("window_title") || {}).value || "";
    if (v.startsWith("xbox")) return "xbox";
    if (v.startsWith("device:") || v.startsWith("obs:")) return "card";
    // (chiaki-ng:gamefa: the PS5 in its separate window)
    if (v && !v.startsWith("ps5:") && !v.startsWith("chiaki-ng:") && !v.startsWith("video:")) return "pc";
    return "ps5";
  };
  bar.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => pick(b.dataset.src, true)));
  let saved = null;
  try { saved = localStorage.getItem(KEY); } catch (e) {}
  pick(saved || "ps5", false);
  // (no choice yet: the source in use once the settings are in)
  if (!saved) setTimeout(() => { try { if (!localStorage.getItem(KEY)) pick(fromSource(), false); } catch (e) { pick(fromSource(), false); } }, 1500);
  // the Xbox buttons and the PS5 start open their own tab
  document.getElementById("gamefa-xbox-use")?.addEventListener("click", () => pick("xbox", true));
  document.getElementById("gamefa-sony-use")?.addEventListener("click", () => pick("ps5", true));
})();

// Gamefa Test 0.2.6 (owner 2026-12-06: "a button for the picture that puts the settings back: 1080, 30 frames, the
// smoothest picture"): the stream's settings as recommended, in one press (the stream starts again by itself)
(() => {
  const b = document.getElementById("gf-pic-reset");
  if (!b) return;
  b.addEventListener("click", () => {
    if (typeof cfg === "undefined" || !cfg) return;
    Object.assign(cfg, {
      ps5_resolution: 1080, stream_fps: 30, stream_bitrate_kbps: 0, stream_codec: "h265", stream_decoder: "hardware",
      stream_read_fps: 0, stream_threaded: false, stream_fast_recovery: false, stream_stats: false, xbox_resolution: 1, preview_fps: 30,
    });
    save(false);
    try { renderStreaming(); } catch (e) {}
    try { renderTiming(); } catch (e) {}
    const res = document.getElementById("gamefa-ps5-res"), fps = document.getElementById("gamefa-ps5-fps");
    if (res) res.value = "1080";
    if (fps) fps.value = "30";
    const msg = document.getElementById("gf-pic-reset-msg");
    if (msg) msg.textContent = "✓ برگشت: 1080p، ۳۰ فریم، H.265، کارت گرافیک. بازی چند ثانیه دوباره وصل می‌شود.";
  });
})();

// Gamefa (owner 2026-12-07: "a button in every part of the settings, that puts it back to the default: whoever changed
// something can go back"): at the bottom of each settings tab; pressed twice (no dialog), then the window reloads with
// the app's own settings for that part (gamefa_reset). Keys, the account and the console stay.
(() => {
  const tabs = { source: "source", show: "show", profile: "areas", areas: "areas", pages: "areas" };
  const what = {
    source: "تصویر، استریم و سرعت خواندن",
    show: "جا، اندازه و ظاهر زیرنویس فارسی",
    areas: "پروفایل بازی، ناحیه‌های خواندن و صفحه‌های بازی (همه روشن)",
  };
  for (const [tab, part] of Object.entries(tabs)) {
    const el = document.getElementById("tab-" + tab);
    if (!el) continue;
    const box = document.createElement("div");
    box.className = "gf-reset";
    box.style.cssText = "margin:22px 0 8px;padding-top:14px;border-top:1px solid rgba(255,255,255,.08)";
    const b = document.createElement("button");
    b.className = "gamefa-btn gamefa-btn-mid";
    b.type = "button";
    b.textContent = "بازگشت این بخش به تنظیمات پیش‌فرض";
    const msg = document.createElement("p");
    msg.className = "muted small";
    msg.textContent = "فقط این بخش برمی‌گردد: " + what[part] + ".";
    let armed = 0;
    b.addEventListener("click", async () => {
      if (Date.now() - armed > 5000) {
        armed = Date.now();
        b.textContent = "مطمئنید؟ برای برگرداندن دوباره بزنید";
        setTimeout(() => { if (Date.now() - armed >= 5000) b.textContent = "بازگشت این بخش به تنظیمات پیش‌فرض"; }, 5100);
        return;
      }
      b.disabled = true;
      try {
        await window.__TAURI__.core.invoke("gamefa_reset", { section: part });
        sessionStorage.setItem("gf-reset-done", tab);
        location.reload();
      } catch (e) {
        b.disabled = false;
        msg.textContent = "برنگشت: " + e;
      }
    });
    box.append(b, msg);
    el.append(box);
  }
  // (after the reload: back on the same tab, with a word that it worked)
  const done = sessionStorage.getItem("gf-reset-done");
  if (done) {
    sessionStorage.removeItem("gf-reset-done");
    setTimeout(() => {
      document.querySelector(`.tabs button[data-tab="${done}"]`)?.click();
      const m = document.querySelector("#tab-" + done + " .gf-reset p");
      if (m) m.textContent = "✓ این بخش به تنظیمات پیش‌فرض برگشت.";
    }, 600);
  }
})();

// Gamefa PC 0.2.28 (owner 2026-12-17: "there are still frame drops: what do they come from?"): the footer: the processor, the
// memory and the graphics card now; and, the game played two minutes or more, what filled up meanwhile (in full screen nobody sees this line)
(() => {
  const bar = document.getElementById("gf-meter");
  const now = document.getElementById("gf-meter-now");
  const say = document.getElementById("gf-meter-say");
  if (!bar || !now || !say) return;
  const invoke = window.__TAURI__.core.invoke;
  const fa = (n) => String(n).replace(/\d/g, (d) => "۰۱۲۳۴۵۶۷۸۹"[d]);
  const pct = (n) => `<b class="${n >= 90 ? "hot" : ""}">${fa(n)}٪</b>`;
  const gb = (mb) => fa((mb / 1024).toFixed(1)).replace(".", "٫");
  function verdict(p, lost) {
    const why = [];
    if (p.cpu && p.cpu.high >= 90) why.push(`پردازنده پر شده (تا ${fa(p.cpu.high)}٪؛ گیمفا ${fa(p.cpu_app.avg)}٪، ریموت ${fa(p.cpu_game.avg)}٪)`);
    if (p.gpu && p.gpu.high >= 90) why.push(`کارت گرافیک پر شده (تا ${fa(p.gpu.high)}٪)`);
    if (p.ram && p.ram_all && p.ram.high >= p.ram_all * 0.92) why.push("حافظه (رم) پر شده");
    // (lost on the way from the PS5: more than one a minute or so)
    if (lost > Math.max(10, p.seconds / 60)) why.push(`${fa(lost)} تصویر در شبکه گم شده (وای‌فای؛ کابل بهتر است)`);
    return why;
  }
  async function tick() {
    if (document.hidden) return;
    let m;
    try { m = await invoke("gamefa_meter_now"); } catch { return; }
    const n = m && m.now;
    bar.hidden = !n;
    if (!n) return;
    const parts = [`پردازنده ${pct(n.cpu)} (گیمفا ${fa(n.cpu_app)}٪${n.game ? `، ریموت ${fa(n.cpu_game)}٪` : ""})`];
    if (n.ram_all) parts.push(`رم ${pct(Math.round((100 * n.ram) / n.ram_all))} (${gb(n.ram)} از ${gb(n.ram_all)} گیگ، گیمفا ${gb(n.ram_app)})`);
    if (n.gpu !== null) parts.push(`گرافیک ${pct(n.gpu)} (گیمفا ${fa(n.gpu_app)}٪${n.game ? `، ریموت ${fa(n.gpu_game)}٪` : ""}${n.vram ? `، حافظه ${gb(n.vram)} گیگ` : ""})`);
    now.innerHTML = parts.join(" · ");
    const p = m.play;
    if (p && p.seconds >= 120) {
      const why = verdict(p, m.lost || 0);
      say.innerHTML = `${fa(Math.round(p.seconds / 60))} دقیقهٔ آخر بازی: ` + (why.length ? `<b class="hot">${why.join("، ")}</b>` : "<b>کامپیوتر جا داشته</b>؛ اگر افت فریم بود، وای‌فای یا خود PS5 را بررسی کنید");
    } else {
      say.textContent = "";
    }
  }
  setInterval(tick, 2000);
  tick();
})();
