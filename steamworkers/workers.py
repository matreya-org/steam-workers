"""Фабрика воркеров: имя, роль и папка материалов; воркер становится MCP-инструментом ask_<имя> в подключённых IDE.
Реестр: <данные>/workers/<имя>/worker.json. OpenCode и Claude Code лаунчера читают реестр при каждом запуске,
Antigravity правится в ~/.gemini/config/mcp_config.json с резервной копией."""
import json
import os
import pathlib
import re
import shutil
import sys
import time

from . import engine as E
from . import osutil, paths

REAL_HOME = str(pathlib.Path.home())
ANTIGRAVITY_CFG = pathlib.Path.home() / ".gemini" / "config" / "mcp_config.json"
TARGETS = {"opencode": "OpenCode (лаунчер)", "claude": "Claude Code + EGM (лаунчер)", "antigravity": "Antigravity (твоя IDE)"}
ROLES = {
    "Читатель: отвечает только по материалам": "Answer strictly from the provided materials. If they do not contain the answer, say so. "
                                               "Point out contradictions between documents instead of smoothing them over.",
    "Критик: ищет ошибки и слабые места": "Act as an adversarial reviewer. List errors, unstated assumptions and weak points, each with evidence "
                                          "from the provided materials. Do not praise.",
    "Сравнение вариантов": "Compare the options in the question: criteria, evidence from the materials, unknowns. "
                           "Give no recommendation that the evidence does not support.",
}
NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{1,30}$")


def server_name(name):
    return "worker-" + name


def mcp_command(name):
    return paths.self_cmd("mcp", name)


def mcp_env():
    """Процесс воркера получает настоящую домашнюю папку (читать ключ); агент IDE её не получает."""
    env = {"HOME": REAL_HOME, "USERPROFILE": REAL_HOME, "STEAMWORKERS_HOME": str(paths.DATA)}
    # то, без чего Windows, onefile-распаковка и Secret Service в Linux не работают
    for k in ("SystemRoot", "TEMP", "TMP", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "PATH", "LANG"):
        if os.environ.get(k):
            env[k] = os.environ[k]
    if os.environ.get("STEAMWORKERS_KEYSTORE"):
        env["STEAMWORKERS_KEYSTORE"] = os.environ["STEAMWORKERS_KEYSTORE"]
    return env


def load(name):
    return json.loads((paths.WORKERS / name / "worker.json").read_text(encoding="utf8"))


def list_workers():
    return sorted(p.parent.name for p in paths.WORKERS.glob("*/worker.json")) if paths.WORKERS.exists() else []


def materials_dir(name):
    return paths.PUBLIC / name


def worker_materials(name):
    d = materials_dir(name)
    files = sorted(f for f in d.glob("*") if f.suffix.lower() in (".md", ".txt") and f.is_file()) if d.exists() else []
    return [str(f) for f in files]


def ask_worker(name, question, cross=False):
    return E.ask(question, worker_materials(name), cross, name=name, role=load(name)["role"])


def opencode_servers():
    out = {}
    for n in list_workers():
        if "opencode" in load(n).get("targets", []):
            out[server_name(n)] = {"type": "local", "command": mcp_command(n), "environment": mcp_env()}
    return out


def claude_config():
    out = {}
    for n in list_workers():
        if "claude" in load(n).get("targets", []):
            c = mcp_command(n)
            out[server_name(n)] = {"command": c[0], "args": c[1:], "env": mcp_env()}
    return {"mcpServers": out}


def _antigravity_update(add=None, remove=None, cfg=None):
    cfg = cfg or ANTIGRAVITY_CFG
    if not cfg.exists():
        raise E.Refused("конфигурация Antigravity не найдена: " + str(cfg))
    d = json.loads(cfg.read_text(encoding="utf8"))
    backup = cfg.with_name(cfg.name + ".bak-" + time.strftime("%Y%m%d-%H%M%S"))
    shutil.copy2(cfg, backup)
    srv = d.setdefault("mcpServers", {})
    if add:
        c = mcp_command(add)
        srv[server_name(add)] = {"command": c[0], "args": c[1:], "env": mcp_env()}
    if remove:
        srv.pop(server_name(remove), None)
    cfg.write_text(json.dumps(d, indent=2, ensure_ascii=False), encoding="utf8")
    return backup


def create_worker(name, role, targets):
    if not NAME_RE.match(name):
        raise E.Refused("имя: 2–31 символ, латиница строчными, цифры и дефис")
    paths.ensure()
    if (paths.WORKERS / name / "worker.json").exists():
        raise E.Refused("воркер с таким именем уже есть")
    E.guard_text(role, "роль", allow_email=False)
    (paths.WORKERS / name).mkdir(parents=True)
    materials_dir(name).mkdir(parents=True, exist_ok=True)
    (paths.WORKERS / name / "worker.json").write_text(json.dumps(
        {"name": name, "role": role, "targets": [], "created": time.strftime("%Y-%m-%d %H:%M:%S")}, ensure_ascii=False, indent=1), encoding="utf8")
    return connect(name, targets)


def connect(name, targets):
    w = load(name)
    notes = []
    old, new = set(w.get("targets", [])), set(targets)
    if "antigravity" in new and paths.FROZEN and osutil.unstable_location(sys.executable):
        raise E.Refused("Программа запущена из временного места (" + sys.executable + "). Перенеси её в постоянную папку "
                        "(macOS: /Applications) и запусти оттуда: путь попадает в настройки IDE.")
    if "antigravity" in new:
        notes.append("Antigravity: запись добавлена, копия до правки: " + _antigravity_update(add=name).name)
    elif "antigravity" in old:
        notes.append("Antigravity: запись убрана, копия: " + _antigravity_update(remove=name).name)
    w["targets"] = sorted(new)
    (paths.WORKERS / name / "worker.json").write_text(json.dumps(w, ensure_ascii=False, indent=1), encoding="utf8")
    if "opencode" in new or "claude" in new:
        notes.append("OpenCode и Claude Code лаунчера подхватят воркера при следующем запуске")
    return notes


def delete_worker(name):
    w = load(name)
    if "antigravity" in w.get("targets", []):
        _antigravity_update(remove=name)
    shutil.rmtree(paths.WORKERS / name)
    d = materials_dir(name)
    if d.exists() and not any(d.iterdir()):
        d.rmdir()
    return "Воркер удалён. Папка материалов осталась, если в ней были файлы: " + str(d)


def repair():
    """Переписывает записи воркеров в Antigravity под текущий путь программы (после переезда или обновления)."""
    done = []
    for n in list_workers():
        if "antigravity" in load(n).get("targets", []):
            _antigravity_update(add=n)
            done.append(n)
    return done
