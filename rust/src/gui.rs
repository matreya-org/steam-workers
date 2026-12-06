//! Окно для новичков: слева разделы, справа содержимое. Автоматический выбор модели, вход через OpenRouter, запуск программы для кода одной кнопкой.
use crate::gitconnect::{self, Host};
use crate::uistate::{self, Mark, Setup};
use crate::space::{self, ACCENT, ACCENT_HOVER, BAD, GOOD, WARN};
use crate::{keystore, launch, oauth, openrouter, paths, texts};
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone)]
struct Shared {
    key_present: bool,
    limit_ok: Option<bool>,
    halted: bool,
    free_remaining: Option<u64>,
    busy: String,      // чем занята программа сейчас (пусто = ничем)
    note: String,      // последнее сообщение для пользователя
    note_is_error: bool,
    launching: bool,
    signin_url: String,
    checking: bool,                          // идёт проверка ключа
    git: Option<GitSignIn>,                  // идущий вход в GitHub или GitLab
    git_result: Option<(Host, String, bool)>, // чем закончился последний: текст и «это ошибка»
}

/// Вход по коду: код и страница хранятся отдельно, чтобы показать их крупно и дать скопировать.
#[derive(Clone)]
struct GitSignIn {
    host: Host,
    code: String,
    url: String,
}

impl Shared {
    fn setup(&self) -> Setup {
        uistate::setup(self.key_present, self.checking, self.limit_ok, self.halted)
    }
}

/// Главное действие страницы: единственная залитая кнопка.
pub(crate) fn primary_button(ui: &mut egui::Ui, enabled: bool, text: &str) -> egui::Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (state, fill) in [(&mut w.inactive, ACCENT), (&mut w.hovered, ACCENT_HOVER), (&mut w.active, ACCENT)] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.fg_stroke.color = egui::Color32::WHITE;
        }
        ui.add_enabled(enabled, egui::Button::new(text).min_size(egui::vec2(220.0, 40.0)))
    })
    .inner
}

/// Галочка, крестик или точка. Рисуются сами: в шрифтах окна таких знаков нет (вместо них квадраты).
fn mark_ui(ui: &mut egui::Ui, mark: Mark) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 18.0), egui::Sense::hover());
    let c = rect.center();
    let p = |x: f32, y: f32| egui::pos2(c.x + x, c.y + y);
    let painter = ui.painter();
    match mark {
        Mark::Ok => {
            let pen = egui::Stroke::new(2.5, GOOD);
            painter.line_segment([p(-6.0, 0.0), p(-2.0, 4.0)], pen);
            painter.line_segment([p(-2.0, 4.0), p(6.0, -5.0)], pen);
        }
        Mark::Bad => {
            let pen = egui::Stroke::new(2.5, BAD);
            painter.line_segment([p(-5.0, -5.0), p(5.0, 5.0)], pen);
            painter.line_segment([p(-5.0, 5.0), p(5.0, -5.0)], pen);
        }
        Mark::Unknown => {
            painter.circle_filled(c, 3.0, WARN);
        }
    }
}

pub(crate) fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).heading().strong());
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Start,
    Code,
    Facts,
    Status,
    Expert,
}

#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
struct Settings {
    #[serde(default)]
    autostart: bool,
    #[serde(default)]
    privacy_accepted: bool,
}

