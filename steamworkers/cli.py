"""Точка входа: python start.py [app | serve | ask | status | selftest | mcp ИМЯ | exec-agent ВИД МОДЕЛЬ ПАПКА]"""
import argparse
import sys


def _utf8():
    """На Windows консоль по умолчанию не UTF-8: русский текст в print иначе роняет программу."""
    for s in (sys.stdout, sys.stderr):
        try:
            s.reconfigure(encoding="utf-8", errors="replace")
        except Exception:
            pass


def main(argv=None):
    _utf8()
    ap = argparse.ArgumentParser(prog="start.py", description="Steam Workers: воркеры-исследователи на бесплатных моделях OpenRouter")
    sub = ap.add_subparsers(dest="cmd")
    s = sub.add_parser("serve"); s.add_argument("--no-open", action="store_true")
    sub.add_parser("app"); sub.add_parser("tkcheck"); sub.add_parser("uitext")
    a = sub.add_parser("ask"); a.add_argument("question"); a.add_argument("--worker"); a.add_argument("--cross", action="store_true")
    sub.add_parser("status"); sub.add_parser("selftest"); sub.add_parser("repair"); sub.add_parser("keycheck")
    m = sub.add_parser("mcp"); m.add_argument("name")
    e = sub.add_parser("exec-agent"); e.add_argument("kind"); e.add_argument("model"); e.add_argument("folder")
    args = ap.parse_known_args(argv)[0]
    cmd = args.cmd or "app"
    from . import engine as E
    try:
        if cmd == "app":
            from . import osutil
            try:
                if not osutil.tk_usable():
                    raise ImportError("Tk 8.5 на macOS рисует пустое окно")
                from . import desktop
            except ImportError as why:
                if getattr(why, "name", None) not in ("tkinter", "_tkinter", None):
                    raise                      # поломка нашего модуля окна не должна прятаться за запасной страницей
                print("Окно недоступно (%s): открываю веб-страницу" % why)
                from . import web
                web.serve(open_browser=True)
            else:
                desktop.main()
        elif cmd == "uitext":
            from . import texts
            for k in dir(texts):
                v = getattr(texts, k)
                if k.isupper() and isinstance(v, str):
                    print(v)
                elif k.isupper() and isinstance(v, list):
                    for it in v:
                        print(" — ".join(it) if isinstance(it, tuple) else it)
        elif cmd == "tkcheck":
            import tkinter
            print("Tcl/Tk", tkinter.Tcl().call("info", "patchlevel"))
        elif cmd == "serve":
            from . import web
            web.serve(open_browser=not getattr(args, "no_open", False))
        elif cmd == "ask":
            from . import workers as WK
            path, ok = WK.ask_worker(args.worker, args.question, args.cross)[0:2] if args.worker else E.ask(args.question, [], args.cross)
            print(("готово: " if ok else "без ответа: ") + str(path))
        elif cmd == "status":
            from . import agents as A
            s_ = E.load_state(); k = A.stored_key()
            print("запросов за сутки (свой счётчик): %d из %d; остановлен: %s" % (s_["count"], E.DAILY_CAP, s_["halt"]))
            if k:
                d = E.call(k, "/key")["data"]
                print("счётчик OpenRouter:", d.get("free_model_daily_requests"), "| лимит ключа:", d.get("limit"), "| расход ключа:", d.get("usage"))
            else:
                print("ключа нет")
        elif cmd == "selftest":
            from . import selftest
            sys.exit(0 if selftest.run() else 1)
        elif cmd == "repair":
            from . import workers as WK
            done = WK.repair()
            print("переписаны записи Antigravity для воркеров:", ", ".join(done) or "нет")
        elif cmd == "keycheck":
            from . import keystore
            ok, name = keystore.roundtrip()
            print("хранилище ключа:", name, "| запись и чтение:", "ok" if ok else "ОШИБКА")
            sys.exit(0 if ok else 1)
        elif cmd == "mcp":
            from . import mcp_server
            mcp_server.run(args.name)
        elif cmd == "exec-agent":
            from . import agents as A
            A.exec_agent(args.kind, args.model, args.folder)
    except E.Refused as ex:
        print("ОТКАЗ:", ex)
        sys.exit(2)
