"""Хранилище ключа OpenRouter. Порядок: пакет keyring (Связка ключей macOS, Диспетчер учётных данных Windows, Secret Service в Linux),
на macOS без keyring системная команда security, иначе файл с правами только для владельца (самый слабый вариант)."""
import os
import subprocess
import sys

from . import paths

SERVICE, ACCOUNT = "steam-workers", "openrouter"


def _keyring():
    if os.environ.get("STEAMWORKERS_KEYSTORE") == "file":
        return None
    try:
        import keyring  # noqa: F401
        return keyring
    except Exception:
        return None


def backend():
    if os.environ.get("STEAMWORKERS_KEYSTORE") == "file":
        return "file"
    if _keyring():
        return "keyring"
    return "macos-security" if sys.platform == "darwin" else "file"


def get_key():
    b = backend()
    if b == "keyring":
        try:
            v = _keyring().get_password(SERVICE, ACCOUNT)
            if v:
                return v.strip()
        except Exception:
            pass
    if b == "macos-security":
        r = subprocess.run(["security", "find-generic-password", "-s", SERVICE, "-w"], capture_output=True, text=True)
        if r.returncode == 0 and r.stdout.strip():
            return r.stdout.strip()
        return None
    f = paths.DATA / "key"
    return f.read_text(encoding="utf8").strip() if f.exists() else None


def set_key(k):
    """Сохраняет ключ, возвращает название хранилища для показа пользователю."""
    b = backend()
    if b == "keyring":
        _keyring().set_password(SERVICE, ACCOUNT, k)
        return "системное хранилище (keyring)"
    if b == "macos-security":
        r = subprocess.run(["security", "add-generic-password", "-a", ACCOUNT, "-s", SERVICE, "-w", k, "-U"], capture_output=True)
        if r.returncode == 0:
            return "Связка ключей macOS"
    paths.ensure()
    f = paths.DATA / "key"
    f.write_text(k, encoding="utf8")
    try:
        os.chmod(f, 0o600)
    except OSError:
        pass
    return "файл " + str(f) + " (слабее системного хранилища; поставь пакет keyring: pip install keyring)"
