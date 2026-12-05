// Предпросмотр сайтов на телефоне: отдаёт файлы рабочей папки на 127.0.0.1 (запускается Bun из приложения).
// Доступ только с одноразовым ключом: окно предпросмотра открывает /__open?t=<ключ> и получает cookie, остальные приложения получают 403.
const fs = require("fs");
const path = require("path");

const root = fs.realpathSync(process.env.SW_ROOT);
const port = Number(process.env.SW_PREVIEW_PORT);
const token = process.env.SW_PREVIEW_TOKEN;
if (!root || !port || !token || token.length < 16) {
  console.error("preview: нужны SW_ROOT, SW_PREVIEW_PORT, SW_PREVIEW_TOKEN");
  process.exit(2);
}

const esc = (s) => s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const hidden = (name) => name.startsWith(".");
const headers = { "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff" };

// Настоящий путь файла после всех ссылок: внутри рабочей папки и не скрытый — иначе null.
function inside(file) {
  const full = fs.realpathSync(file);
  if (full === root) return full;
  if (!full.startsWith(root + path.sep) || path.relative(root, full).split(path.sep).some(hidden)) return null;
  return full;
}

function listing(urlPath, dir) {
  const names = fs.readdirSync(dir).filter((n) => !hidden(n)).sort();
  const base = urlPath.endsWith("/") ? urlPath : urlPath + "/";
  const items = names
    .map((n) => {
      const isDir = fs.statSync(path.join(dir, n)).isDirectory();
      return `<li><a href="${esc(base + encodeURIComponent(n) + (isDir ? "/" : ""))}">${esc(n)}${isDir ? "/" : ""}</a></li>`;
    })
    .join("");
  const up = urlPath === "/" ? "" : `<p><a href="${esc(path.posix.dirname(urlPath.replace(/\/$/, "")) + "/")}">← выше</a></p>`;
  return `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Рабочая папка</title>
<style>body{font:17px system-ui;margin:20px}ul{list-style:none;padding:0}a{display:block;min-height:48px;line-height:48px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}</style><body><h3>Рабочая папка: ${esc(urlPath)}</h3>${up}<ul>${items || "<li>Пока пусто. Попросите нейросеть сделать сайт.</li>"}</ul></body>`;
}

Bun.serve({
  hostname: "127.0.0.1",
  port,
  fetch(req) {
    const url = new URL(req.url);
    if (url.pathname === "/__open") {
      if (url.searchParams.get("t") !== token) return new Response("Forbidden", { status: 403 });
      return new Response(null, { status: 302, headers: { Location: "/", "Set-Cookie": `swp=${token}; Path=/; HttpOnly; SameSite=Strict` } });
    }
    const cookies = (req.headers.get("cookie") || "").split(/;\s*/);
    if (!cookies.includes("swp=" + token)) return new Response("Forbidden", { status: 403 });
    if (req.method !== "GET" && req.method !== "HEAD") return new Response("Method not allowed", { status: 405 });

    let rel;
    try { rel = decodeURIComponent(url.pathname); } catch { return new Response("Bad request", { status: 400 }); }
    if (rel.includes("\\") || rel.split("/").some((s) => s === ".." || hidden(s) && s !== "")) return new Response("Not found", { status: 404 });
    let full;
    try { full = inside(path.join(root, rel)); } catch { return new Response("Не найдено: " + rel, { status: 404, headers }); }
    if (!full) return new Response("Forbidden", { status: 403 });

    const st = fs.statSync(full);
    if (st.isDirectory()) {
      if (!rel.endsWith("/")) return new Response(null, { status: 302, headers: { Location: url.pathname + "/" + url.search } });
      const index = path.join(full, "index.html");
      if (fs.existsSync(index)) {
        const page = inside(index);
        return page ? new Response(Bun.file(page), { headers }) : new Response("Forbidden", { status: 403 });
      }
      return new Response(listing(rel, full), { headers: { ...headers, "Content-Type": "text/html; charset=utf-8" } });
    }
    return new Response(Bun.file(full), { headers });
  },
});
console.log("preview ready " + port);