fn load_settings() -> Settings {
    std::fs::read_to_string(paths::settings_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_settings(s: &Settings) {
    let _ = paths::ensure();
    let _ = std::fs::write(paths::settings_file(), serde_json::to_string_pretty(s).unwrap_or_default());
}

pub struct App {
    rt: tokio::runtime::Handle,
    shared: Arc<Mutex<Shared>>,
    page: Page,
    manual_key: String,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    settings: Settings,
    confirm_launch: bool,
    autostart_done: bool,
    git_scrolled: bool, // карточку с кодом уже прокрутили на глаза
    ctx: egui::Context,
    facts: crate::gui_facts::FactsPage,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, rt: tokio::runtime::Handle) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        cc.egui_ctx.all_styles_mut(|style| {
            space::apply(&mut style.visuals);
            style.spacing.item_spacing = egui::vec2(10.0, 10.0);
            style.spacing.button_padding = egui::vec2(14.0, 8.0);
            for (ts, size) in [(egui::TextStyle::Body, 16.0), (egui::TextStyle::Button, 16.0), (egui::TextStyle::Heading, 26.0), (egui::TextStyle::Small, 13.0)] {
                if let Some(f) = style.text_styles.get_mut(&ts) {
                    f.size = size;
                }
            }
        });
        let facts = crate::gui_facts::FactsPage::new(rt.clone(), cc.egui_ctx.clone());
        let app = App {
            rt,
            shared: Arc::new(Mutex::new(Shared::default())),
            page: match std::env::var("STEAMWORKERS_PAGE").as_deref() {
                Ok("code") => Page::Code,
                Ok("facts") => Page::Facts,
                Ok("status") => Page::Status,
                Ok("expert") => Page::Expert,
                _ => Page::Start,
            },
            manual_key: String::new(),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            settings: load_settings(),
            confirm_launch: false,
            autostart_done: false,
            git_scrolled: false,
            ctx: cc.egui_ctx.clone(),
            facts,
        };
        app.refresh();
        app
    }

    fn set_note(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context, text: impl Into<String>, error: bool) {
        let mut s = shared.lock().unwrap();
        s.note = text.into();
        s.note_is_error = error;
        drop(s);
        ctx.request_repaint();
    }

    /// Проверяет ключ, лимит и предохранитель в фоне.
    fn refresh(&self) {
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        {
            let mut s = shared.lock().unwrap();
            if s.checking {
                return;
            }
            s.checking = true;
            // старое сообщение о неудачной проверке не должно висеть рядом с новой
            if s.note_is_error {
                s.note.clear();
            }
        }
        self.rt.spawn(async move {
            let halted = crate::state::Store::new(paths::state_file()).load().halt;
            let key = keystore::get_key();
            let mut present = key.is_some();
            {
                let mut s = shared.lock().unwrap();
                s.key_present = present;
                s.halted = halted;
            }
            ctx.request_repaint();
            let (mut limit_ok, mut free) = (None, None);
            if let Some(k) = key {
                match openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &k).await {
                    Ok(i) => {
                        limit_ok = Some(matches!(i.limit, Some(l) if l <= launch::MAX_AGENT_KEY_LIMIT));
                        free = i.free_remaining;
                    }
                    Err(e) => {
                        let m = texts::plain_error(&e.to_string());
                        Self::set_note(&shared, &ctx, m, true);
                        present = true;
                    }
                }
            }
            let mut s = shared.lock().unwrap();
            s.key_present = present;
            s.limit_ok = limit_ok;
            s.halted = halted;
            s.free_remaining = free;
            s.checking = false;
            drop(s);
            ctx.request_repaint();
        });
    }

    fn start_sign_in(&self) {
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        {
            let mut s = shared.lock().unwrap();
            if !s.busy.is_empty() {
                return;
            }
            s.busy = "Жду, пока вы нажмёте «Authorize» в открывшемся окне браузера…".into();
            s.note.clear();
            s.signin_url.clear();
        }
        self.cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        let cancel = self.cancel.clone();
        let (sh_url, cx_url) = (shared.clone(), ctx.clone());
        self.rt.spawn(async move {
            let res = oauth::sign_in(
                move |url| {
                    sh_url.lock().unwrap().signin_url = url.clone();
                    cx_url.request_repaint();
                    let _ = opener::open(url);
                },
                &openrouter::upstream_base(),
                oauth::AUTH_URL,
                launch::MAX_AGENT_KEY_LIMIT,
                Duration::from_secs(600),
                cancel,
            )
            .await;
            Self::finish_key(&shared, &ctx, res.map_err(|e| e.to_string())).await;
        });
    }

    /// Вход в GitHub или GitLab по коду: код копируется сам, страница открывается сама.
    fn start_git_connect(&self, host: Host) {
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        {
            let mut s = shared.lock().unwrap();
            if !s.busy.is_empty() {
                return;
            }
            s.busy = format!("Получаю код для входа в {}…", host.title());
            s.git = Some(GitSignIn { host, code: String::new(), url: String::new() });
            s.git_result = None;
            s.note.clear();
        }
        self.cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        let cancel = self.cancel.clone();
        let (sh_code, cx_code) = (shared.clone(), ctx.clone());
        self.rt.spawn(async move {
            let login = gitconnect::connect(host, move |code, url| {
                let mut s = sh_code.lock().unwrap();
                s.busy = format!("Жду подтверждения на сайте {}…", host.title());
                s.git = Some(GitSignIn { host, code: code.to_string(), url: url.to_string() });
                drop(s);
                cx_code.copy_text(code.to_string());
                cx_code.request_repaint();
                let _ = opener::open(url);
            });
            let stopped = async {
                while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            };
            let res = tokio::select! {
                r = login => r.map(|name| format!("Подключено: {}. Скажите нейросети: «выложи проект в {}».", name, host.title())),
                _ = stopped => Err(anyhow::anyhow!("Вход отменён")),
            };
            let mut s = shared.lock().unwrap();
            s.busy.clear();
            s.git = None;
            let failed = res.is_err();
            s.git_result = Some((host, res.unwrap_or_else(|e| e.to_string()), failed));
            drop(s);
            ctx.request_repaint();
        });
    }

    fn other_account_hint(host: Host) -> &'static str {
        match host {
            Host::GitHub => "Другой аккаунт: на странице GitHub нажмите «Use a different account».",
            Host::GitLab => "Другой аккаунт: сначала выйдите из GitLab в браузере, иначе войдёт тот же.",
        }
    }

    /// По строке на службу; во время входа под строкой — код, страница и отмена.
    fn git_section(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let shown: Vec<(Host, Option<String>)> = Host::ALL.into_iter().map(|h| (h, gitconnect::login(h))).filter(|(h, l)| l.is_some() || !h.client_id().is_empty()).collect();
        if shown.is_empty() {
            return;
        }
        ui.add_space(8.0);
        ui.separator();
        ui.label(egui::RichText::new("Подключения · необязательно").strong());
        ui.label(egui::RichText::new(texts::GIT_WARNING).small());
        if s.git.as_ref().is_none_or(|g| g.code.is_empty()) {
            self.git_scrolled = false;
        }
        for (host, login) in shown {
            let signing_in = s.git.as_ref().filter(|g| g.host == host);
            let card = egui::Frame::group(ui.style()).fill(space::CARD).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(host.title()).strong());
                    ui.label(match (&signing_in, &login) {
                        (Some(_), _) => "идёт вход…",
                        (None, Some(name)) => name.as_str(),
                        (None, None) => "не подключён",
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if signing_in.is_some() {
                            return;
                        }
                        if login.is_some() {
                            if ui.button("Отключить").clicked() {
                                let done = gitconnect::forget(host);
                                self.shared.lock().unwrap().git_result = Some(match done {
                                    Ok(()) => (host, format!("Доступ забыт. Полностью отозвать его можно в настройках {}.", host.title()), false),
                                    Err(e) => (host, e.to_string(), true),
                                });
                            }
                            if ui.add_enabled(s.busy.is_empty(), egui::Button::new("Сменить аккаунт")).on_hover_text(format!("Нынешний вход забудется сразу. {}", Self::other_account_hint(host))).clicked() && gitconnect::forget(host).is_ok() {
                                self.start_git_connect(host);
                            }
                        } else if ui.add_enabled(s.busy.is_empty(), egui::Button::new("Подключить")).clicked() {
                            self.start_git_connect(host);
                        }
                    });
                });
                if let Some(g) = signing_in {
                    self.git_code_ui(ui, g);
                } else if let Some((h, text, error)) = &s.git_result {
                    if *h == host {
                        ui.colored_label(if *error { BAD } else { GOOD }, text);
                    }
                }
            });
            if signing_in.is_some_and(|g| !g.code.is_empty()) && !self.git_scrolled {
                self.git_scrolled = true;
                card.response.scroll_to_me(Some(egui::Align::BOTTOM));
            }
        }
    }

    fn git_code_ui(&self, ui: &mut egui::Ui, g: &GitSignIn) {
        if g.code.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Получаю код…");
            });
        } else {
            ui.add(egui::Label::new(egui::RichText::new(&g.code).monospace().size(34.0).strong()).selectable(true));
        }
        ui.horizontal_wrapped(|ui| {
            if !g.code.is_empty() {
                if ui.button("Открыть страницу").clicked() {
                    let _ = opener::open(&g.url);
                }
                if ui.button("Скопировать код").clicked() {
                    ui.ctx().copy_text(g.code.clone());
                }
            }
            if ui.button(texts::BTN_CANCEL).clicked() {
                self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        if !g.code.is_empty() {
            ui.label(format!("Код уже скопирован. Если сайт {} спросит код, вставьте его и подтвердите доступ.", g.host.title()));
            ui.label(Self::other_account_hint(g.host));
            ui.label(texts::LINK_HELP);
            ui.horizontal(|ui| {
                let mut url = g.url.clone();
                ui.add(egui::TextEdit::singleline(&mut url).desired_width(380.0));
                if ui.button(texts::BTN_COPY).clicked() {
                    ui.ctx().copy_text(g.url.clone());
                }
            });
        }
    }

    fn save_manual(&mut self) {
        let raw = std::mem::take(&mut self.manual_key);
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        {
            let mut s = shared.lock().unwrap();
            if !s.busy.is_empty() {
                self.manual_key = raw;
                return;
            }
            s.busy = "Проверяю ключ…".into();
        }
        self.rt.spawn(async move {
            let res = keystore::clean_key(&raw);
            Self::finish_key(&shared, &ctx, res).await;
        });
    }

    async fn finish_key(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context, res: Result<String, String>) {
        let outcome: Result<bool, String> = async {
            let key = res?;
            let info = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &key)
                .await
                .map_err(|_| "OpenRouter не принял ключ. Скопируйте его целиком и повторите.".to_string())?;
            if !launch::has_spend_cap(&info) {
                return Ok(false);
            }
            launch::accept_key(&key, &info).map_err(|e| e.to_string())?;
            Ok(true)
        }
        .await;
        {
            let mut s = shared.lock().unwrap();
            s.busy.clear();
            s.signin_url.clear();
            match outcome {
                Ok(true) => {
                    s.note = texts::KEY_OK.into();
                    s.note_is_error = false;
                    s.key_present = true;
                    s.limit_ok = Some(true);
                    s.halted = false;
                }
                Ok(false) => {
                    s.note = texts::KEY_REJECTED.into();
                    s.note_is_error = true;
                }
                Err(e) => {
                    s.note = texts::plain_error(&e);
                    s.note_is_error = true;
                }
            }
        }
        ctx.request_repaint();
    }

    fn start_launch(&self, target: &'static str) {
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        {
            let mut s = shared.lock().unwrap();
            if s.launching {
                return;
            }
            s.launching = true;
            s.note = texts::IDE_STARTED.into();
            s.note_is_error = false;
        }
        self.rt.spawn(async move {
            let (sh2, cx2) = (shared.clone(), ctx.clone());
            let say = move |m: String| {
                let mut s = sh2.lock().unwrap();
                s.note = m;
                s.note_is_error = false;
                drop(s);
                cx2.request_repaint();
            };
            let res = launch::launch_with(target, &say).await;
            let mut s = shared.lock().unwrap();
            s.launching = false;
            match res {
                Ok(()) => {
                    s.note = "Программа закрыта. Расход за сессию: 0. Можно запустить снова.".into();
                    s.note_is_error = false;
                }
                Err(e) => {
                    s.note = texts::plain_error(&e.to_string());
                    s.note_is_error = true;
                    if matches!(e.downcast_ref::<crate::errors::SwError>(), Some(crate::errors::SwError::Halted(_))) {
                        s.halted = true;
                    }
                }
            }
            drop(s);
            ctx.request_repaint();
        });
    }

    fn try_launch(&mut self) {
        if self.settings.privacy_accepted {
            self.start_launch("opencode");
        } else {
            self.confirm_launch = true;
        }
    }

    fn note_ui(&self, ui: &mut egui::Ui, s: &Shared) {
        // вход в GitHub или GitLab целиком показан в своей карточке на странице «Программа для кода»
        if !s.busy.is_empty() && !(s.git.is_some() && self.page == Page::Code) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&s.busy);
            });
        }
        if !s.signin_url.is_empty() {
            ui.label(texts::LINK_HELP);
            let mut url = s.signin_url.clone();
            ui.add(egui::TextEdit::singleline(&mut url).desired_width(560.0));
            ui.horizontal(|ui| {
                if ui.button(texts::BTN_COPY).clicked() {
                    ui.ctx().copy_text(s.signin_url.clone());
                }
                if ui.button(texts::BTN_CANCEL).clicked() {
                    self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
        if !s.note.is_empty() {
            ui.colored_label(if s.note_is_error { BAD } else { GOOD }, &s.note);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        if self.facts.take_halted() {
            self.shared.lock().unwrap().halted = true;
        }
        let s = self.shared.lock().unwrap().clone();

        // автозапуск: один раз, если всё готово и пользователь уже соглашался с предупреждением
        if !self.autostart_done && self.settings.autostart && self.settings.privacy_accepted && s.setup() == Setup::Ready {
            self.autostart_done = true;
            self.start_launch("opencode");
        }

        let nav = egui::Frame::side_top_panel(ui.style()).fill(space::DEEP);
        egui::Panel::left("nav").exact_size(230.0).frame(nav).show(ui, |ui| {
            space::starfield(ui.painter(), ui.clip_rect(), 1.0);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                space::planet(ui);
                ui.label(egui::RichText::new("Cosmo Coder").size(22.0).strong().color(space::TEXT));
            });
            ui.add_space(12.0);
            for (p, label) in [(Page::Start, "Начало"), (Page::Code, "Программа для кода"), (Page::Facts, "Бум Бум"), (Page::Status, "Состояние"), (Page::Expert, "Для опытных")] {
                if ui.selectable_label(self.page == p, label).clicked() {
                    self.page = p;
                }
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            space::starfield(ui.painter(), ui.clip_rect(), 0.45);
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_max_width(640.0);
                match self.page {
                    Page::Start => self.page_start(ui, &s),
                    Page::Code => self.page_code(ui, &s),
                    Page::Facts => self.facts.ui(ui, s.key_present),
                    Page::Status => self.page_status(ui, &s),
                    Page::Expert => self.page_expert(ui),
                }
            });
        });

        if self.confirm_launch {
            egui::Window::new("Перед запуском").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(texts::PRIVACY_CONFIRM);
                ui.horizontal(|ui| {
                    if primary_button(ui, true, "Продолжить").clicked() {
                        self.settings.privacy_accepted = true;
                        save_settings(&self.settings);
                        self.confirm_launch = false;
                        self.start_launch("opencode");
                    }
                    if ui.button("Отмена").clicked() {
                        self.confirm_launch = false;
                    }
                });
            });
        }
    }
}

