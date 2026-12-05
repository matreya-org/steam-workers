// Проверка предпросмотра: node android/opencode/preview-server.test.js (Bun подменён, сеть не нужна).
const assert = require("assert");
const fs = require("fs");
const os = require("os");
const path = require("path");

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "sw-preview-"));
const root = path.join(tmp, "root");
fs.mkdirSync(path.join(root, "site"), { recursive: true });
fs.mkdirSync(path.join(root, "ok"));
fs.writeFileSync(path.join(tmp, "secret"), "outside");
fs.writeFileSync(path.join(root, ".env"), "TOKEN=1");
fs.writeFileSync(path.join(root, "ok", "index.html"), "<p>hi</p>");
fs.symlinkSync(path.join(tmp, "secret"), path.join(root, "site", "index.html"));
fs.symlinkSync(path.join(root, ".env"), path.join(root, "alias"));

let handler;
global.Bun = { serve: (o) => (handler = o.fetch), file: (p) => fs.readFileSync(p, "utf8") };
Object.assign(process.env, { SW_ROOT: root, SW_PREVIEW_PORT: "1", SW_PREVIEW_TOKEN: "t".repeat(32) });
require("./preview-server.js");

const get = (p, cookie = "swp=" + "t".repeat(32)) => handler(new Request("http://127.0.0.1:1" + p, { headers: { cookie } }));
(async () => {
  assert.strictEqual((await get("/ok/")).status, 200);
  assert.strictEqual(await (await get("/ok/")).text(), "<p>hi</p>");
  assert.strictEqual((await get("/ok/", "")).status, 403, "без ключа нельзя");
  assert.strictEqual((await get("/.env")).status, 404);
  assert.notStrictEqual((await get("/alias")).status, 200, "ссылка на скрытый файл");
  assert.notStrictEqual((await get("/site/")).status, 200, "index.html-ссылка наружу");
  assert.strictEqual((await get("/ok%5C..%5C.env")).status, 404, "обратная косая черта");
  fs.rmSync(tmp, { recursive: true });
  console.log("preview-server: ok");
})().catch((e) => { console.error(e.message); process.exit(1); });
