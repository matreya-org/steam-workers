#!/usr/bin/env python3
"""Проверка собранной программы как чёрного ящика (без сети и без ключа OpenRouter).
Запуск: python packaging/smoke.py <путь к собранной программе>
Проверяет: самопроверку, запись и чтение ключа в хранилище, рукопожатие MCP у дочернего процесса, веб-страницу и остановку."""
import json
import os
import subprocess
import sys

for _s in (sys.stdout, sys.stderr):      # консоль Windows по умолчанию не UTF-8
    try:
        _s.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass
import tempfile
import urllib.request

exe = sys.argv[1]
home = tempfile.mkdtemp(prefix="sw-smoke-")
env = dict(os.environ, STEAMWORKERS_HOME=home)
env.pop("STEAMWORKERS_KEYSTORE", None)
if os.environ.get("SMOKE_KEYSTORE"):      # локальная проверка без запроса доступа к Связке ключей
    env["STEAMWORKERS_KEYSTORE"] = os.environ["SMOKE_KEYSTORE"]
fails = []


def check(name, cond, extra=""):
    print(("ok   " if cond else "FAIL ") + name + (" " + extra if extra else ""))
    if not cond:
        fails.append(name)


# 1. самопроверка внутри собранной программы
r = subprocess.run([exe, "selftest"], env=env, capture_output=True, text=True, timeout=300, encoding="utf-8", errors="replace")
check("selftest собранной программы", r.returncode == 0, r.stdout.strip().splitlines()[-1] if r.stdout.strip() else r.stderr[-200:])

# 1б. оконная часть собрана: Tk на месте
r = subprocess.run([exe, "tkcheck"], env=env, capture_output=True, text=True, timeout=60, encoding="utf-8", errors="replace")
check("Tk внутри собранной программы", r.returncode == 0 and "Tcl/Tk" in r.stdout, r.stdout.strip())

# 2. хранилище ключа (в какое именно попало, показываем; запись и чтение должны работать хоть в какое-то)
r = subprocess.run([exe, "keycheck"], env=env, capture_output=True, text=True, timeout=120, encoding="utf-8", errors="replace")
check("запись и чтение ключа", r.returncode == 0, r.stdout.strip())

# 3. MCP: дочерний процесс воркера и рукопожатие
os.makedirs(os.path.join(home, "workers", "smoke"), exist_ok=True)
with open(os.path.join(home, "workers", "smoke", "worker.json"), "w", encoding="utf8") as f:
    json.dump({"name": "smoke", "role": "test role", "targets": []}, f)
msgs = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"}, {"jsonrpc": "2.0", "id": 2, "method": "tools/list"}]
r = subprocess.run([exe, "mcp", "smoke"], env=env, input="\n".join(json.dumps(m) for m in msgs) + "\n", capture_output=True, text=True, timeout=120, encoding="utf-8", errors="replace")
tools = []
for line in r.stdout.splitlines():
    try:
        d = json.loads(line)
        if d.get("id") == 2:
            tools = [t["name"] for t in d["result"]["tools"]]
    except Exception:
        pass
check("MCP: рукопожатие и список инструментов", tools == ["ask_smoke"], str(tools) or r.stderr[-200:])

# 4. веб-страница и остановка
p = subprocess.Popen([exe, "serve", "--no-open"], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
try:
    url = p.stdout.readline().strip()
    page = urllib.request.urlopen(url, timeout=20).read().decode("utf-8")
    check("страница лаунчера отдаётся", "Steam Workers" in page and "Выключить" in page)
    req = urllib.request.Request(url + "api/status", data=b"{}", headers={"Content-Type": "application/json"})
    st = json.load(urllib.request.urlopen(req, timeout=30))
    check("API статуса отвечает", "workers" in st and st.get("error") is None, str(list(st)[:4]))
    urllib.request.urlopen(urllib.request.Request(url + "api/quit", data=b"{}", headers={"Content-Type": "application/json"}), timeout=20).read()
    try:
        p.wait(timeout=20)
        check("программа остановилась по кнопке «Выключить»", True)
    except subprocess.TimeoutExpired:
        check("программа остановилась по кнопке «Выключить»", False)
except Exception as e:
    check("веб-сервер", False, repr(e)[:200])
finally:
    if p.poll() is None:
        p.kill()

# 5. окно запускается и не падает (только где есть графическая сессия: задаётся переменной GUI_EXE)
if os.environ.get("GUI_EXE"):
    g = subprocess.Popen([os.environ["GUI_EXE"]], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    import time
    time.sleep(6)
    alive = g.poll() is None
    check("окно Steam Workers открылось и работает 6 секунд", alive, "" if alive else "код выхода %s" % g.returncode)
    if alive:
        g.terminate()
        try:
            g.wait(timeout=15)
        except subprocess.TimeoutExpired:
            g.kill()

print("итог:", "все проверки пройдены" if not fails else "провалены: " + ", ".join(fails))
sys.exit(1 if fails else 0)
