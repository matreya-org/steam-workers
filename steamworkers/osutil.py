"""Различия ОС: открыть папку или адрес, найти программу, изолированная среда агента, окно терминала."""
import os
import pathlib
import shutil
import subprocess
import sys
import webbrowser


class Missing(Exception):
    pass


def clean_env(env=None):
    """Окружение для дочерних программ без служебных переменных PyInstaller (иначе xdg-open, терминал и агент наследуют чужие библиотеки)."""
    e = dict(os.environ if env is None else env)
    for k in list(e):
        if k.startswith("_PYI") or k == "_MEIPASS2":
            e.pop(k)
    if "LD_LIBRARY_PATH_ORIG" in e:
        e["LD_LIBRARY_PATH"] = e.pop("LD_LIBRARY_PATH_ORIG")
    elif getattr(sys, "frozen", False):
        e.pop("LD_LIBRARY_PATH", None)
    return e


def unstable_location(path, platform=None):
    """True, если программа запущена из места, которое исчезнет (macOS App Translocation, образ диска, временная папка Windows)."""
    platform = platform or sys.platform
    p = str(path)
    if platform == "darwin":
        return "/AppTranslocation/" in p or p.startswith("/Volumes/")
    if platform.startswith("win"):
        return "\\temp\\" in p.lower()
    return False


def tk_usable(platform=None, version=None):
    """Можно ли открывать окно tkinter. Системный Tk 8.5 из Xcode на новых macOS рисует пустое окно: там вместо окна открываем веб-страницу."""
    platform = platform or sys.platform
    if version is None:
        try:
            import tkinter
            version = str(tkinter.Tcl().call("info", "patchlevel"))
        except Exception:
            return False
    return not (platform == "darwin" and str(version).startswith("8.5"))


def open_url(url):
    webbrowser.open(url)


def open_path(p):
    p = str(p)
    if sys.platform == "darwin":
        subprocess.run(["open", p], env=clean_env())
    elif sys.platform.startswith("win"):
        os.startfile(p)  # noqa: S606
    else:
        subprocess.run(["xdg-open", p], env=clean_env())


def find_tool(names, extra=()):
    for n in names:
        p = shutil.which(n)
        if p:
            return p
    for e in extra:
        if os.path.exists(str(e)):
            return str(e)
    return None


def opencode_bin():
    return find_tool(["opencode", "opencode-cli"], ["/Applications/OpenCode.app/Contents/Resources/opencode-cli"])


def opencode_desktop_bin():
    """Десктопное приложение OpenCode (не консольная версия). Путь можно задать переменной OPENCODE_DESKTOP_PATH."""
    p = os.environ.get("OPENCODE_DESKTOP_PATH")
    if p and os.path.exists(p):
        return p
    home = pathlib.Path.home()
    local = os.environ.get("LOCALAPPDATA", "")
    prog = os.environ.get("ProgramFiles", "")
    return find_tool([], ["/Applications/OpenCode.app/Contents/MacOS/OpenCode", home / "Applications" / "OpenCode.app" / "Contents" / "MacOS" / "OpenCode",
                          os.path.join(local, "Programs", "OpenCode", "OpenCode.exe"), os.path.join(prog, "OpenCode", "OpenCode.exe"),
                          "/opt/OpenCode/opencode-desktop", "/usr/bin/opencode-desktop"])


def desktop_running(exe, platform=None):
    """Запущено ли уже десктопное приложение: второй экземпляр отдал бы управление первому и проигнорировал нашу изолированную среду."""
    platform = platform or sys.platform
    if platform.startswith("win"):
        r = subprocess.run(["tasklist", "/FI", "IMAGENAME eq " + os.path.basename(exe)], capture_output=True, text=True)
        return os.path.basename(exe).lower() in r.stdout.lower()
    return subprocess.run(["pgrep", "-f", str(exe)], capture_output=True).returncode == 0


