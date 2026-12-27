// (Gamefa, F260, support #1749: an LG of 2014, one word at the end of a black bar half the screen wide) The page sets its
// look with today's style names; browsers from before 2015 (webOS 1 and 2: WebKit 537/538, Chromium 38 in part) know
// them only as -webkit-…, and leave the others out without a word: a box as wide as its text became as wide as its
// place, a turned or moved box stayed where it was, a row of pieces became a column. Here each such name or word is
// given as that browser knows it. Nothing changes on a browser that has them.
(function () {
  "use strict";
  var style = document.createElement("div").style;
  var proto = window.CSSStyleDeclaration && window.CSSStyleDeclaration.prototype;
  if (!proto) return;
  // ---- names: style.transform = … -> style.webkitTransform
  ["transform", "transformOrigin", "filter", "flex", "flexDirection", "flexWrap", "flexGrow", "flexShrink", "flexBasis",
    "alignItems", "alignSelf", "alignContent", "justifyContent", "order", "boxDecorationBreak", "marginInlineStart",
    "marginInlineEnd", "paddingInlineStart", "paddingInlineEnd"].forEach(function (name) {
    var old = "webkit" + name.charAt(0).toUpperCase() + name.slice(1);
    // (the margins and paddings at a line's start or end had another name again)
    var logical = /^(margin|padding)Inline(Start|End)$/.exec(name);
    if (logical) old = "webkit" + logical[1].charAt(0).toUpperCase() + logical[1].slice(1) + logical[2];
    if (name in style || !(old in style)) return;
    Object.defineProperty(proto, name, {
      configurable: true,
      get: function () { return this[old]; },
      set: function (v) { this[old] = v; },
    });
  });
  // ---- words: width: max-content, display: flex … (their names are known, their values aren't)
  var WORDS = [
    ["width", "max-content"], ["width", "fit-content"], ["width", "min-content"],
    ["display", "flex"], ["display", "inline-flex"], ["unicodeBidi", "plaintext"], ["unicodeBidi", "isolate"],
  ];
  var words = {};
  var any = false;
  WORDS.forEach(function (w) {
    style[w[0]] = "";
    style[w[0]] = w[1];
    if (style[w[0]] === w[1]) return;
    style[w[0]] = "-webkit-" + w[1];
    if (!style[w[0]]) return;
    words[w[1]] = "-webkit-" + w[1];
    any = true;
  });
  if (!any) return;
  var SIZES = ["width", "minWidth", "maxWidth", "height", "minHeight", "maxHeight"];
  var assign = Object.assign;
  Object.assign = function (to) {
    var r = assign.apply(Object, arguments);
    if (!(to instanceof window.CSSStyleDeclaration)) return r;
    for (var i = 1; i < arguments.length; i++) {
      var from = arguments[i];
      if (!from) continue;
      ["display", "unicodeBidi"].concat(SIZES).forEach(function (k) {
        if (typeof from[k] === "string" && words.hasOwnProperty(from[k])) to[k] = words[from[k]];
      });
    }
    // (these browsers take "as wide as the text" without the padding, and then the padding out of it: the last letters
    // stood outside the box, or went to a line of their own)
    if (/^-webkit-(max|fit|min)-content$/.test(to.width) && to.boxSizing === "border-box") to.boxSizing = "content-box";
    return r;
  };
  // ---- the same in the style="…" of pieces written as text
  var rules = [];
  function when(text, css) {
    rules.push('[style*="' + text + '"]{' + css + "}");
  }
  if (words["flex"]) {
    when("display:flex", "display:-webkit-flex");
    when("align-items:center", "-webkit-align-items:center");
    when("align-items:flex-start", "-webkit-align-items:flex-start");
    when("align-items:flex-end", "-webkit-align-items:flex-end");
    when("align-self:flex-start", "-webkit-align-self:flex-start");
    when("align-self:center", "-webkit-align-self:center");
    when("justify-content:center", "-webkit-justify-content:center");
    when("justify-content:space-between", "-webkit-justify-content:space-between");
    when("flex-direction:column", "-webkit-flex-direction:column");
    when("flex:none", "-webkit-flex:none");
    when("flex:1", "-webkit-flex:1");
  }
  if (words["plaintext"]) when("unicode-bidi:plaintext", "unicode-bidi:-webkit-plaintext");
  var sheet = document.createElement("style");
  sheet.textContent = rules.join("\n");
  document.head.appendChild(sheet);
})();
