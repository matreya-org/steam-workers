"""Логика простого режима без tkinter: настройки, помощник по умолчанию, выбор модели, автозапуск среды, простой текст состояния."""
import json
import re

from . import agents as A
from . import engine as E
from . import osutil, paths, texts, web
from . import workers as WK

DEFAULT_HELPER = "my-docs"
DEFAULT_SETTINGS = {"consent_public": False, "autostart_ide": False, "ide": "opencode"}


def load_settings():
    s = dict(DEFAULT_SETTINGS)
    try:
        s.update(json.loads(paths.SETTINGS.read_text(encoding="utf8")))
    except Exception:
        pass
    return s


def save_settings(s):
    paths.ensure()
    paths.SETTINGS.write_text(json.dumps(s, indent=1, ensure_ascii=False), encoding="utf8")


def ensure_helper():
    """Создаёт помощника по документам для новичка, если его ещё нет. Возвращает (имя, создан ли сейчас)."""
    if DEFAULT_HELPER in WK.list_workers():
        return DEFAULT_HELPER, False
    WK.create_worker(DEFAULT_HELPER, WK.ROLES["Читатель: отвечает только по материалам"], ["opencode", "claude"])
    return DEFAULT_HELPER, True


def helper_files():
    return len(WK.worker_materials(DEFAULT_HELPER)) if DEFAULT_HELPER in WK.list_workers() else 0


def auto_model(kind="or"):
    """Первая доступная бесплатная модель из цепочки (для OpenRouter) или первая загруженная в LM Studio."""
    return web.models(kind)[0]


def launch_ide(choice, ack=True):
    """Запуск среды программирования с нужными параметрами: бесплатная модель выбирается сама, среда изолирована. Возвращает текст для показа."""
    kind = "opencode" if choice == "opencode" else "claude"
    model = auto_model("or")
    A.launch(kind, model, ack)
    return texts.IDE_STARTED


def ide_installed(choice):
    return bool(osutil.opencode_desktop_bin() or osutil.opencode_bin()) if choice == "opencode" else bool(osutil.claude_bin())


def status_lines(s):
    """Простые строки «Всё ли в порядке». s это результат web.status()."""
    L = []
    if s.get("net_error"):
        L.append(("warn", texts.STATUS_NET))
    L.append(("ok", texts.STATUS_KEY_YES) if s.get("key") else ("bad", texts.STATUS_KEY_NO))
    if s.get("key") and (s.get("free") or {}).get("remaining") is not None:
        L.append(("ok", texts.STATUS_REQUESTS % s["free"]["remaining"]))
    if s.get("key"):
        lim = s.get("key_limit")
        ok = lim is not None and lim <= s.get("max_limit", 0.5)
        L.append(("ok", texts.STATUS_LIMIT_YES) if ok else ("bad", texts.STATUS_LIMIT_NO))
    if s.get("halt"):
        L.append(("bad", texts.STATUS_HALT))
    names = [w for w in s.get("workers", []) if w["name"] == DEFAULT_HELPER]
    L.append(("ok", texts.STATUS_HELPER_YES % names[0]["files"]) if names else ("warn", texts.STATUS_HELPER_NO))
    return L


def render_report(md):
    """Превращает справку помощника в простой текст: ответ и список утверждений с пометкой, подтверждено ли это вашими файлами."""
    out = []
    for line in md.splitlines():
        if line.startswith("**Ответ**"):
            m = re.match(r"\*\*Ответ\*\* \((.*?)\): (.*)", line)
            out.append("Ответ: " + (m.group(2) if m else line))
        elif line.startswith("|") and not line.startswith("|---"):
            cells = [c.strip() for c in line.strip("|").split("|")]
            if len(cells) >= 4 and cells[0] != "Утверждение":
                out.append("• %s\n    есть в ваших файлах: %s" % (cells[0], cells[1]))
        elif line.startswith("⚠"):
            out.append(line)
        elif "Модель сообщила" in line:
            out.append("Помощник не нашёл ответа в ваших файлах.")
    return "\n".join(out) if out else md


def clean_key(raw):
    """Чистит вставленный ключ (пробелы, переносы, кавычки) и проверяет его понятными словами. Возвращает (ключ, текст ошибки или None)."""
    k = (raw or "").strip().strip("\"'«»`").replace(" ", "").replace("\n", "").replace("\t", "")
    if not k:
        return k, "Вставьте ключ в поле и нажмите кнопку ещё раз."
    if k.startswith("sk-") and not k.startswith("sk-or-"):
        return k, "Это ключ другого сервиса. Нужен ключ с сайта OpenRouter: он начинается с sk-or-v1-."
    if not k.startswith("sk-or-v1-"):
        return k, "Это не похоже на ключ OpenRouter. Он начинается с sk-or-v1-: скопируйте его целиком."
    if len(k) < 60:
        return k, "Ключ скопирован не целиком: он заметно длиннее. Скопируйте его ещё раз."
    return k, None