def spawn_detached(args, env, cwd):
    """Запускает графическую программу отдельно от нас, без терминала. Ключ передаётся только в среде процесса."""
    kw = dict(env=env, cwd=str(cwd), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if sys.platform.startswith("win"):
        kw["creationflags"] = 0x00000008 | 0x00000200      # DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    else:
        kw["start_new_session"] = True
    return subprocess.Popen(args, **kw)


def claude_bin():
    return find_tool(["claude"], [pathlib.Path.home() / ".local" / "bin" / "claude"])


def isolated_env(home, platform=None, gui=False):
    """Минимальное окружение для агента с чужой HOME: личные файлы конфигурации пользователя не подхватываются."""
    platform = platform or sys.platform
    env = {"PATH": os.environ.get("PATH", ""), "LANG": os.environ.get("LANG", "en_US.UTF-8"),
           "TERM": os.environ.get("TERM", "xterm-256color"), "HOME": str(home)}
    if gui and platform.startswith("linux"):
        for k in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"):
            if os.environ.get(k):
                env[k] = os.environ[k]
    if platform.startswith("win"):
        env.update(USERPROFILE=str(home), APPDATA=str(pathlib.Path(home) / "AppData" / "Roaming"),
                   LOCALAPPDATA=str(pathlib.Path(home) / "AppData" / "Local"))
        for k in ("SystemRoot", "COMSPEC", "PATHEXT", "TEMP", "TMP", "ProgramFiles", "ProgramData", "windir"):
            if k in os.environ:
                env[k] = os.environ[k]
    return env


def terminal_candidates(script, platform=None):
    """Возможные команды открытия окна терминала со скриптом (проверяются по очереди). Чистая функция: её проверяют тесты."""
    platform = platform or sys.platform
    s = str(script)
    if platform == "darwin":
        return [["open", "-a", "Terminal", s]]
    if platform.startswith("win"):
        return [["cmd", "/c", "start", "", "cmd", "/k", s]]
    return [["gnome-terminal", "--", "bash", s], ["konsole", "-e", "bash", s], ["xfce4-terminal", "-e", "bash " + s],
            ["kitty", "bash", s], ["alacritty", "-e", "bash", s], ["x-terminal-emulator", "-e", "bash", s], ["xterm", "-e", "bash", s]]


def script_text(argv, cwd, platform=None, frozen=False, extra_env=None):
    platform = platform or sys.platform
    if platform.startswith("win"):
        reset = "set PYINSTALLER_RESET_ENVIRONMENT=1\r\n" if frozen else ""
        reset += "".join('set "%s=%s"\r\n' % (k, v) for k, v in (extra_env or {}).items())
        return "@echo off\r\n" + reset + "cd /d " + subprocess.list2cmdline([str(cwd)]) + "\r\n" + subprocess.list2cmdline(argv) + "\r\necho.\r\npause\r\n"
    import shlex
    reset = "export PYINSTALLER_RESET_ENVIRONMENT=1\n" if frozen else ""
    reset += "".join("export %s=%s\n" % (k, shlex.quote(str(v))) for k, v in (extra_env or {}).items())
    return "#!/bin/bash\nrm -- \"$0\"\n" + reset + "cd " + shlex.quote(str(cwd)) + "\n" + " ".join(shlex.quote(a) for a in argv) + "\n"


def write_script(path, text):
    """Пишет скрипт без перевода строк (на Windows нужны \r\n как есть). Path.write_text(newline=) есть только с Python 3.10, а мы поддерживаем 3.9."""
    with open(str(path), "w", encoding="utf8", newline="") as f:
        f.write(text)


def launch_terminal(argv, cwd, run_dir, tag, platform=None, extra_env=None):
    """Открывает окно терминала и запускает в нём argv. Возвращает путь скрипта."""
    platform = platform or sys.platform
    run_dir = pathlib.Path(run_dir)
    run_dir.mkdir(parents=True, exist_ok=True)
    ext = ".bat" if platform.startswith("win") else (".command" if platform == "darwin" else ".sh")
    f = run_dir / (tag + ext)
    write_script(f, script_text(argv, cwd, platform, frozen=bool(getattr(sys, "frozen", False)), extra_env=extra_env))
    if not platform.startswith("win"):
        f.chmod(0o755)
    for cmd in terminal_candidates(f, platform):
        if platform.startswith("linux") and shutil.which(cmd[0]) is None:
            continue
        subprocess.Popen(cmd, env=clean_env())
        return f
    raise Missing("Не нашёлся терминал. Запусти вручную: " + subprocess.list2cmdline([str(a) for a in argv]))
