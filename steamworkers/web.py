"""Локальная страница-лаунчер: слушает только 127.0.0.1 на случайном порту, в адресе случайный токен, проверяются Host и тип запроса.
Закрывается сама через 45 минут простоя."""
import json
import secrets
import sys
import threading
import time
import urllib.error
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from . import agents as A
from . import engine as E
from . import keystore, osutil, paths
from . import workers as WK

TOKEN = secrets.token_urlsafe(18)
IDLE_LIMIT = 45 * 60
last = {"t": time.time()}
UI = paths.UI


def friendly(e):
    if isinstance(e, (E.Refused, osutil.Missing)):
        return str(e)
    if isinstance(e, urllib.error.HTTPError):
        return "OpenRouter ответил ошибкой " + str(e.code)
    if isinstance(e, urllib.error.URLError):
        return "Нет связи с сервером (" + str(getattr(e, "reason", e))[:80] + "). Сбой интернета, VPN или DNS-фильтра: подожди минуту."
    return repr(e)[:300]


def status():
    st = E.load_state()
    out = {"key": False, "own_count": st["count"], "daily_cap": E.DAILY_CAP, "halt": st["halt"], "max_limit": A.MAX_AGENT_KEY_LIMIT,
           "lms": A.lms_models() is not None, "roles": list(WK.ROLES), "targets": WK.TARGETS, "store": keystore.backend(),
           "workers": [{"name": n, "targets": WK.load(n).get("targets", []), "role": WK.load(n)["role"][:90],
                        "files": len(WK.worker_materials(n))} for n in WK.list_workers()]}
    k = A.stored_key()
    if k:
        try:
            d = E.call(k, "/key")["data"]
            out.update(key=True, label=d.get("label"), key_limit=d.get("limit"), key_usage=d.get("usage"),
                       free=d.get("free_model_daily_requests"))
            base = st["usage_baseline"]
            if base is not None and (d.get("usage") or 0.0) - base > 1e-9 and not st["halt"]:   # расход ключа вырос: предохранитель
                st["halt"] = True
                E.save_state(st)
                out["halt"] = True
        except Exception as e:
            out.update(key=True, net_error=friendly(e))
    return out


def save_key(k):
    k = (k or "").strip()
    if not A.KEY_RE.match(k):
        raise E.Refused("Это не ключ OpenRouter: он начинается с sk-or-v1- и длиннее.")
    d = E.call(k, "/key")["data"]
    where = keystore.set_key(k)
    lim = d.get("limit")
    note = "Ключ принят и сохранён: " + where + ". Очисти буфер обмена."
    if lim is None or lim > A.MAX_AGENT_KEY_LIMIT:
        note += " У ключа лимит расходов: %s. Воркеры работают, а агенты через OpenRouter откажут, пока лимит не станет не больше $%s." % (
            "нет" if lim is None else "$" + str(lim), A.MAX_AGENT_KEY_LIMIT)
    return {"ok": True, "note": note}


def models(kind):
    if kind == "lms":
        m = A.lms_models()
        if not m:
            raise E.Refused("Сервер LM Studio не отвечает на " + A.LMS_URL + ". Открой LM Studio, во вкладке Developer запусти сервер и загрузи одну модель.")
        return m
    chain = [m for m in E.build_chain(E.call(E.api_key(), "/models")["data"], E.load_state()) if m != "openrouter/free"][:8]
    return chain or [E.PREFERRED[0]]


def worker_create(b):
    name = (b.get("name") or "").strip().lower()
    role = WK.ROLES.get(b.get("role_key")) or (b.get("role_text") or "").strip()
    if not role:
        raise E.Refused("Нужна роль воркера")
    notes = WK.create_worker(name, role, b.get("targets") or [])
    osutil.open_path(WK.materials_dir(name))
    return {"ok": True, "note": "Воркер создан. Папка материалов открыта (только публичное). " + " ".join(notes)}


def worker_ask(b):
    path, ok = WK.ask_worker(b["name"], b.get("question", ""), bool(b.get("cross")))
    return {"ok": ok, "report": path.read_text(encoding="utf8"), "path": str(path)}


def _open_materials(b):
    osutil.open_path(WK.materials_dir(b["name"]))
    return {"ok": True, "note": "Папка открыта"}


ROUTES = {
    "status": lambda b: status(),
    "key": lambda b: save_key(b.get("key")),
    "models": lambda b: {"models": models(b.get("kind"))},
    "launch": lambda b: {"ok": True, "note": A.launch(b.get("kind"), b.get("model", ""), b.get("ack"))},
    "worker_create": worker_create,
    "worker_connect": lambda b: {"ok": True, "note": " ".join(WK.connect(b["name"], b.get("targets") or [])) or "Готово"},
    "worker_delete": lambda b: {"ok": True, "note": WK.delete_worker(b["name"])},
    "worker_ask": worker_ask,
    "worker_open": _open_materials,
}


def make_handler(token):
    class H(BaseHTTPRequestHandler):
        server_version = "SteamWorkers/1.0"

        def log_message(self, *a):
            pass

        def host_ok(self):
            return (self.headers.get("Host") or "") in ("127.0.0.1:%d" % self.server.server_port, "localhost:%d" % self.server.server_port)

        def send(self, code, body, ctype="application/json; charset=utf-8"):
            data = body if isinstance(body, bytes) else body.encode("utf8")
            self.send_response(code)
            self.send_header("Content-Type", ctype); self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store"); self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Content-Security-Policy", "default-src 'self' 'unsafe-inline' data:; connect-src 'self'")
            self.end_headers(); self.wfile.write(data)

        def do_GET(self):
            last["t"] = time.time()
            if self.host_ok() and self.path == "/t/%s/" % token:
                self.send(200, UI.read_text(encoding="utf8"), "text/html; charset=utf-8")
            else:
                self.send(404, "{}")

        def do_POST(self):
            last["t"] = time.time()
            pre = "/t/%s/api/" % token
            if not (self.host_ok() and self.path.startswith(pre) and "application/json" in (self.headers.get("Content-Type") or "")):
                return self.send(403, json.dumps({"error": "запрещено"}))
            name = self.path[len(pre):]
            try:
                n = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(n) or b"{}")
                if name == "quit":
                    self.send(200, "{}")
                    threading.Thread(target=self.server.shutdown, daemon=True).start()
                    return
                if name not in ROUTES:
                    return self.send(404, json.dumps({"error": "нет такого действия"}))
                self.send(200, json.dumps(ROUTES[name](body), ensure_ascii=False))
            except Exception as e:
                self.send(200, json.dumps({"error": friendly(e)}, ensure_ascii=False))
    return H


def serve(open_browser=True):
    paths.ensure()
    srv = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(TOKEN))
    url = "http://127.0.0.1:%d/t/%s/" % (srv.server_port, TOKEN)
    print(url, flush=True)
    if open_browser:
        osutil.open_url(url)

    def idle():
        while True:
            time.sleep(60)
            if time.time() - last["t"] > IDLE_LIMIT:
                srv.shutdown()
                return
    threading.Thread(target=idle, daemon=True).start()
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
