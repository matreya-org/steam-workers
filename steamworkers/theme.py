"""Тёмная тема окна в духе LM Studio: боковая панель, карточки. Одинакова на macOS, Windows и Linux (тема clam, цвета заданы здесь)."""
from tkinter import ttk

PAL = dict(bg="#16171a", side="#1c1d21", card="#232529", fg="#e8e8ea", muted="#b4b9c0", accent="#3b82f6", accent_h="#5b9bff",
           good="#3fb950", bad="#f85149", warn="#d29922", line="#33363c", hover="#2e3137", sel="#2b2e35")


def card(parent, **kw):
    return ttk.Frame(parent, style="Card.TFrame", padding=kw.pop("padding", 18), **kw)


def style_text(w):
    """Цвета для обычных (не ttk) текстовых полей и списков. Параметры, которых у виджета нет (например, курсор у списка), пропускаются."""
    opts = dict(background=PAL["card"], foreground=PAL["fg"], insertbackground=PAL["fg"], selectbackground=PAL["accent"], relief="flat",
                highlightthickness=1, highlightbackground=PAL["line"], highlightcolor=PAL["accent"], borderwidth=0)
    for k, v in opts.items():
        try:
            w.configure(**{k: v})
        except Exception:
            pass


def apply(root):
    st = ttk.Style(root)
    st.theme_use("clam")
    root.configure(background=PAL["bg"])
    root.option_add("*TCombobox*Listbox.background", PAL["card"])
    root.option_add("*TCombobox*Listbox.foreground", PAL["fg"])
    root.option_add("*TCombobox*Listbox.selectBackground", PAL["accent"])
    st.configure(".", background=PAL["bg"], foreground=PAL["fg"], fieldbackground=PAL["card"], bordercolor=PAL["line"], lightcolor=PAL["card"],
                 darkcolor=PAL["card"], troughcolor=PAL["card"], focuscolor=PAL["accent"], insertcolor=PAL["fg"])
    st.configure("TLabel", background=PAL["bg"], foreground=PAL["fg"])
    st.configure("Muted.TLabel", background=PAL["bg"], foreground=PAL["muted"])
    st.configure("Card.TFrame", background=PAL["card"])
    st.configure("Card.TLabel", background=PAL["card"], foreground=PAL["fg"], font=("TkDefaultFont", 12))
    st.configure("CardMuted.TLabel", background=PAL["card"], foreground=PAL["muted"], font=("TkDefaultFont", 11))
    st.configure("CardH.TLabel", background=PAL["card"], foreground=PAL["fg"], font=("TkDefaultFont", 14, "bold"))
    st.configure("Side.TFrame", background=PAL["side"])
    st.configure("Side.TLabel", background=PAL["side"], foreground=PAL["fg"])
    st.configure("SideMuted.TLabel", background=PAL["side"], foreground=PAL["muted"])
    st.configure("TButton", background="#343842", foreground=PAL["fg"], padding=(14, 8), borderwidth=1, relief="flat", bordercolor=PAL["line"])
    st.map("TButton", background=[("active", "#444955")])
    st.configure("Accent.TButton", background=PAL["accent"], foreground="white", bordercolor=PAL["accent"])
    st.map("Accent.TButton", background=[("active", PAL["accent_h"])])
    st.configure("Nav.TButton", background=PAL["side"], foreground=PAL["muted"], anchor="w", padding=(18, 11), borderwidth=0, font=("TkDefaultFont", 12))
    st.map("Nav.TButton", background=[("active", PAL["hover"])], foreground=[("active", PAL["fg"])])
    st.configure("NavSel.TButton", background=PAL["sel"], foreground="white", anchor="w", padding=(18, 11), borderwidth=0, font=("TkDefaultFont", 12, "bold"))
    st.map("NavSel.TButton", background=[("active", PAL["sel"])])
    st.configure("TEntry", fieldbackground=PAL["card"], foreground=PAL["fg"], insertcolor=PAL["fg"], bordercolor=PAL["line"])
    st.configure("TCombobox", fieldbackground=PAL["card"], foreground=PAL["fg"], arrowcolor=PAL["muted"], background=PAL["card"], bordercolor=PAL["line"])
    st.map("TCombobox", fieldbackground=[("readonly", PAL["card"])], foreground=[("readonly", PAL["fg"])])
    st.configure("TCheckbutton", background=PAL["bg"], foreground=PAL["fg"])
    st.configure("Card.TCheckbutton", background=PAL["card"], foreground=PAL["fg"], font=("TkDefaultFont", 12))
    st.map("Card.TCheckbutton", background=[("active", PAL["card"])])
    st.configure("Vertical.TScrollbar", background=PAL["card"], troughcolor=PAL["bg"], bordercolor=PAL["bg"], arrowcolor=PAL["muted"])
