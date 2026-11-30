"""Запуск агентов (OpenCode, Claude Code с плагином EGM) на бесплатных моделях OpenRouter или на локальной LM Studio.
Агент работает со своей домашней папкой и своими каталогами конфигурации: личные файлы и правила пользователя не подхватываются."""
import json
import os
import pathlib
import re
import subprocess
import sys
import time
import urllib.request

from . import engine as E
from . import keystore, osutil, paths
from . import workers as WK

LMS_URL = "http://127.0.0.1:1234"
KEY_RE = re.compile(r"^sk-or-v1-[A-Za-z0-9]{32,}$")
MAX_AGENT_KEY_LIMIT = 0.5      # агент видит ключ в окружении: лимит расходов ключа не больше $0.5
EGM_DIR = pathlib.Path.home() / ".claude" / "plugins" / "marketplaces" / "egm"
KINDS = ("opencode", "claude", "opencode-lms", "claude-lms")


def stored_key():
    k = keystore.get_key()
    return k if k and KEY_RE.match(k) else None


def lms_models():
    try:
        with urllib.request.urlopen(LMS_URL + "/v1/models", timeout=3) as r:
            return [m["id"] for m in json.load(r).get("data", [])]
    except Exception:
        return None


def agent_env(kind, model, key=None, desktop=False):
    """Окружение и команда агента. Возвращает (env, args)."""
    local = kind.endswith("-lms")
    paths.ensure()
    env = osutil.isolated_env(paths.AGENT_HOME, gui=desktop)
    if kind.split("-")[0] == "opencode":
        exe = osutil.opencode_desktop_bin() if desktop else osutil.opencode_bin()
        if not exe:
            raise osutil.Missing("OpenCode не найден. Установи: https://opencode.ai")
        cfg = paths.OC_CONFIG / "opencode"
        cfg.mkdir(parents=True, exist_ok=True)
        if local:
            conf = {"$schema": "https://opencode.ai/config.json", "model": "lmstudio/" + model, "small_model": "lmstudio/" + model,
                    "enabled_providers": ["lmstudio"], "providers": {"lmstudio": {"settings": {"baseURL": LMS_URL + "/v1"}}}}
        else:
            conf = {"$schema": "https://opencode.ai/config.json", "model": "openrouter/" + model, "small_model": "openrouter/" + model,
                    "enabled_providers": ["openrouter"]}
        servers = WK.opencode_servers()
        if servers:
            conf["mcp"] = {"servers": servers}
        (cfg / "opencode.json").write_text(json.dumps(conf, indent=1), encoding="utf8")
        env.update(XDG_CONFIG_HOME=str(paths.OC_CONFIG), XDG_DATA_HOME=str(paths.OC_DATA), XDG_STATE_HOME=str(paths.OC_DATA),
                   XDG_CACHE_HOME=str(paths.OC_DATA), OPENCODE_DISABLE_CLAUDE_CODE="1", OPENCODE_DISABLE_AUTOUPDATE="1")
        if not local:
            env["OPENROUTER_API_KEY"] = key or E.api_key()
        return env, ([exe] if desktop else [exe, "--standalone"])
    exe = osutil.claude_bin()
    if not exe:
        raise osutil.Missing("Claude Code не найден. Установи: https://claude.com/claude-code")
    paths.CC_CONFIG.mkdir(parents=True, exist_ok=True)
    env.update(CLAUDE_CONFIG_DIR=str(paths.CC_CONFIG), ANTHROPIC_API_KEY="", ANTHROPIC_MODEL=model, ANTHROPIC_DEFAULT_OPUS_MODEL=model,
               ANTHROPIC_DEFAULT_SONNET_MODEL=model, ANTHROPIC_DEFAULT_HAIKU_MODEL=model, ANTHROPIC_SMALL_FAST_MODEL=model,
               CLAUDE_CODE_SUBAGENT_MODEL=model, CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", DISABLE_AUTOUPDATER="1")
    if local:
        env.update(ANTHROPIC_BASE_URL=LMS_URL, ANTHROPIC_AUTH_TOKEN="lmstudio")
    else:
        env.update(ANTHROPIC_BASE_URL="https://openrouter.ai/api", ANTHROPIC_AUTH_TOKEN=key or E.api_key())
    args = [exe]
    if (EGM_DIR / "plugin.json").exists():
        args += ["--plugin-dir", str(EGM_DIR)]
    mcp = WK.claude_config()
    if mcp["mcpServers"]:
        mf = paths.AGENT / "mcp-claude.json"
        mf.write_text(json.dumps(mcp, indent=1), encoding="utf8")
        args += ["--mcp-config", str(mf)]
    return env, args


def launch(kind, model, ack):
    """Проверки и запуск окна терминала. Возвращает сообщение пользователю."""
    if kind not in KINDS:
        raise E.Refused("неизвестный двигатель")
    if not kind.endswith("-lms"):
        if not ack:
            raise E.Refused("Подтверди, что понимаешь: запросы уходят бесплатным провайдерам, только публичное.")
        if E.load_state()["halt"]:
            raise E.Refused("Предохранитель сработал: раньше зафиксирован расход. Разбор в state.json.")
        key = stored_key()
        if not key:
            raise E.Refused("Сначала залей ключ в сейф.")
        lim = E.call(key, "/key")["data"].get("limit")
        if lim is None or lim > MAX_AGENT_KEY_LIMIT:
            raise E.Refused("У ключа лимит расходов не ниже $%s: агент видит ключ в окружении. Поставь лимит на openrouter.ai/settings/keys и залей ключ заново." % MAX_AGENT_KEY_LIMIT)
        if not model.endswith(":free"):
            raise E.Refused("Через OpenRouter допускаются только модели :free")
    paths.SANDBOX.mkdir(parents=True, exist_ok=True)
    if kind.split("-")[0] == "opencode" and osutil.opencode_desktop_bin():
        return launch_desktop(kind, model)
    agent_env(kind, model, key=None if kind.endswith("-lms") else "x")  # быстрая проверка, что программа найдена (ключ в конфиг не пишется)
    argv = paths.self_cmd("exec-agent", kind, model, str(paths.SANDBOX))
    extra = {"STEAMWORKERS_HOME": str(paths.DATA)}          # окно терминала не наследует среду страницы
    if os.environ.get("STEAMWORKERS_KEYSTORE"):
        extra["STEAMWORKERS_KEYSTORE"] = os.environ["STEAMWORKERS_KEYSTORE"]
    osutil.launch_terminal(argv, paths.SANDBOX, paths.RUN, "%s-%d" % (kind, int(time.time())), extra_env=extra)
    return "Двигатель запущен в окне терминала. Работает в папке " + str(paths.SANDBOX)


def exec_agent(kind, model, folder):
    """Выполняется внутри окна терминала."""
    local = kind.endswith("-lms")
    if kind not in KINDS:
        sys.exit("неизвестный вид запуска")
    if not local and not model.endswith(":free"):
        sys.exit("отказ: через OpenRouter допускаются только модели :free")
    key = None if local else E.api_key()
    baseline_before = None
    if key:
        st = E.load_state()
        baseline_before = E.call(key, "/key")["data"].get("usage") or 0.0
        if st["usage_baseline"] is None:
            st["usage_baseline"] = baseline_before
            E.save_state(st)
    env, args = agent_env(kind, model, key)
    where = "локально (LM Studio), наружу ничего не уходит" if local else "бесплатные провайдеры OpenRouter, только публичное"
    print("\n=== %s · модель %s · папка %s\n=== %s\n" % (kind, model, folder, where))
    subprocess.run(args + ([folder] if kind.startswith("opencode") else []), env=env, cwd=folder)
    if key:
        time.sleep(45)  # счётчик расхода обновляется с задержкой
        used = E.call(key, "/key")["data"].get("usage") or 0.0
        st = E.load_state()
        if used - st["usage_baseline"] > 1e-9:
            st["halt"] = True
            E.save_state(st)
            print("\n!!! РАСХОД КРЕДИТОВ КЛЮЧА: %.6f. Лаунчер остановлен до разбора." % (used - st["usage_baseline"]))
            return
    print("\nРасход кредитов за сессию: 0. Можно закрыть окно." if key else "\nГотово. Можно закрыть окно.")


DESKTOP = []


def launch_desktop(kind, model):
    """Открывает десктопное приложение OpenCode с изолированной средой, бесплатной моделью и воркерами. Окна терминала нет."""
    exe = osutil.opencode_desktop_bin()
    if osutil.desktop_running(exe):
        raise E.Refused("OpenCode уже запущен. Закрой его полностью (Cmd+Q) и нажми снова: иначе второй запуск отдаст управление первому "
                        "и наши настройки, ключ и воркеры не подхватятся.")
    local = kind.endswith("-lms")
    key = None if local else E.api_key()
    if key:
        st = E.load_state()
        if st["usage_baseline"] is None:
            st["usage_baseline"] = E.call(key, "/key")["data"].get("usage") or 0.0
            E.save_state(st)
    env, args = agent_env(kind, model, key, desktop=True)
    DESKTOP.append(osutil.spawn_detached(args + [str(paths.SANDBOX)], env, paths.SANDBOX))
    return ("OpenCode (десктоп) запущен: модель %s, папка %s. Расход ключа сверяется при каждом обновлении страницы." % (model, paths.SANDBOX))
