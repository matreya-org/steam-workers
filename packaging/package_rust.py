#!/usr/bin/env python3
"""Сборка готовых программ на Rust для текущей ОС. Запуск из корня репозитория: python packaging/package_rust.py
Результат: release/cosmo-coder-<версия>-<ОС>-<архитектура>.(zip|tar.gz), release/EXE_PATH.txt (консольная), release/GUI_EXE_PATH.txt (оконная)."""
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import tarfile

for _s in (sys.stdout, sys.stderr):
    try:
        _s.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass

ROOT = pathlib.Path(__file__).resolve().parent.parent
RUST = ROOT / "rust"
REL = ROOT / "release"
STAGE = ROOT / "dist-rust"
VERSION = re.search(r'^version = "([^"]+)"', (RUST / "Cargo.toml").read_text(encoding="utf8"), re.M).group(1)
OS = "windows" if sys.platform.startswith("win") else ("macos" if sys.platform == "darwin" else "linux")
ARCH = {"AMD64": "x86_64", "x86_64": "x86_64", "arm64": "arm64", "aarch64": "arm64"}.get(platform.machine(), platform.machine())
EXE = ".exe" if OS == "windows" else ""

README = """Cosmo Coder %s

Откройте окно программы двойным щелчком:
%s

Рядом лежит консольная программа steam-workers%s: через неё работают git, публикация проектов и командная строка.
Не удаляйте её и не разносите файлы по разным папкам. Не запускайте из папки «Загрузки»: путь попадает в настройки.
Предварительная версия без подписи: при первом запуске система покажет предупреждение.
Лицензия: MIT (файл LICENSE). Проект: https://github.com/matreya-org/steam-workers
"""

INFO_PLIST = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Cosmo Coder</string>
<key>CFBundleDisplayName</key><string>Cosmo Coder</string>
<key>CFBundleIdentifier</key><string>org.steam-workers.app</string>
<key>CFBundleExecutable</key><string>Cosmo Coder</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>%s</string>
<key>CFBundleVersion</key><string>%s</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
"""

DESKTOP = """[Desktop Entry]
Type=Application
Name=Cosmo Coder
Comment=Free AI models with automatic switching
Exec=steam-workers-gui
Terminal=false
Categories=Development;
"""


def run(*cmd, **kw):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    subprocess.run([str(c) for c in cmd], check=True, **kw)


def cargo(*args):
    run("cargo", "build", "--release", "--locked", *args, cwd=RUST)


def main():
    for d in (STAGE, REL):
        shutil.rmtree(d, ignore_errors=True)
        d.mkdir()
    base = "cosmo-coder-%s-%s-%s" % (VERSION, OS, "universal" if OS == "macos" else ARCH)
    if OS == "macos":
        for t in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
            run("rustup", "target", "add", t)
            cargo("--target", t)
        app = STAGE / "Cosmo Coder.app"
        macos = app / "Contents" / "MacOS"
        macos.mkdir(parents=True)
        for name, out in (("steam-workers-gui", "Cosmo Coder"), ("steam-workers", "steam-workers")):
            run("lipo", "-create", "-output", macos / out,
                RUST / "target" / "aarch64-apple-darwin" / "release" / name, RUST / "target" / "x86_64-apple-darwin" / "release" / name)
        (app / "Contents" / "Info.plist").write_text(INFO_PLIST % (VERSION, VERSION), encoding="utf8")
        (app / "Contents" / "Resources").mkdir()
        shutil.copy(ROOT / "LICENSE", app / "Contents" / "Resources" / "LICENSE")
        run("codesign", "--force", "--deep", "--sign", "-", app)       # подпись «на месте»: без неё Apple Silicon не запустит программу; это не Developer ID
        out = REL / (base + ".zip")
        run("ditto", "-c", "-k", "--keepParent", app, out)
        exe, gui = macos / "steam-workers", macos / "Cosmo Coder"
    else:
        cargo()
        folder = STAGE / "cosmo-coder"
        folder.mkdir()
        rel = RUST / "target" / "release"
        gui_name = "Cosmo Coder" + EXE if OS == "windows" else "steam-workers-gui"
        shutil.copy(rel / ("steam-workers-gui" + EXE), folder / gui_name)
        shutil.copy(rel / ("steam-workers" + EXE), folder / ("steam-workers" + EXE))
        shutil.copy(ROOT / "LICENSE", folder / "LICENSE")
        (folder / "README.txt").write_text(README % (VERSION, gui_name, EXE), encoding="utf8")
        if OS == "linux":
            (folder / "cosmo-coder.desktop").write_text(DESKTOP, encoding="utf8")
            out = REL / (base + ".tar.gz")
            with tarfile.open(out, "w:gz") as t:      # tar сохраняет бит исполнения, zip артефакта CI его теряет
                t.add(folder, arcname="cosmo-coder")
        else:
            out = pathlib.Path(shutil.make_archive(str(REL / base), "zip", str(STAGE), "cosmo-coder"))
        exe, gui = folder / ("steam-workers" + EXE), folder / gui_name
    (REL / "EXE_PATH.txt").write_text(str(exe), encoding="utf8")
    (REL / "GUI_EXE_PATH.txt").write_text(str(gui), encoding="utf8")
    print("собрано:", out, flush=True)


if __name__ == "__main__":
    main()
