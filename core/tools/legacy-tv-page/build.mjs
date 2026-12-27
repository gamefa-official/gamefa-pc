// Makes web/legacy/ from web/tv.html and web/common.js: the same TV page for TVs whose browser is too
// old for it (LG webOS 3 and 4: Chromium 38 and 53, no async/await, fetch, arrow functions…). The
// code is turned into ES5 (Babel) and the missing pieces come in polyfills.js (core-js, regenerator,
// fetch, URLSearchParams). tv_server serves it at /tv to a browser older than Chromium 68.
//
//   cd tools/legacy-tv-page && npm ci && npm run build
//
// Each file says the sha256 of the sources it came from (line endings as LF): a test
// (tv_server::tests) fails when web/tv.html or web/common.js changed and this wasn't run again.
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import babel from "@babel/core";

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const web = join(here, "..", "..", "web");
const out = join(web, "legacy");
mkdirSync(out, { recursive: true });

const lf = (s) => s.replace(/\r\n/g, "\n");
const tvHtml = lf(readFileSync(join(web, "tv.html"), "utf8"));
const commonJs = lf(readFileSync(join(web, "common.js"), "utf8"));
const hash = createHash("sha256").update(tvHtml + "\n--\n" + commonJs).digest("hex");
const made = `Made by tools/legacy-tv-page/build.mjs from web/tv.html and web/common.js (sha256 ${hash}): don't edit by hand`;

const es5 = (code, filename) =>
  babel.transformSync(code, {
    filename,
    babelrc: false,
    configFile: false,
    sourceType: "script",
    comments: false,
    presets: [[require.resolve("@babel/preset-env"), { targets: { chrome: "38" }, modules: false, bugfixes: true }]],
  }).code;

writeFileSync(join(out, "common.js"), `// ${made}\n${es5(commonJs, "common.js")}\n`);

let html = tvHtml.replace(/<script>([\s\S]*?)<\/script>/g, (_, js) => `<script>\n${es5(js, "tv.html")}\n</script>`);
html = html.replace('<script src="common.js"></script>', '<script src="legacy/polyfills.js"></script>\n    <script src="legacy/common.js"></script>');
if (!html.includes("legacy/common.js")) throw new Error("web/tv.html no longer loads common.js as expected");
html = html.replace("<!doctype html>", `<!doctype html>\n<!-- ${made} -->`);
writeFileSync(join(out, "tv.html"), html);

const dep = (p) => readFileSync(require.resolve(p), "utf8");
writeFileSync(
  join(out, "polyfills.js"),
  [`// ${made}`, dep("core-js-bundle/minified.js"), dep("regenerator-runtime/runtime.js"), dep("whatwg-fetch/dist/fetch.umd.js"), dep("url-search-params-polyfill/index.js"), lf(readFileSync(join(here, "old-styles.js"), "utf8"))].join("\n;\n") + "\n",
);
console.log(`web/legacy/: tv.html, common.js, polyfills.js (sources ${hash.slice(0, 12)})`);
