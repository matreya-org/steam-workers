#!/usr/bin/env python3
"""Сборка готовой программы PyInstaller для текущей ОС (папка, не один файл: быстрее запуск MCP и меньше срабатываний антивируса).
Запуск из корня репозитория: python packaging/build.py
Нужны: pip install pyinstaller keyring. Результат: release/steam-workers-<версия>-<ОС>-<архитектура>.(zip|tar.gz) и release/EXE_PATH.txt."""
import os
import pathlib
import platform
import shutil
import subprocess
import sys

for _s in (sys.stdout, sys.stderr):      # консоль Windows по умолчанию не UTF-8
    try:
        _s.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
from steamworkers import __version__  # noqa: E402

OS = "windows" if sys.platform.startswith("win") else ("macos" if sys.platform == "darwin" else "linux")
ARCH = {"AMD64": "x86_64", "x86_64": "x86_64", "arm64": "arm64", "aarch64": "arm64"}.get(platform.machine(), platform.machine())
NAME = "Steam Workers" if OS == "macos" else "steam-workers"
DIST, BUILD, REL = ROOT / "dist", ROOT / "build", ROOT / "release"


def pyinstaller(name, windowed, extra=()):
    sep = ";" if OS == "windows" else ":"
    cmd = [sys.executable, "-m", "PyInstaller", "--noconfirm", "--clean", "--noupx", "--onedir", "--name", name]
    if windowed:
        cmd.append("--windowed")
    cmd += list(extra)
    cmd += ["--add-data", str(ROOT / "steamworkers" / "ui" / "index.html") + sep + "steamworkers/ui",
            "--collect-all", "keyring", "--copy-metadata", "keyring",
            "--distpath", str(DIST), "--workpath", str(BUILD / name), "--specpath", str(BUILD), str(ROOT / "start.py")]
    subprocess.run(cmd, check=True, cwd=str(ROOT))


def main():
    for d in (DIST, BUILD, REL):
        shutil.rmtree(d, ignore_errors=True)
    REL.mkdir()
    base = "steam-workers-%s-%s-%s" % (__version__, OS, ARCH)
    gui = None
    if OS == "macos":
        pyinstaller(NAME, True, ["--osx-bundle-identifier", "org.steam-workers.app"])
        app = DIST / (NAME + ".app")
        exe = gui = app / "Contents" / "MacOS" / NAME
        out = REL / (base + ".zip")
        subprocess.run(["ditto", "-c", "-k", "--keepParent", str(app), str(out)], check=True)   # сохраняет права и подписи внутри пакета
    elif OS == "windows":
        # две программы: консольная (MCP-процессы IDE, командная строка, у неё есть stdio) и оконная (двойной щелчок, без чёрного окна)
        pyinstaller("steam-workers", False)
        pyinstaller("Steam Workers", True)
        exe = DIST / "steam-workers" / "steam-workers.exe"
        gui = DIST / "Steam Workers" / "Steam Workers.exe"
        out = pathlib.Path(shutil.make_archive(str(REL / base), "zip", str(DIST)))
    else:
        pyinstaller(NAME, False)
        exe = DIST / NAME / NAME
        out = REL / (base + ".tar.gz")
        with tarfile.open(out, "w:gz") as t:     # tar сохраняет бит исполнения, zip артефакта CI его теряет
            t.add(DIST / NAME, arcname=NAME)
    (REL / "EXE_PATH.txt").write_text(str(exe), encoding="utf8")
    if gui:
        (REL / "GUI_EXE_PATH.txt").write_text(str(gui), encoding="utf8")
    print("собрано:", out)
    print("программа для проверки:", exe)


if __name__ == "__main__":
    main()
