"""Хранилище ключа OpenRouter. Порядок попыток: пакет keyring (Связка ключей macOS, Диспетчер учётных данных Windows, Secret Service в Linux),
на macOS системная команда security, и в самом конце файл с правами только для владельца (слабее всего).
Если системное хранилище недоступно или отказало, запись уходит дальше по списку, а пользователю сообщается, куда именно попал ключ."""
import os
import subprocess
import sys

from . import paths

SERVICE, ACCOUNT = "steam-workers", "openrouter"


def _keyring():
    if os.environ.get("STEAMWORKERS_KEYSTORE") == "file":
        return None
    try:
        import keyring
        from keyring.backends import fail
        if isinstance(keyring.get_keyring(), fail.Keyring):
            return None
        return keyring
    except Exception:
        return None


def order():
    if os.environ.get("STEAMWORKERS_KEYSTORE") == "file":
        return ["file"]
    o = []
    if _keyring():
        o.append("keyring")
    if sys.platform == "darwin":
        o.append("macos-security")
    o.append("file")
    return o


def backend():
    return order()[0]


def _file(account):
    return paths.DATA / ("key" if account == ACCOUNT else "key-" + account)


def _get(b, account):
    if b == "keyring":
        return _keyring().get_password(SERVICE, account)
    if b == "macos-security":
        r = subprocess.run(["security", "find-generic-password", "-a", account, "-s", SERVICE, "-w"], capture_output=True, text=True)
        return r.stdout.strip() if r.returncode == 0 else None
    f = _file(account)
    return f.read_text(encoding="utf8").strip() if f.exists() else None


def _set(b, account, value):
    if b == "keyring":
        _keyring().set_password(SERVICE, account, value)
    elif b == "macos-security":
        r = subprocess.run(["security", "add-generic-password", "-a", account, "-s", SERVICE, "-w", value, "-U"], capture_output=True)
        if r.returncode != 0:
            raise RuntimeError("security failed")
    else:
        paths.ensure()
        f = _file(account)
        f.write_text(value, encoding="utf8")
        try:
            os.chmod(f, 0o600)
        except OSError:
            pass


def _delete(b, account):
    try:
        if b == "keyring":
            _keyring().delete_password(SERVICE, account)
        elif b == "macos-security":
            subprocess.run(["security", "delete-generic-password", "-a", account, "-s", SERVICE], capture_output=True)
        else:
            _file(account).unlink()
    except Exception:
        pass


def get_key(account=ACCOUNT):
    for b in order():
        try:
            v = _get(b, account)
        except Exception:
            v = None
        if v:
            return v.strip()
    return None


LABELS = {"keyring": "системное хранилище (keyring)", "macos-security": "Связка ключей macOS"}


def set_key(k, account=ACCOUNT):
    """Сохраняет ключ в первое сработавшее хранилище, возвращает его описание для пользователя."""
    for b in order():
        try:
            _set(b, account, k)
            if _get(b, account) == k:
                if b == "file":
                    return "файл " + str(_file(account)) + " (слабее системного хранилища; установи пакет keyring или проверь его работу)"
                return LABELS[b]
        except Exception:
            continue
    raise RuntimeError("ключ не удалось сохранить ни в одно хранилище")


def roundtrip():
    """Проверка записи и чтения на реальном хранилище с тестовым значением. Возвращает (успех, описание хранилища)."""
    acct, val = ACCOUNT + "-check", "check-" + os.urandom(6).hex()
    try:
        where = set_key(val, acct)
        ok = get_key(acct) == val
        for b in order():
            _delete(b, acct)
        return ok, where.split(" (")[0]
    except Exception as e:
        return False, "ошибка: " + repr(e)[:80]
