// 0.2.61: the theme chosen last, before anything is drawn (the settings are read a moment later: app.js applyTheme)
try { document.documentElement.dataset.theme = localStorage.getItem("gf-theme") || "dark"; } catch { document.documentElement.dataset.theme = "dark"; }