impl App {
    fn page_start(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let setup = s.setup();
        title(ui, texts::INTRO_TITLE);
        ui.label(texts::INTRO);
        ui.separator();
        title(ui, texts::STEP1_TITLE);
        ui.label(texts::STEP1_WHY);
        match setup {
            Setup::NoKey => {
                ui.label(texts::SIGN_IN_HELP);
                if primary_button(ui, s.busy.is_empty(), texts::BTN_SIGN_IN).clicked() {
                    self.start_sign_in();
                }
            }
            Setup::NoLimit => {
                ui.colored_label(BAD, texts::KEY_NO_LIMIT);
                ui.label(texts::SIGN_IN_HELP);
                if primary_button(ui, s.busy.is_empty(), texts::BTN_SIGN_IN).clicked() {
                    self.start_sign_in();
                }
            }
            Setup::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Проверяю ключ…");
                });
            }
            Setup::CheckFailed => {
                ui.colored_label(WARN, texts::CHECK_FAILED);
                if primary_button(ui, true, texts::BTN_RETRY).clicked() {
                    self.refresh();
                }
                if ui.add_enabled(s.busy.is_empty(), egui::Button::new(texts::BTN_SIGN_IN)).clicked() {
                    self.start_sign_in();
                }
            }
            Setup::Halted => {
                ui.colored_label(BAD, texts::STATUS_HALT);
                // как на телефоне: новый вход — новый ключ, прежняя остановка уходит в историю
                if primary_button(ui, s.busy.is_empty(), texts::BTN_SIGN_IN_AGAIN).clicked() {
                    self.start_sign_in();
                }
            }
            Setup::Ready => {
                ui.colored_label(GOOD, "Готово: ключ есть и предел трат задан.");
                if primary_button(ui, true, "Перейти к программе для кода").clicked() {
                    self.page = Page::Code;
                }
            }
        }
        // сообщение «ключ без предела» уже сказано выше
        if !(setup == Setup::NoLimit && s.note == texts::KEY_NO_LIMIT) {
            self.note_ui(ui, s);
        }
        ui.separator();
        egui::CollapsingHeader::new("Словарик").show(ui, |ui| {
            for (t, d) in texts::GLOSSARY {
                ui.label(format!("{} — {}", t, d));
            }
        });
    }

    fn page_code(&mut self, ui: &mut egui::Ui, s: &Shared) {
        title(ui, texts::CODE_TITLE);
        ui.label(texts::CODE_TEXT);
        let setup = s.setup();
        let ready = setup == Setup::Ready;
        match setup {
            Setup::Ready => {}
            Setup::Checking => {
                ui.colored_label(WARN, "Проверяю ключ, подождите…");
            }
            Setup::Halted => {
                ui.colored_label(BAD, texts::STATUS_HALT);
            }
            Setup::CheckFailed => {
                ui.colored_label(WARN, texts::CHECK_FAILED);
                if primary_button(ui, true, texts::BTN_RETRY).clicked() {
                    self.refresh();
                }
            }
            Setup::NoKey | Setup::NoLimit => {
                ui.colored_label(WARN, "Сначала получите ключ с пределом трат.");
                if primary_button(ui, true, "Перейти к разделу «Начало»").clicked() {
                    self.page = Page::Start;
                }
            }
        }
        let launch = if ready {
            primary_button(ui, !s.launching, texts::BTN_LAUNCH)
        } else {
            ui.add_enabled(false, egui::Button::new(texts::BTN_LAUNCH))
        };
        if launch.clicked() {
            self.try_launch();
        }
        let mut auto = self.settings.autostart;
        if ui.checkbox(&mut auto, texts::AUTOSTART).changed() {
            self.settings.autostart = auto;
            save_settings(&self.settings);
        }
        self.note_ui(ui, s);
        self.git_section(ui, s);
    }

    fn page_status(&mut self, ui: &mut egui::Ui, s: &Shared) {
        title(ui, texts::STATUS_TITLE);
        for (mark, text) in uistate::status_lines(s.key_present, s.checking, s.limit_ok, s.halted) {
            ui.horizontal_top(|ui| {
                mark_ui(ui, mark);
                ui.add(egui::Label::new(text).wrap());
            });
        }
        if let Some(n) = s.free_remaining {
            ui.label(format!("Бесплатных запросов на сегодня осталось: {}", n));
        }
        let failed = s.setup() == Setup::CheckFailed;
        let again = if failed {
            primary_button(ui, true, texts::BTN_RETRY)
        } else {
            ui.add_enabled(!s.checking, egui::Button::new("Проверить снова"))
        };
        if again.clicked() {
            self.refresh();
        }
        self.note_ui(ui, s);
    }

    fn page_expert(&mut self, ui: &mut egui::Ui) {
        let s = self.shared.lock().unwrap().clone();
        title(ui, texts::MANUAL_TITLE);
        ui.label(texts::MANUAL_HELP);
        ui.add(egui::TextEdit::singleline(&mut self.manual_key).password(true).hint_text("sk-or-v1-…").desired_width(420.0));
        if primary_button(ui, s.busy.is_empty() && !self.manual_key.trim().is_empty(), texts::BTN_SAVE_KEY).clicked() {
            self.save_manual();
        }
        ui.separator();
        self.facts.expert_ui(ui);
        ui.separator();
        ui.label("Команды в терминале: steam-workers launch opencode · launch claude · status · chain · router.");
        self.note_ui(ui, &s);
    }
}

/// Открывает окно. Возвращает, когда окно закрыто.
pub fn run(rt: tokio::runtime::Handle) -> anyhow::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 560.0]).with_min_inner_size([720.0, 440.0]).with_title("Cosmo Coder"),
        ..Default::default()
    };
    eframe::run_native("Cosmo Coder", opts, Box::new(move |cc| Ok(Box::new(App::new(cc, rt.clone()))))).map_err(|e| anyhow::anyhow!("не удалось открыть окно: {}", e))
}
