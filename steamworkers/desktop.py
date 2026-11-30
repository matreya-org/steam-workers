"""Простое десктопное окно (tkinter): ключ, состояние, двигатели, воркеры. Те же функции и охраны, что у веб-страницы (web.ROUTES)."""
import queue
import threading
import tkinter as tk
from tkinter import messagebox, scrolledtext, ttk

from . import agents as A
from . import engine as E
from . import web
from .desktop_text import format_status
from . import workers as WK

ENGINES = [("OpenCode Desktop · бесплатные модели OpenRouter", "opencode"), ("Claude Code + EGM · бесплатные модели OpenRouter (в Терминале)", "claude"),
           ("OpenCode Desktop · локальная LM Studio", "opencode-lms"), ("Claude Code + EGM · локальная LM Studio (в Терминале)", "claude-lms")]


class App:
    def __init__(self):
        self.root = tk.Tk()
        self.root.title("Steam Workers")
        self.root.geometry("780x740")
        self.root.minsize(640, 600)
        self.q = queue.Queue()
        self.status = {}
        self.ack = tk.BooleanVar(value=False)
        self.engine = tk.StringVar(value=ENGINES[0][0])
        self.model = tk.StringVar()
        self._build()
        self.root.after(100, self._pump)
        self.refresh()
        self.root.after(30000, self._tick)

    # ---------- интерфейс ----------
    def _build(self):
        pad = {"padx": 10, "pady": 4}
        f = ttk.Frame(self.root, padding=10)
        f.pack(fill="both", expand=True)
        ttk.Label(f, text="Ключ OpenRouter", font=("TkDefaultFont", 12, "bold")).pack(anchor="w", **pad)
        row = ttk.Frame(f); row.pack(fill="x", **pad)
        self.key = ttk.Entry(row, show="•")
        self.key.pack(side="left", fill="x", expand=True)
        ttk.Button(row, text="Сохранить ключ", command=self.save_key).pack(side="left", padx=(8, 0))
        ttk.Label(f, text="Создай ключ на openrouter.ai/settings/keys с лимитом расходов не больше $0.5. Он хранится в системном хранилище.",
                  foreground="gray", wraplength=720, justify="left").pack(anchor="w", padx=10)

        ttk.Label(f, text="Состояние", font=("TkDefaultFont", 12, "bold")).pack(anchor="w", padx=10, pady=(12, 2))
        self.state_lbl = ttk.Label(f, text="…", justify="left", wraplength=720)
        self.state_lbl.pack(anchor="w", padx=10)

        ttk.Label(f, text="Запуск", font=("TkDefaultFont", 12, "bold")).pack(anchor="w", padx=10, pady=(12, 2))
        r1 = ttk.Frame(f); r1.pack(fill="x", **pad)
        ttk.Combobox(r1, textvariable=self.engine, values=[e[0] for e in ENGINES], state="readonly").pack(side="left", fill="x", expand=True)
        r2 = ttk.Frame(f); r2.pack(fill="x", **pad)
        self.model_box = ttk.Combobox(r2, textvariable=self.model, values=[])
        self.model_box.pack(side="left", fill="x", expand=True)
        ttk.Button(r2, text="Загрузить список моделей", command=self.load_models).pack(side="left", padx=(8, 0))
        ttk.Checkbutton(f, text="Понимаю: через OpenRouter запросы уходят бесплатным провайдерам, только публичное", variable=self.ack).pack(anchor="w", padx=10)
        ttk.Button(f, text="Запустить", command=self.launch).pack(anchor="w", padx=10, pady=4)

        ttk.Label(f, text="Воркеры", font=("TkDefaultFont", 12, "bold")).pack(anchor="w", padx=10, pady=(12, 2))
        r3 = ttk.Frame(f); r3.pack(fill="both", **pad)
        self.wlist = tk.Listbox(r3, height=5, exportselection=False)
        self.wlist.pack(side="left", fill="both", expand=True)
        col = ttk.Frame(r3); col.pack(side="left", padx=(8, 0))
        for text, cmd in (("Создать…", self.create_worker), ("Спросить…", self.ask_worker), ("Папка материалов", self.open_materials),
                          ("Подключить заново…", self.reconnect), ("Удалить", self.delete_worker)):
            ttk.Button(col, text=text, command=cmd).pack(fill="x", pady=1)

        ttk.Label(f, text="Журнал", font=("TkDefaultFont", 12, "bold")).pack(anchor="w", padx=10, pady=(12, 2))
        self.log_box = scrolledtext.ScrolledText(f, height=8, state="disabled", wrap="word", borderwidth=1, relief="solid")
        self.log_box.pack(fill="both", expand=True, **pad)
        ttk.Button(f, text="Выйти", command=self.root.destroy).pack(anchor="e", padx=10, pady=4)

    def log(self, text):
        self.log_box.configure(state="normal")
        self.log_box.insert("end", text + "\n")
        self.log_box.see("end")
        self.log_box.configure(state="disabled")

    # ---------- фоновые задачи (сеть не блокирует окно) ----------
    def bg(self, fn, done=None):
        def work():
            try:
                self.q.put(("ok", fn(), done))
            except Exception as e:
                self.q.put(("err", web.friendly(e), None))
        threading.Thread(target=work, daemon=True).start()

    def _pump(self):
        try:
            while True:
                kind, val, done = self.q.get_nowait()
                if kind == "err":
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
        def done(s):
            self.status = s
            self.state_lbl.configure(text=format_status(s))
            self.wlist.delete(0, "end")
            for w in s.get("workers", []):
                self.wlist.insert("end", "%s · материалов: %d · %s" % (w["name"], w["files"], ", ".join(w["targets"]) or "не подключён"))
        self.bg(web.status, done)

    def selected(self):
        i = self.wlist.curselection()
        if not i:
            messagebox.showinfo("Воркеры", "Сначала выбери воркера в списке.")
            return None
        return self.status["workers"][i[0]]["name"]

    # ---------- действия ----------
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

    def create_worker(self):
        d = tk.Toplevel(self.root); d.title("Новый воркер"); d.transient(self.root); d.geometry("460x360")
        f = ttk.Frame(d, padding=12); f.pack(fill="both", expand=True)
        ttk.Label(f, text="Имя (латиница строчными, цифры, дефис):").pack(anchor="w")
        name = ttk.Entry(f); name.pack(fill="x", pady=(0, 8))
        ttk.Label(f, text="Роль:").pack(anchor="w")
        role = ttk.Combobox(f, values=list(WK.ROLES) + ["Своя роль…"], state="readonly"); role.current(0); role.pack(fill="x", pady=(0, 4))
        own = scrolledtext.ScrolledText(f, height=3); own.pack(fill="x", pady=(0, 8))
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
        ttk.Button(f, text="Создать", command=ok).pack(anchor="e", pady=8)

    def ask_worker(self):
        n = self.selected()
        if not n:
            return
        d = tk.Toplevel(self.root); d.title("Вопрос воркеру «%s»" % n); d.transient(self.root); d.geometry("560x420")
        f = ttk.Frame(d, padding=12); f.pack(fill="both", expand=True)
        ttk.Label(f, text="Вопрос (только публичное):").pack(anchor="w")
        q = scrolledtext.ScrolledText(f, height=4); q.pack(fill="x", pady=(0, 6))
        cross = tk.BooleanVar(); ttk.Checkbutton(f, text="проверить второй моделью", variable=cross).pack(anchor="w")
        out = scrolledtext.ScrolledText(f, height=12, wrap="word"); out.pack(fill="both", expand=True, pady=6)

        def go():
            text = q.get("1.0", "end").strip()
            if not text:
                return
            out.delete("1.0", "end"); out.insert("end", "Воркер думает…")
            def done(r):
                out.delete("1.0", "end"); out.insert("end", r["report"])
                self.log("Справка воркера готова: " + r["path"])
            self.bg(lambda: web.worker_ask({"name": n, "question": text, "cross": cross.get()}), done)
        ttk.Button(f, text="Спросить", command=go).pack(anchor="e")

    def open_materials(self):
        n = self.selected()
        if n:
            self.bg(lambda: web.ROUTES["worker_open"]({"name": n}), None)

    def reconnect(self):
        n = self.selected()
        if not n:
            return
        cur = set(WK.load(n).get("targets", []))
        d = tk.Toplevel(self.root); d.title("Подключение «%s»" % n); d.transient(self.root)
        f = ttk.Frame(d, padding=12); f.pack()
        vars_ = {}
        for t, label in WK.TARGETS.items():
            vars_[t] = tk.BooleanVar(value=(t in cur))
            ttk.Checkbutton(f, text=label, variable=vars_[t]).pack(anchor="w")

        def ok():
            targets = [t for t, v in vars_.items() if v.get()]
            d.destroy()
            self.bg(lambda: web.ROUTES["worker_connect"]({"name": n, "targets": targets}), lambda r: (self.log(r["note"]), self.refresh()))
        ttk.Button(f, text="Применить", command=ok).pack(anchor="e", pady=8)

    def delete_worker(self):
        n = self.selected()
        if n and messagebox.askyesno("Удалить", "Удалить воркера «%s» и убрать его из IDE? Папка материалов останется, если в ней есть файлы." % n):
            self.bg(lambda: web.ROUTES["worker_delete"]({"name": n}), lambda r: (self.log(r["note"]), self.refresh()))


def main():
    App().root.mainloop()
