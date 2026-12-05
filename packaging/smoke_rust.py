#!/usr/bin/env python3
"""Проверка собранной программы без сети: версия и состояние без ключа, окно запускается и не падает.
Запуск: python packaging/smoke_rust.py <консольная программа> [оконная программа]"""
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
env = dict(os.environ, STEAMWORKERS_HOME=home, STEAMWORKERS_KEYSTORE="file")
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
    r = run(["status"])
    check("Ключ: нет" in r.stdout, "status без ключа", r.stdout + r.stderr)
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
