"""Десктопное окно (tkinter) в духе LM Studio: слева боковая панель с разделами, справа содержимое. Простые страницы для новичков и страница «Для опытных»."""
import queue
import threading
import tkinter as tk
from tkinter import messagebox, scrolledtext, ttk

from . import agents as A
from . import texts as T
from . import theme, web
from . import workers as WK
from .desktop_simple import SimpleUI
from .desktop_text import format_status
from .theme import PAL, card, style_text

ENGINES = [("OpenCode Desktop · бесплатные модели OpenRouter", "opencode"), ("Claude Code + EGM · бесплатные модели OpenRouter (в Терминале)", "claude"),
           ("OpenCode Desktop · локальная LM Studio", "opencode-lms"), ("Claude Code + EGM · локальная LM Studio (в Терминале)", "claude-lms")]
PAGES = [("start", "Начало"), ("docs", "Документы"), ("code", "Программа для кода"), ("status", "Состояние"), ("adv", T.ADVANCED_TAB)]


class App:
    def __init__(self):
        self.root = tk.Tk()
        self.root.title("Steam Workers")
        self.root.geometry("1180x720")
        self.root.minsize(980, 600)
        theme.apply(self.root)
        self.q = queue.Queue()
        self.status = {}
        self.web = web
        self.ack = tk.BooleanVar(value=False)
        self.engine = tk.StringVar(value=ENGINES[0][0])
        self.model = tk.StringVar()
        self.ui = SimpleUI(self)
        self.pages, self.nav = {}, {}
        self._build()
        import os
        self.show(os.environ.get("STEAMWORKERS_PAGE") if os.environ.get("STEAMWORKERS_PAGE") in self.pages else "start")
        self.root.after(100, self._pump)
        self.refresh()
        self.root.after(30000, self._tick)

    # ---------- каркас: боковая панель и содержимое ----------
    def _build(self):
        side = ttk.Frame(self.root, style="Side.TFrame", width=240)
        side.pack(side="left", fill="y")
        side.pack_propagate(False)
        ttk.Label(side, text="Steam Workers", style="Side.TLabel", font=("TkDefaultFont", 16, "bold")).pack(anchor="w", padx=20, pady=(22, 0))
        ttk.Label(side, text="бесплатные нейросети\nбез лишней техники", style="SideMuted.TLabel", justify="left").pack(anchor="w", padx=20, pady=(2, 18))
        for key, label in PAGES:
            b = ttk.Button(side, text=label, style="Nav.TButton", command=lambda k=key: self.show(k))
            b.pack(fill="x")
            self.nav[key] = b
        self.ui.side_status = tk.Label(side, text="…", bg=PAL["side"], fg=PAL["muted"], anchor="w", font=("TkDefaultFont", 11))
        self.ui.side_status.pack(side="bottom", fill="x", padx=20, pady=18)
        main = ttk.Frame(self.root)
        main.pack(side="left", fill="both", expand=True)
        self.host = ttk.Frame(main, padding=(28, 24, 28, 18))
        self.host.pack(fill="both", expand=True)
        builders = {"start": self.ui.build_start, "docs": self.ui.build_docs, "code": self.ui.build_code, "status": self.ui.build_status, "adv": self._build_advanced}
        for key, _label in PAGES:
            f = ttk.Frame(self.host)
            builders[key](f)
            self.pages[key] = f

    def show(self, key):
        for k, f in self.pages.items():
            f.pack_forget()
        self.pages[key].pack(fill="both", expand=True)
        for k, b in self.nav.items():
            b.configure(style="NavSel.TButton" if k == key else "Nav.TButton")

    # ---------- страница «Для опытных» ----------
    def _build_advanced(self, f):
        ttk.Label(f, text=T.ADVANCED_TAB, font=("TkDefaultFont", 18, "bold")).pack(anchor="w")
        ttk.Label(f, text="Ключ, двигатели, воркеры и журнал со всеми подробностями.", style="Muted.TLabel").pack(anchor="w", pady=(2, 10))
        cols = ttk.Frame(f); cols.pack(fill="both", expand=True)
        cols.columnconfigure(0, weight=1, uniform="a"); cols.columnconfigure(1, weight=1, uniform="a"); cols.rowconfigure(0, weight=1)
        left, right = card(cols, padding=14), card(cols, padding=14)
        left.grid(row=0, column=0, sticky="nsew", padx=(0, 10)); right.grid(row=0, column=1, sticky="nsew")

        def head(p, t):
            ttk.Label(p, text=t, style="CardH.TLabel").pack(anchor="w", pady=(8, 4))

        head(left, "Ключ OpenRouter")
        row = ttk.Frame(left, style="Card.TFrame"); row.pack(fill="x")
        self.key = ttk.Entry(row, show="•"); self.key.pack(side="left", fill="x", expand=True, ipady=3)
        ttk.Button(row, text="Сохранить", command=self.save_key).pack(side="left", padx=(8, 0))
        head(left, "Состояние")
        self.state_lbl = ttk.Label(left, text="…", style="Card.TLabel", justify="left", wraplength=380)
        self.state_lbl.pack(anchor="w")
        head(left, "Запуск")
        ttk.Combobox(left, textvariable=self.engine, values=[e[0] for e in ENGINES], state="readonly").pack(fill="x", pady=3, ipady=2)
        r2 = ttk.Frame(left, style="Card.TFrame"); r2.pack(fill="x", pady=3)
        self.model_box = ttk.Combobox(r2, textvariable=self.model, values=[]); self.model_box.pack(side="left", fill="x", expand=True, ipady=2)
        ttk.Button(r2, text="Список моделей", command=self.load_models).pack(side="left", padx=(8, 0))
        ttk.Checkbutton(left, text="Понимаю: только публичное, запросы уходят наружу", variable=self.ack, style="Card.TCheckbutton").pack(anchor="w", pady=4)
        ttk.Button(left, text="Запустить", style="Accent.TButton", command=self.launch).pack(anchor="w", pady=4)

        head(right, "Воркеры")
        r3 = ttk.Frame(right, style="Card.TFrame"); r3.pack(fill="x")
        self.wlist = tk.Listbox(r3, height=6, exportselection=False); style_text(self.wlist); self.wlist.pack(side="left", fill="both", expand=True)
        col = ttk.Frame(r3, style="Card.TFrame"); col.pack(side="left", padx=(8, 0))
        for text, cmd in (("Создать…", self.create_worker), ("Спросить…", self.ask_worker), ("Папка материалов", self.open_materials),
                          ("Подключить заново…", self.reconnect), ("Удалить", self.delete_worker)):
            ttk.Button(col, text=text, command=cmd).pack(fill="x", pady=1)
        head(right, "Журнал")
        self.log_box = scrolledtext.ScrolledText(right, height=12, state="disabled", wrap="word"); style_text(self.log_box)
        self.log_box.pack(fill="both", expand=True)

    def log(self, text):
        self.log_box.configure(state="normal")
        self.log_box.insert("end", text + "\n")
        self.log_box.see("end")
        self.log_box.configure(state="disabled")

    # ---------- фоновые задачи (сеть не блокирует окно) ----------
    def bg(self, fn, done=None, err=None):
        def work():
            try:
                self.q.put(("ok", fn(), done))
            except Exception as e:
                self.q.put(("err", web.friendly(e), err))
        threading.Thread(target=work, daemon=True).start()

    def _pump(self):
        try:
            while True:
                kind, val, done = self.q.get_nowait()
                if kind == "err":
                    if done:
                        done(val)
                    else:
                        self.log("Ошибка: " + str(val))
                elif done:
                    done(val)
        except queue.Empty:
            pass
        self.root.after(100, self._pump)

    def _tick(self):
        self.refresh()
        self.root.after(30000, self._tick)

    def refresh(self):
        self.bg(web.status, self.apply_status)

    def apply_status(self, s):
        self.status = s
        self.state_lbl.configure(text=format_status(s))
        self.wlist.delete(0, "end")
        for w in s.get("workers", []):
            self.wlist.insert("end", "%s · материалов: %d · %s" % (w["name"], w["files"], ", ".join(w["targets"]) or "не подключён"))
        self.ui.update_status(s)

    def selected(self):
        i = self.wlist.curselection()
        if not i:
            messagebox.showinfo("Воркеры", "Сначала выбери воркера в списке.")
            return None
        return self.status["workers"][i[0]]["name"]

    # ---------- действия страницы «Для опытных» ----------
    def save_key(self):
        k = self.key.get()
        self.key.delete(0, "end")
        self.bg(lambda: web.save_key(k), lambda r: (self.log(r["note"]), self.refresh()))

    def load_models(self):
        kind = "lms" if dict(ENGINES)[self.engine.get()].endswith("-lms") else "or"

        def done(r):
            self.model_box.configure(values=r["models"])
            self.model.set(r["models"][0])
            self.log("Моделей в списке: %d" % len(r["models"]))
        self.bg(lambda: {"models": web.models(kind)}, done)

    def launch(self):
        kind, model = dict(ENGINES)[self.engine.get()], self.model.get().strip()
        if not model:
            messagebox.showinfo("Запуск", "Сначала загрузи список моделей и выбери модель.")
            return
        ack = self.ack.get()
        self.bg(lambda: A.launch(kind, model, ack), lambda note: (self.log(note), self.refresh()))

    def _dialog(self, title, geometry):
        d = tk.Toplevel(self.root); d.title(title); d.transient(self.root); d.geometry(geometry); d.configure(background=PAL["bg"])
        f = ttk.Frame(d, padding=14); f.pack(fill="both", expand=True)
        return d, f

    def create_worker(self):
        d, f = self._dialog("Новый воркер", "480x420")
        ttk.Label(f, text="Имя (латиница строчными, цифры, дефис):").pack(anchor="w")
        name = ttk.Entry(f); name.pack(fill="x", pady=(0, 8), ipady=3)
        ttk.Label(f, text="Роль:").pack(anchor="w")
        role = ttk.Combobox(f, values=list(WK.ROLES) + ["Своя роль…"], state="readonly"); role.current(0); role.pack(fill="x", pady=(0, 4))
        own = scrolledtext.ScrolledText(f, height=3); style_text(own); own.pack(fill="x", pady=(0, 8))
        ttk.Label(f, text="Подключить к:").pack(anchor="w")
        vars_ = {}
        for t, label in WK.TARGETS.items():
            vars_[t] = tk.BooleanVar(value=(t != "antigravity"))
            ttk.Checkbutton(f, text=label, variable=vars_[t]).pack(anchor="w")

        def ok():
            body = {"name": name.get(), "role_key": None if role.get() == "Своя роль…" else role.get(), "role_text": own.get("1.0", "end").strip(),
                    "targets": [t for t, v in vars_.items() if v.get()]}
            d.destroy()
            self.bg(lambda: web.worker_create(body), lambda r: (self.log(r["note"]), self.refresh()))
        ttk.Button(f, text="Создать", style="Accent.TButton", command=ok).pack(anchor="e", pady=8)

    def ask_worker(self):
        n = self.selected()
        if not n:
            return
        d, f = self._dialog("Вопрос воркеру «%s»" % n, "640x500")
        ttk.Label(f, text="Вопрос (только публичное):").pack(anchor="w")
        q = scrolledtext.ScrolledText(f, height=4, wrap="word"); style_text(q); q.pack(fill="x", pady=(0, 6))
        cross = tk.BooleanVar(); ttk.Checkbutton(f, text="проверить второй моделью", variable=cross).pack(anchor="w")
        out = scrolledtext.ScrolledText(f, height=12, wrap="word"); style_text(out); out.pack(fill="both", expand=True, pady=6)

        def go():
            text = q.get("1.0", "end").strip()
            if not text:
                return
            out.delete("1.0", "end"); out.insert("end", "Воркер думает…")

            def done(r):
                out.delete("1.0", "end"); out.insert("end", r["report"])
                self.log("Справка воркера готова: " + r["path"])
            self.bg(lambda: web.worker_ask({"name": n, "question": text, "cross": cross.get()}), done)
        ttk.Button(f, text="Спросить", style="Accent.TButton", command=go).pack(anchor="e")

    def open_materials(self):
        n = self.selected()
        if n:
            self.bg(lambda: web.ROUTES["worker_open"]({"name": n}), None)

    def reconnect(self):
        n = self.selected()
        if not n:
            return
        cur = set(WK.load(n).get("targets", []))
        d, f = self._dialog("Подключение «%s»" % n, "360x240")
        vars_ = {}
        for t, label in WK.TARGETS.items():
            vars_[t] = tk.BooleanVar(value=(t in cur))
            ttk.Checkbutton(f, text=label, variable=vars_[t]).pack(anchor="w")

        def ok():
            targets = [t for t, v in vars_.items() if v.get()]
            d.destroy()
            self.bg(lambda: web.ROUTES["worker_connect"]({"name": n, "targets": targets}), lambda r: (self.log(r["note"]), self.refresh()))
        ttk.Button(f, text="Применить", style="Accent.TButton", command=ok).pack(anchor="e", pady=8)

    def delete_worker(self):
        n = self.selected()
        if n and messagebox.askyesno("Удалить", "Удалить воркера «%s» и убрать его из IDE? Папка материалов останется, если в ней есть файлы." % n):
            self.bg(lambda: web.ROUTES["worker_delete"]({"name": n}), lambda r: (self.log(r["note"]), self.refresh()))


def main():
    App().root.mainloop()
