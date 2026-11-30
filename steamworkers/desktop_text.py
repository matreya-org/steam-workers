"""Тексты окна без tkinter (чтобы самопроверка работала и там, где tkinter не установлен)."""


def format_status(s):
    """Текст блока «Состояние». Чистая функция: её проверяет самопроверка."""
    L = []
    if not s.get("key"):
        L.append("Ключ: не залит. Вставь ключ OpenRouter в поле выше.")
    else:
        lim = s.get("key_limit")
        L.append("Ключ: в сейфе (%s) · лимит расходов: %s · расход: $%.4f" % (s.get("store", "?"), "нет" if lim is None else "$%s" % lim, s.get("key_usage") or 0.0))
        if lim is None or lim > s.get("max_limit", 0.5):
            L.append("Внимание: агенты через OpenRouter откажут, пока лимит ключа не станет не больше $%s (поставь на openrouter.ai/settings/keys)." % s.get("max_limit", 0.5))
        f = s.get("free") or {}
        L.append("Запросов бесплатных моделей за сутки: %s из %s · счётчик воркера: %s из %s" % (f.get("used", "?"), f.get("limit", "?"), s.get("own_count"), s.get("daily_cap")))
    L.append("Предохранитель: " + ("СРАБОТАЛ (расход ключа вырос), работа остановлена, см. state.json" if s.get("halt") else "в норме"))
    L.append("LM Studio: " + ("отвечает" if s.get("lms") else "не отвечает"))
    if s.get("net_error"):
        L.append("Сеть: " + s["net_error"])
    return "\n".join(L)
