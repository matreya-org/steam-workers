#!/usr/bin/env python3
"""Проверка собранной программы: версия, воркер и MCP по stdio без сети, окно запускается и не падает.
Запуск: python packaging/smoke_rust.py <консольная программа> [оконная программа]"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

for _s in (sys.stdout, sys.stderr):
    try:
        _s.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass

exe = sys.argv[1]
gui = sys.argv[2] if len(sys.argv) > 2 else None
home = tempfile.mkdtemp(prefix="sw-smoke-")
env = dict(os.environ, STEAMWORKERS_HOME=home, STEAMWORKERS_KEYSTORE="file", STEAMWORKERS_ANTIGRAVITY_CFG=os.path.join(home, "none.json"))
fails = []


def check(ok, what, extra=""):
    print(("ok   " if ok else "FAIL ") + what + ((" :: " + extra) if extra and not ok else ""), flush=True)
    if not ok:
        fails.append(what)


def run(args, **kw):
    return subprocess.run([exe] + args, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60, **kw)


try:
    r = run(["--version"])
    check(r.returncode == 0 and "steam-workers" in r.stdout, "--version", r.stdout + r.stderr)
    r = run(["worker", "create", "smoke-w", "--role", "reader", "--target", "opencode"])
    check(r.returncode == 0, "создание воркера", r.stdout + r.stderr)
    r = run(["worker", "list"])
    check("smoke-w" in r.stdout, "список воркеров", r.stdout + r.stderr)
    msgs = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"}]
    p = subprocess.run([exe, "mcp", "smoke-w"], env=env, input="\n".join(json.dumps(m) for m in msgs) + "\n", capture_output=True, text=True, encoding="utf-8", timeout=60)
    lines = [json.loads(l) for l in p.stdout.splitlines() if l.strip()]
    check(len(lines) == 2 and lines[0]["result"]["serverInfo"]["name"] == "worker-smoke-w" and lines[1]["result"]["tools"][0]["name"] == "ask_smoke_w", "MCP: initialize и tools/list по stdio", p.stdout + p.stderr)
    r = run(["status"])
    check("Ключ: нет" in r.stdout, "status без ключа", r.stdout + r.stderr)
    r = run(["worker", "delete", "smoke-w"])
    check(r.returncode == 0, "удаление воркера", r.stdout + r.stderr)
    if gui:
        g = subprocess.Popen([gui], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(6)
        alive = g.poll() is None
        err = ""
        log = os.path.join(home, "gui-error.log")
        if not alive and os.path.exists(log):
            err = open(log, encoding="utf-8").read()
        check(alive, "окно запускается и работает 6 секунд", "код выхода %s %s" % (g.poll(), err))
        if alive:
            g.terminate()
            try:
                g.wait(timeout=10)
            except Exception:
                g.kill()
finally:
    shutil.rmtree(home, ignore_errors=True)
sys.exit(1 if fails else 0)
