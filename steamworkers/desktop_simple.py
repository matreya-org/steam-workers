"""Страницы простого режима для новичков (боковая панель слева, содержимое справа): Начало, Документы, Код, Состояние."""
import tkinter as tk
from tkinter import messagebox, scrolledtext, ttk

from . import osutil, simple_logic as S, texts as T
from . import workers as WK
from .theme import PAL, card, style_text

MARK = {"ok": "✔  ", "bad": "✖  ", "warn": "⚠  "}
COL = {"ok": PAL["good"], "bad": PAL["bad"], "warn": PAL["warn"]}


class SimpleUI:
    """Хранит обработчики и состояние простого режима; страницы строятся в переданные рамки."""

    def __init__(self, app):
        self.app = app
        self.settings = S.load_settings()
        self.autostart_done = False
        self.status_box = None
        self.side_status = None

    # ---------- вспомогательное ----------
    def title(self, parent, text, sub=None):
        ttk.Label(parent, text=text, font=("TkDefaultFont", 18, "bold")).pack(anchor="w")
        if sub:
            ttk.Label(parent, text=sub, style="Muted.TLabel", wraplength=900, justify="left").pack(anchor="w", pady=(2, 10))

    def para(self, parent, text, muted=False, wrap=420):
        ttk.Label(parent, text=text, style="CardMuted.TLabel" if muted else "Card.TLabel", wraplength=wrap, justify="left").pack(anchor="w", pady=3)

    def two_cols(self, parent):
        wrap = ttk.Frame(parent); wrap.pack(fill="both", expand=True)
        wrap.columnconfigure(0, weight=3, uniform="c"); wrap.columnconfigure(1, weight=2, uniform="c"); wrap.rowconfigure(0, weight=1)
        left = card(wrap); left.grid(row=0, column=0, sticky="nsew", padx=(0, 10))
        right = card(wrap); right.grid(row=0, column=1, sticky="nsew")
        return left, right

    def err(self, msg):
        messagebox.showwarning("Не получилось", T.plain_error(msg))

    # ---------- страница «Начало» ----------
    def build_start(self, parent):
        self.title(parent, T.INTRO_TITLE, T.INTRO)
        left, right = self.two_cols(parent)
        ttk.Label(left, text=T.STEP1_TITLE, style="CardH.TLabel").pack(anchor="w", pady=(0, 6))
        self.para(left, T.STEP1_WHY)
        for i, step in enumerate(T.STEP1_HOW, 1):
            self.para(left, "%d.  %s" % (i, step))
        ttk.Label(right, text="Вставьте ключ", style="CardH.TLabel").pack(anchor="w", pady=(0, 6))
        ttk.Button(right, text=T.BTN_OPEN_SITE, command=lambda: osutil.open_url("https://openrouter.ai/settings/keys")).pack(anchor="w", pady=4)
        self.key = ttk.Entry(right, show="•")
        self.key.pack(fill="x", pady=(10, 6), ipady=4)
        ttk.Button(right, text=T.BTN_SAVE_KEY, style="Accent.TButton", command=self.save_key).pack(anchor="w")
        self.para(right, T.KEY_FIELD_HINT + ". Ключ хранится в защищённом хранилище вашего компьютера.", muted=True, wrap=300)

    def save_key(self):
        k, problem = S.clean_key(self.key.get())
        if problem:
            messagebox.showinfo("Ключ", problem)
            return
        self.key.delete(0, "end")

        def saved(_):
            def shown(s):
                lim = s.get("key_limit")
                good = lim is not None and lim <= s.get("max_limit", 0.5)
                messagebox.showinfo("Ключ", T.KEY_OK if good else T.KEY_NO_LIMIT)
            self.app.bg(self.app.web.status, lambda s: (self.app.apply_status(s), shown(s)))
        self.app.bg(lambda: self.app.web.save_key(k), saved, self.err)

    # ---------- страница «Документы» ----------
    def build_docs(self, parent):
        self.title(parent, T.CARD_DOCS_TITLE, T.CARD_DOCS_TEXT)
        left, right = self.two_cols(parent)
        ttk.Label(left, text="Что делать", style="CardH.TLabel").pack(anchor="w", pady=(0, 6))
        self.para(left, "1.  Нажмите «%s»: откроется папка помощника." % T.BTN_DOCS_CREATE)
        self.para(left, "2.  Положите в неё текстовые файлы (.txt или .md). Word и PDF сохраните как «Обычный текст».")
        self.para(left, "3.  Нажмите «%s» и напишите вопрос." % T.BTN_DOCS_ASK)
        self.para(left, "Кладите только то, что не секрет: паролей, личных данных и чужих документов тут быть не должно.", muted=True)
        ttk.Button(right, text=T.BTN_DOCS_CREATE, command=self.create_helper).pack(fill="x", pady=4)
        ttk.Button(right, text=T.BTN_DOCS_ASK, style="Accent.TButton", command=self.ask_helper).pack(fill="x", pady=4)
        self.para(right, T.ASK_HOWTO_READ, muted=True, wrap=300)

    def create_helper(self):
        def made(_):
            osutil.open_path(WK.materials_dir(S.DEFAULT_HELPER))
            messagebox.showinfo("Помощник", T.DOCS_FOLDER_HELP)
            self.app.refresh()
        self.app.bg(S.ensure_helper, made, self.err)

    def ask_helper(self):
        if S.DEFAULT_HELPER not in WK.list_workers():
            messagebox.showinfo("Помощник", "Сначала нажмите «%s»." % T.BTN_DOCS_CREATE)
            return
        if S.helper_files() == 0:
            messagebox.showinfo("Помощник", T.DOCS_NO_FILES)
            return
        d = tk.Toplevel(self.app.root); d.title(T.ASK_TITLE); d.transient(self.app.root); d.geometry("700x560"); d.configure(background=PAL["bg"])
        f = ttk.Frame(d, padding=14); f.pack(fill="both", expand=True)
        ttk.Label(f, text=T.ASK_HINT).pack(anchor="w")
        q = scrolledtext.ScrolledText(f, height=4, wrap="word"); style_text(q); q.pack(fill="x", pady=(4, 8))
        ttk.Label(f, text=T.ASK_HOWTO_READ, style="Muted.TLabel", wraplength=660, justify="left").pack(anchor="w")
        out = scrolledtext.ScrolledText(f, height=14, wrap="word"); style_text(out); out.pack(fill="both", expand=True, pady=8)

        def go():
            text = q.get("1.0", "end").strip()
            if not text:
                return
            out.delete("1.0", "end"); out.insert("end", T.ASK_WAIT)

            def done(r):
                out.delete("1.0", "end"); out.insert("end", S.render_report(r["report"]))

            def fail(m):
                out.delete("1.0", "end"); out.insert("end", T.plain_error(m))
            self.app.bg(lambda: self.app.web.worker_ask({"name": S.DEFAULT_HELPER, "question": text}), done, fail)
        ttk.Button(f, text=T.ASK_BTN, style="Accent.TButton", command=go).pack(anchor="e")

    # ---------- страница «Код» и автозапуск ----------
    def build_code(self, parent):
        self.title(parent, T.CARD_IDE_TITLE, T.CARD_IDE_TEXT)
        left, right = self.two_cols(parent)
        ttk.Label(left, text="Какую программу открыть", style="CardH.TLabel").pack(anchor="w", pady=(0, 6))
        self.ide = tk.StringVar(value=T.IDE_CHOICES[0][0])
        ttk.Combobox(left, textvariable=self.ide, values=[c[0] for c in T.IDE_CHOICES], state="readonly").pack(fill="x", pady=6, ipady=3)
        ttk.Button(left, text=T.BTN_IDE_LAUNCH, style="Accent.TButton", command=self.launch_ide).pack(anchor="w", pady=8)
        self.auto = tk.BooleanVar(value=self.settings.get("autostart_ide", False))
        ttk.Checkbutton(left, text=T.AUTOSTART, variable=self.auto, style="Card.TCheckbutton", command=self.toggle_autostart).pack(anchor="w", pady=(10, 0))
        ttk.Label(right, text="Что важно знать", style="CardH.TLabel").pack(anchor="w", pady=(0, 6))
        self.para(right, T.PRIVACY_CONFIRM, wrap=300)
        self.para(right, "Модель выбирается сама: берётся первая доступная бесплатная. Нужен ключ с пределом трат (шаг 1).", muted=True, wrap=300)

    def ide_choice(self):
        return dict(T.IDE_CHOICES)[self.ide.get()]

    def confirm_privacy(self):
        if self.settings.get("consent_public"):
            return True
        if messagebox.askokcancel("Важно", T.PRIVACY_CONFIRM):
            self.settings["consent_public"] = True
            S.save_settings(self.settings)
            return True
        return False

    def launch_ide(self, auto=False):
        choice = self.ide_choice()
        if not self.confirm_privacy():
            return
        if choice == "opencode" and not S.ide_installed(choice):
            if messagebox.askyesno("Не найдено", T.IDE_NOT_INSTALLED):
                osutil.open_url("https://opencode.ai")
            return
        self.settings["ide"] = choice
        S.save_settings(self.settings)
        self.app.bg(lambda: S.launch_ide(choice), lambda note: (None if auto else messagebox.showinfo("Готово", note)), self.err)

    def toggle_autostart(self):
        self.settings["autostart_ide"] = bool(self.auto.get())
        S.save_settings(self.settings)

    def maybe_autostart(self, s):
        """Автозапуск программы для кода один раз за запуск: только если ключ с пределом трат в порядке и согласие уже дано."""
        if self.autostart_done or not self.settings.get("autostart_ide") or not self.settings.get("consent_public"):
            return
        lim = s.get("key_limit")
        if not (s.get("key") and lim is not None and lim <= s.get("max_limit", 0.5)) or s.get("halt"):
            return
        self.autostart_done = True
        for label, kind in T.IDE_CHOICES:
            if kind == self.settings.get("ide", "opencode"):
                self.ide.set(label)
        self.launch_ide(auto=True)

    # ---------- страница «Состояние» ----------
    def build_status(self, parent):
        self.title(parent, T.STATUS_TITLE)
        left, right = self.two_cols(parent)
        self.status_box = ttk.Frame(left, style="Card.TFrame"); self.status_box.pack(fill="x")
        ttk.Label(right, text=T.GLOSSARY_TITLE, style="CardH.TLabel").pack(anchor="w", pady=(0, 6))
        for term, text in T.GLOSSARY:
            self.para(right, "%s: %s" % (term, text), muted=True, wrap=300)

    def update_status(self, s):
        lines = S.status_lines(s)
        if self.status_box is not None:
            for w in self.status_box.winfo_children():
                w.destroy()
            for kind, text in lines:
                tk.Label(self.status_box, text=MARK[kind] + text, fg=COL[kind], bg=PAL["card"], wraplength=420, justify="left", anchor="w",
                         font=("TkDefaultFont", 12)).pack(anchor="w", pady=4, fill="x")
        if self.side_status is not None:
            worst = "bad" if any(k == "bad" for k, _ in lines) else ("warn" if any(k == "warn" for k, _ in lines) else "ok")
            self.side_status.configure(text=MARK[worst] + {"ok": "Всё в порядке", "warn": "Есть что сделать", "bad": "Нужно действие"}[worst], fg=COL[worst])
        self.maybe_autostart(s)
