"""Пути. Код лежит в репозитории, данные пользователя (ключ-файл, состояние, отчёты, воркеры, материалы) в его домашней папке."""
import os
import pathlib

PKG = pathlib.Path(__file__).resolve().parent
ROOT = PKG.parent
START = ROOT / "start.py"
DATA = pathlib.Path(os.environ.get("STEAMWORKERS_HOME") or (pathlib.Path.home() / ".steam-workers"))
STATE, LEDGER = DATA / "state.json", DATA / "ledger.jsonl"
REPORTS, PUBLIC, JOBS, WORKERS = DATA / "reports", DATA / "public_materials", DATA / "jobs", DATA / "workers"
BLOCKLIST = DATA / "blocklist.txt"
AGENT = DATA / "agent"                      # изолированная среда агентов
AGENT_HOME, SANDBOX, RUN = AGENT / "home", AGENT / "sandbox", AGENT / "run"
OC_CONFIG, OC_DATA, CC_CONFIG = AGENT / "oc-config", AGENT / "oc-data", AGENT / "cc-config"


def ensure():
    for p in (DATA, REPORTS, PUBLIC, WORKERS, JOBS, AGENT_HOME, SANDBOX, RUN):
        p.mkdir(parents=True, exist_ok=True)
    if not BLOCKLIST.exists():
        BLOCKLIST.write_text("# слова, при которых воркер отказывается принять вопрос или материал (по одному в строке)\n", encoding="utf8")
