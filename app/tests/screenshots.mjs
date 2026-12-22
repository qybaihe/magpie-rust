// Headless Chrome check and screenshots of the built UI with mock status data.
// No window opens. Usage: npm run build && npm run screenshots
// Set CHROME to the Chrome/Chromium executable if it is not found.
import { createServer } from "node:http";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { extname, join, resolve } from "node:path";
import puppeteer from "puppeteer-core";
import { firstRunMock, runningMock } from "./mock-status.js";

const dist = resolve("ui/dist");
const out = resolve(process.env.KESTREL_SHOTS ?? "../docs/screenshots");
const candidates = [
  process.env.CHROME,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
].filter(Boolean);
const chrome = candidates.find((path) => existsSync(path));
if (!chrome) throw new Error("Chrome not found; set CHROME");

const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml" };
const server = createServer((req, res) => {
  const path = join(dist, decodeURIComponent(new URL(req.url, "http://x").pathname === "/" ? "/index.html" : new URL(req.url, "http://x").pathname));
  if (!path.startsWith(dist) || !existsSync(path)) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "content-type": types[extname(path)] ?? "application/octet-stream" }).end(readFileSync(path));
});
await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${server.address().port}/`;
mkdirSync(out, { recursive: true });

const browser = await puppeteer.launch({ executablePath: chrome, headless: true, args: ["--no-sandbox", "--hide-scrollbars"] });
const failures = [];
async function shot({ name, mock, scheme, lang, tab, width = 1120, height = 780 }) {
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (err) => errors.push(err.message));
  page.on("console", (msg) => msg.type() === "error" && errors.push(msg.text()));
  await page.emulateTimezone("UTC");
  await page.setViewport({ width, height, deviceScaleFactor: 2 });
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: scheme }]);
  await page.evaluateOnNewDocument((m) => { window.__KESTREL_MOCK__ = m; }, mock);
  const query = new URLSearchParams({ lang, static: "1", ...(tab ? { tab } : {}) });
  await page.goto(`${base}?${query}`, { waitUntil: "networkidle0" });
  if (mock.running === false && mock.setup?.configured) {
    await page.click('[data-action="toggle"]');
  }
  await page.waitForSelector("main > *");
  const text = await page.evaluate(() => document.body.innerText);
  if (errors.length) failures.push(`${name}: ${errors.join("; ")}`);
  if (name.startsWith("app-dashboard") && !/blocked|已拦截|拒否/.test(text)) failures.push(`${name}: no blocked row`);
  if (name.startsWith("app-dashboard") && !text.includes("refactor-42")) failures.push(`${name}: no task`);
  const file = join(out, `${name}.png`);
  await page.screenshot({ path: file, fullPage: true });
  console.log("wrote", file);
  await page.close();
}

for (const scheme of ["light", "dark"]) {
  await shot({ name: `app-dashboard-${scheme}`, mock: runningMock, scheme, lang: "en" });
}
for (const scheme of ["light", "dark"]) {
  await shot({ name: `app-dashboard-zh-${scheme}`, mock: runningMock, scheme, lang: "zh-CN" });
  await shot({ name: `app-dashboard-ja-${scheme}`, mock: runningMock, scheme, lang: "ja" });
}
await shot({ name: "app-wizard-light", mock: firstRunMock, scheme: "light", lang: "en", height: 620 });
await shot({ name: "app-connect-dark", mock: runningMock, scheme: "dark", lang: "en", tab: "setup", height: 620 });
await shot({ name: "app-settings-light", mock: runningMock, scheme: "light", lang: "zh-CN", tab: "settings", height: 520 });
await browser.close();
server.close();
if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
