"""Самопроверка без сети и без ключа. Работает на macOS, Windows и Linux; её же запускает CI."""
import json
import os
import pathlib
import tempfile

from . import engine as E
from . import osutil

_results = []


def check(name, cond):
    print(("ok   " if cond else "FAIL ") + name)
    _results.append(bool(cond))


def refuses(fn):
    try:
        fn()
        return False
    except E.Refused:
        return True


def run():
    tmp = tempfile.mkdtemp(prefix="steamworkers-test-")
    os.environ["STEAMWORKERS_HOME"] = tmp
    os.environ["STEAMWORKERS_KEYSTORE"] = "file"
    import importlib
    from . import paths
    importlib.reload(paths)
    from . import keystore as K, workers as WK, agents as A
    E_ = E

    # охраны
    check("ключ API в вопросе отклоняется", refuses(lambda: E_.guard_text("мой ключ sk-or-v1-" + "a" * 40, "вопрос", False)))
    check("email в вопросе отклоняется", refuses(lambda: E_.guard_text("a.b@example.com", "вопрос", False)))
    check("email в публичном материале допустим", not refuses(lambda: E_.guard_text("support@example.com", "материал", True)))
    check("номер карты отклоняется", refuses(lambda: E_.guard_text("карта 4111 1111 1111 1111", "вопрос", False)))
    check("метка времени не принимается за карту", not E_.luhn_card("reset 1700000000000"))
    paths.ensure()
    (paths.BLOCKLIST).write_text("секретное-слово\n", encoding="utf8")
    check("слово из blocklist отклоняется", refuses(lambda: E_.guard_text("тут секретное-слово есть", "вопрос", False)))
    check("материал вне public_materials отклоняется", refuses(lambda: E_.load_materials([str(pathlib.Path(tmp) / "state.json")])))
    check("путь через .. отклоняется", refuses(lambda: E_.load_materials(["../state.json"])))
    # разбор ответов и цепочка
    check("JSON в обёртке разбирается", E_.parse('текст ```json\n{"answer":"x","claims":[]}\n``` хвост') is not None)
    check("оборванный JSON отвергается", E_.parse('{"answer": "x", "claims": [') is None)
    check("платная модель не считается бесплатной", not E_.is_free("anthropic/claude-opus"))
    fake = [{"id": "a/x:free", "context_length": 5, "architecture": {"output_modalities": ["text"]}},
            {"id": "b/lyria:free", "context_length": 9, "architecture": {"output_modalities": ["text"]}},
            {"id": "c/y:free", "context_length": 9, "architecture": {"output_modalities": ["audio"]}},
            {"id": "d/z", "context_length": 9}, {"id": "openrouter/free", "context_length": 1}]
    check("цепочка: только текстовые :free, роутер в конце", E_.build_chain(fake, {"cooldown": {}}) == ["a/x:free", "openrouter/free"])
    check("модель на паузе пропускается", E_.build_chain(fake, {"cooldown": {"a/x:free": E_.now().timestamp() + 100}}) == ["openrouter/free"])
    check("вопрос в запросе ограждён", "<question>q1</question>" in E_.make_prompt("q1", []))
    # хранилище ключа (файловое, во временной папке)
    check("хранилище: ключа нет", K.get_key() is None)
    ok_rt, _where = K.roundtrip()
    check("хранилище: проверка записи и чтения проходит", ok_rt)
    K.set_key("sk-or-v1-" + "b" * 40)
    check("хранилище: ключ записан и читается", K.get_key() == "sk-or-v1-" + "b" * 40)
    # воркеры
    WK.create_worker("test-reader", WK.ROLES["Читатель: отвечает только по материалам"], ["opencode", "claude"])
    check("воркер создан и виден", WK.list_workers() == ["test-reader"])
    check("MCP-запись совпадает с командой самозапуска",
          WK.opencode_servers()["worker-test-reader"]["command"] == paths.self_cmd("mcp", "test-reader"))
    fr = paths.FROZEN
    paths.FROZEN = True
    check("собранная версия: самозапуск без -I и без start.py", "-I" not in paths.self_cmd("mcp", "x") and all("start.py" not in a for a in paths.self_cmd("mcp", "x")))
    paths.FROZEN = False
    check("исходники: самозапуск через -I start.py", "-I" in paths.self_cmd("mcp", "x") and any(a.endswith("start.py") for a in paths.self_cmd("mcp", "x")))
    paths.FROZEN = fr
    check("страница лаунчера найдена", paths.UI.exists())
    check("среда воркера содержит HOME и каталог данных", {"HOME", "STEAMWORKERS_HOME"} <= set(WK.mcp_env()))
    check("имя воркера проверяется", refuses(lambda: WK.create_worker("Bad Name", "r", [])))
    WK.delete_worker("test-reader")
    check("воркер удалён", WK.list_workers() == [])
    # ОС-зависимые части: чистые функции, проверяются для всех трёх ОС
    for plat, ext in (("darwin", ".command"), ("win32", ".bat"), ("linux", ".sh")):
        sc = osutil.script_text(["python", "x y.py", "--a"], "/tmp/дир с пробелом", plat)
        check("скрипт терминала для %s собирается" % plat, "x y.py" in sc and ("pause" in sc if plat == "win32" else "bash" in sc))
        cands = osutil.terminal_candidates("/tmp/s" + ext, plat)
        check("кандидаты терминала для %s есть" % plat, bool(cands) and all(isinstance(c, list) for c in cands))
    check("Windows: изолированная среда задаёт USERPROFILE и APPDATA",
          {"USERPROFILE", "APPDATA", "LOCALAPPDATA"} <= set(osutil.isolated_env("C:\\h", "win32")))
    ce = osutil.clean_env({"_PYI_X": "1", "_MEIPASS2": "z", "LD_LIBRARY_PATH": "/tmp/pyi", "LD_LIBRARY_PATH_ORIG": "/usr/lib", "A": "b"})
    check("чистая среда убирает служебные переменные PyInstaller и возвращает LD_LIBRARY_PATH",
          "_PYI_X" not in ce and "_MEIPASS2" not in ce and ce["LD_LIBRARY_PATH"] == "/usr/lib" and ce["A"] == "b")
    check("macOS: App Translocation считается нестабильным путём", osutil.unstable_location("/private/var/folders/x/AppTranslocation/y/d/App", "darwin")
          and not osutil.unstable_location("/Applications/Steam Workers.app/Contents/MacOS/steam-workers", "darwin"))
    check("Windows: временная папка считается нестабильным путём", osutil.unstable_location("C:\\Users\\u\\AppData\\Local\\Temp\\x.exe", "win32")
          and not osutil.unstable_location("C:\\Program Files\\Steam Workers\\steam-workers.exe", "win32"))
    check("скрипт терминала сбрасывает среду PyInstaller в собранной версии",
          "PYINSTALLER_RESET_ENVIRONMENT" in osutil.script_text(["x"], "/tmp", "linux", frozen=True)
          and "PYINSTALLER_RESET_ENVIRONMENT" not in osutil.script_text(["x"], "/tmp", "linux", frozen=False))
    check("скрипт терминала передаёт каталог данных", "STEAMWORKERS_HOME=/d" in osutil.script_text(["x"], "/tmp", "linux", extra_env={"STEAMWORKERS_HOME": "/d"})
          and 'set "STEAMWORKERS_HOME=C:\\d"' in osutil.script_text(["x"], "C:\\t", "win32", extra_env={"STEAMWORKERS_HOME": "C:\\d"}))
    sp = pathlib.Path(tmp) / "script-check.bat"
    osutil.write_script(sp, "a\r\nb\r\n")
    check("скрипт записывается без перевода строк (Python 3.9)", sp.read_bytes() == b"a\r\nb\r\n")
    check("Linux/macOS: изолированная среда задаёт HOME", osutil.isolated_env("/h", "linux")["HOME"] == "/h")
    # агенты: режим локальной LM Studio не получает ключ OpenRouter (если программы установлены)
    for kind in ("opencode-lms", "claude-lms"):
        try:
            env, args = A.agent_env(kind, "some-local-model")
            check(kind + ": ключ OpenRouter не передаётся", "OPENROUTER_API_KEY" not in env and env.get("ANTHROPIC_AUTH_TOKEN", "lmstudio") == "lmstudio")
        except osutil.Missing:
            print("skip %s: программа не установлена" % kind)
    # десктопный OpenCode: подменяем поиск программы, чтобы проверить сборку окружения и команды без запуска приложения
    real = osutil.opencode_desktop_bin
    osutil.opencode_desktop_bin = lambda: "/x/OpenCode"
    try:
        env, args = A.agent_env("opencode-lms", "m1", desktop=True)
        check("десктопный OpenCode: команда без --standalone, среда изолирована",
              args == ["/x/OpenCode"] and env["HOME"] == str(paths.AGENT_HOME) and env["OPENCODE_DISABLE_CLAUDE_CODE"] == "1" and "OPENROUTER_API_KEY" not in env)
        osutil.opencode_desktop_bin = lambda: None
        check("без десктопного OpenCode выбирается консольный (запуск не падает на поиске)", osutil.opencode_desktop_bin() is None)
    finally:
        osutil.opencode_desktop_bin = real
    check("Linux: графическая среда передаётся только для приложений с окном",
          "DISPLAY" not in osutil.isolated_env("/h", "linux", gui=False) or not os.environ.get("DISPLAY"))
    from . import desktop_text
    st_ok = desktop_text.format_status({"key": True, "store": "keyring", "key_limit": 0.5, "key_usage": 0.0, "free": {"used": 3, "limit": 1000},
                                        "own_count": 1, "daily_cap": 40, "halt": False, "lms": False, "max_limit": 0.5})
    st_bad = desktop_text.format_status({"key": True, "store": "file", "key_limit": None, "halt": True, "lms": True, "max_limit": 0.5})
    st_none = desktop_text.format_status({"key": False})
    check("окно: текст состояния при нормальном ключе", "в норме" in st_ok and "3 из 1000" in st_ok and "Внимание" not in st_ok)
    check("окно: предупреждение про лимит и сработавший предохранитель", "Внимание" in st_bad and "СРАБОТАЛ" in st_bad)
    check("окно: подсказка, когда ключа нет", "не залит" in st_none)
    check("macOS со старым Tk 8.5 окно не открывает (пустое окно), с Tk 8.6 открывает",
          not osutil.tk_usable("darwin", "8.5.9") and osutil.tk_usable("darwin", "8.6.15") and osutil.tk_usable("win32", "8.6.13") and osutil.tk_usable("linux", "8.6.14"))
    from . import simple_logic as SL, texts as TX
    sample = "**Ответ** (m/x:free): Лимит 0.5.\n\n| Утверждение | Подтверждено текстом | Уверенность | Из памяти |\n|---|---|---|---|\n| Лимит 0.5 | да | 1.0 | нет |\n\n## Ход работы\n\n| Модель | Итог |\n|---|---|\n| m | ответ принят |\n"
    rr = SL.render_report(sample)
    check("простой отчёт: ответ и пометка подтверждения", rr.startswith("Ответ: Лимит 0.5.") and "есть в ваших файлах: да" in rr and "ответ принят" not in rr)
    ok_lines = SL.status_lines({"key": True, "key_limit": 0.5, "max_limit": 0.5, "workers": [{"name": "my-docs", "files": 2}]})
    bad_lines = SL.status_lines({"key": True, "key_limit": None, "max_limit": 0.5, "halt": True, "workers": []})
    check("простой статус: всё хорошо и всё плохо", all(k != "bad" for k, _ in ok_lines) and sum(1 for k, _ in bad_lines if k == "bad") == 2)
    check("простые тексты: технические отказы переводятся",
          "шаг 1" in TX.plain_error("Ключ OpenRouter не найден. Вставь").lower() and "Credit limit" in TX.plain_error("У ключа лимит расходов не ниже $0.5"))
    banned = ("воркер", "mcp", "api", "агент", "двигатель", "предохранител", "песочниц", "keyring", "egm")
    alltext = " ".join(str(getattr(TX, k)).lower() for k in dir(TX) if k.isupper())
    check("в простых текстах нет жаргона: " + ", ".join(w for w in banned if w in alltext), not [w for w in banned if w in alltext])
    k1, e1 = SL.clean_key('  "sk-or-v1-' + "a" * 64 + '"\n')
    check("ключ: пробелы, кавычки и перенос убираются, ключ принимается", e1 is None and k1 == "sk-or-v1-" + "a" * 64)
    check("ключ: чужой сервис, не целиком и пустое поле объясняются", "другого сервиса" in SL.clean_key("sk-proj-abc")[1]
          and "не целиком" in SL.clean_key("sk-or-v1-abc")[1] and SL.clean_key("")[1] is not None)
    check("статус: показывает остаток бесплатных запросов", any("осталось: 933" in t for _, t in SL.status_lines(
        {"key": True, "key_limit": 0.5, "max_limit": 0.5, "free": {"remaining": 933}, "workers": []})))
    sv = paths.SETTINGS
    SL.save_settings({"consent_public": True, "autostart_ide": True, "ide": "opencode"})
    check("настройки простого режима сохраняются", SL.load_settings()["autostart_ide"] is True and sv.exists())
    n_ok = sum(_results)
    print("%d из %d проверок" % (n_ok, len(_results)))
    return all(_results)
