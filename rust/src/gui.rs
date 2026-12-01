//! Окно для новичков: слева разделы, справа содержимое. Автоматический выбор модели, вход через OpenRouter, запуск программы для кода одной кнопкой.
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
    answer: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Start,
    Docs,
    Code,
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
    question: String,
    settings: Settings,
    confirm_launch: bool,
    autostart_done: bool,
    ctx: egui::Context,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, rt: tokio::runtime::Handle) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10.0, 10.0);
            style.spacing.button_padding = egui::vec2(14.0, 8.0);
            for (ts, size) in [(egui::TextStyle::Body, 16.0), (egui::TextStyle::Button, 16.0), (egui::TextStyle::Heading, 26.0), (egui::TextStyle::Small, 13.0)] {
                if let Some(f) = style.text_styles.get_mut(&ts) {
                    f.size = size;
                }
            }
        });
        let app = App {
            rt,
            shared: Arc::new(Mutex::new(Shared::default())),
            page: match std::env::var("STEAMWORKERS_PAGE").as_deref() {
                Ok("docs") => Page::Docs,
                Ok("code") => Page::Code,
                Ok("status") => Page::Status,
                Ok("expert") => Page::Expert,
                _ => Page::Start,
            },
            manual_key: String::new(),
            question: String::new(),
            settings: load_settings(),
            confirm_launch: false,
            autostart_done: false,
            ctx: cc.egui_ctx.clone(),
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
        }
        self.rt.spawn(async move {
            let res = oauth::sign_in(
                |url| {
                    let _ = opener::open(url);
                },
                &openrouter::upstream_base(),
                oauth::AUTH_URL,
                launch::MAX_AGENT_KEY_LIMIT,
                Duration::from_secs(600),
            )
            .await;
            Self::finish_key(&shared, &ctx, res.map_err(|e| e.to_string())).await;
        });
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
        let outcome: Result<(String, bool), String> = async {
            let key = res?;
            let info = openrouter::key_info(&openrouter::client(), &openrouter::upstream_base(), &key)
                .await
                .map_err(|_| "OpenRouter не принял ключ. Скопируйте его целиком и повторите.".to_string())?;
            keystore::set_key(&key).map_err(|e| e.to_string())?;
            let ok = matches!(info.limit, Some(l) if l <= launch::MAX_AGENT_KEY_LIMIT);
            Ok((key, ok))
        }
        .await;
        {
            let mut s = shared.lock().unwrap();
            s.busy.clear();
            match outcome {
                Ok((_, true)) => {
                    s.note = texts::KEY_OK.into();
                    s.note_is_error = false;
                    s.key_present = true;
                    s.limit_ok = Some(true);
                }
                Ok((_, false)) => {
                    s.note = texts::KEY_NO_LIMIT.into();
                    s.note_is_error = true;
                    s.key_present = true;
                    s.limit_ok = Some(false);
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
        if !s.busy.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&s.busy);
            });
        }
        if !s.note.is_empty() {
            let color = if s.note_is_error { egui::Color32::from_rgb(255, 150, 120) } else { egui::Color32::from_rgb(140, 220, 160) };
            ui.colored_label(color, &s.note);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        let s = self.shared.lock().unwrap().clone();

        // автозапуск: один раз, если всё готово и пользователь уже соглашался с предупреждением
        if !self.autostart_done && self.settings.autostart && self.settings.privacy_accepted && s.key_present && s.limit_ok == Some(true) && !s.halted {
            self.autostart_done = true;
            self.start_launch("opencode");
        }

        egui::Panel::left("nav").exact_size(230.0).show(ui, |ui| {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("Steam Workers").size(22.0).strong());
            ui.add_space(12.0);
            for (p, label) in [(Page::Start, "Начало"), (Page::Docs, "Документы"), (Page::Code, "Программа для кода"), (Page::Status, "Состояние"), (Page::Expert, "Для опытных")] {
                if ui.selectable_label(self.page == p, label).clicked() {
                    self.page = p;
                }
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_max_width(640.0);
                match self.page {
                    Page::Start => self.page_start(ui, &s),
                    Page::Docs => self.page_docs(ui, &s),
                    Page::Code => self.page_code(ui, &s),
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
                    if ui.button("Продолжить").clicked() {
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
        ui.heading(texts::INTRO_TITLE);
        ui.label(texts::INTRO);
        ui.separator();
        ui.heading(texts::STEP1_TITLE);
        ui.label(texts::STEP1_WHY);
        if s.key_present && s.limit_ok == Some(true) {
            ui.colored_label(egui::Color32::from_rgb(140, 220, 160), "Готово: ключ есть и предел трат задан. Переходите к разделу «Программа для кода».");
        } else {
            ui.label(texts::SIGN_IN_HELP);
            if ui.add_enabled(s.busy.is_empty(), egui::Button::new(texts::BTN_SIGN_IN)).clicked() {
                self.start_sign_in();
            }
        }
        self.note_ui(ui, s);
        ui.separator();
        ui.label(egui::RichText::new("Словарик").strong());
        for (t, d) in texts::GLOSSARY {
            ui.label(format!("{} — {}", t, d));
        }
    }

    fn create_docs(&self) {
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        match crate::workers::load(texts::DOCS_NAME) {
            Ok(_) => {}
            Err(_) => {
                let role = crate::workers::role_text("reader");
                if let Err(e) = crate::workers::create_worker(texts::DOCS_NAME, &role, &["opencode".to_string(), "claude".to_string()]) {
                    Self::set_note(&shared, &ctx, texts::plain_error(&e.to_string()), true);
                    return;
                }
            }
        }
        let _ = std::fs::create_dir_all(crate::workers::materials_dir(texts::DOCS_NAME));
        let _ = opener::open(crate::workers::materials_dir(texts::DOCS_NAME));
        Self::set_note(&shared, &ctx, texts::DOCS_FOLDER_HELP, false);
    }

    fn ask_docs(&mut self) {
        let q = self.question.trim().to_string();
        if q.is_empty() {
            return;
        }
        let shared = self.shared.clone();
        let ctx = self.ctx.clone();
        if crate::workers::material_files(texts::DOCS_NAME).is_empty() {
            Self::set_note(&shared, &ctx, texts::DOCS_NO_FILES, true);
            return;
        }
        {
            let mut s = shared.lock().unwrap();
            if !s.busy.is_empty() {
                return;
            }
            s.busy = texts::ASK_WAIT.into();
            s.note.clear();
            s.answer.clear();
        }
        self.rt.spawn(async move {
            let res = crate::workers::ask_worker(texts::DOCS_NAME, &q, false).await;
            let mut s = shared.lock().unwrap();
            s.busy.clear();
            match res {
                Ok((path, ok)) => {
                    s.answer = std::fs::read_to_string(&path).unwrap_or_default();
                    if !ok {
                        s.note = "Пригодного ответа не получено: подробности ниже. Попробуйте ещё раз через минуту.".into();
                        s.note_is_error = true;
                    }
                }
                Err(e) => {
                    s.note = texts::plain_error(&e.to_string());
                    s.note_is_error = true;
                }
            }
            drop(s);
            ctx.request_repaint();
        });
    }

    fn page_docs(&mut self, ui: &mut egui::Ui, s: &Shared) {
        ui.heading(texts::CARD_DOCS_TITLE);
        ui.label(texts::CARD_DOCS_TEXT);
        let ready = s.key_present && !s.halted;
        if !ready {
            ui.colored_label(egui::Color32::from_rgb(255, 200, 120), "Сначала получите ключ в разделе «Начало».");
        }
        let exists = crate::workers::load(texts::DOCS_NAME).is_ok();
        if !exists {
            if ui.add_enabled(ready, egui::Button::new(texts::BTN_DOCS_CREATE)).clicked() {
                self.create_docs();
            }
        } else {
            let n = crate::workers::material_files(texts::DOCS_NAME).len();
            ui.label(format!("{}: {}", texts::STATUS_HELPER_YES, n));
            if ui.button(texts::BTN_DOCS_OPEN).clicked() {
                self.create_docs();
            }
            ui.separator();
            ui.label(texts::ASK_HINT);
            ui.add(egui::TextEdit::multiline(&mut self.question).desired_rows(3).desired_width(560.0));
            if ui.add_enabled(ready && s.busy.is_empty(), egui::Button::new(texts::ASK_BTN)).clicked() {
                self.ask_docs();
            }
        }
        self.note_ui(ui, s);
        if !s.answer.is_empty() {
            ui.separator();
            ui.label(egui::RichText::new(texts::ASK_HOWTO_READ).italics());
            ui.add(egui::TextEdit::multiline(&mut s.answer.clone()).desired_width(560.0).desired_rows(14).interactive(true));
        }
    }

    fn page_code(&mut self, ui: &mut egui::Ui, s: &Shared) {
        ui.heading(texts::CODE_TITLE);
        ui.label(texts::CODE_TEXT);
        let ready = s.key_present && s.limit_ok == Some(true) && !s.halted;
        if !ready {
            ui.colored_label(egui::Color32::from_rgb(255, 200, 120), "Сначала получите ключ в разделе «Начало».");
        }
        if ui.add_enabled(ready && !s.launching, egui::Button::new(texts::BTN_LAUNCH)).clicked() {
            self.try_launch();
        }
        let mut auto = self.settings.autostart;
        if ui.checkbox(&mut auto, texts::AUTOSTART).changed() {
            self.settings.autostart = auto;
            save_settings(&self.settings);
        }
        self.note_ui(ui, s);
    }

    fn page_status(&mut self, ui: &mut egui::Ui, s: &Shared) {
        ui.heading(texts::STATUS_TITLE);
        ui.label(if s.key_present { texts::STATUS_KEY_YES } else { texts::STATUS_KEY_NO });
        match s.limit_ok {
            Some(true) => ui.label(texts::STATUS_LIMIT_YES),
            Some(false) => ui.colored_label(egui::Color32::from_rgb(255, 150, 120), texts::STATUS_LIMIT_NO),
            None => ui.label("Предел трат: пока не проверен"),
        };
        if let Some(n) = s.free_remaining {
            ui.label(format!("Бесплатных запросов на сегодня осталось: {}", n));
        }
        if crate::workers::load(texts::DOCS_NAME).is_ok() {
            ui.label(format!("{}: {}", texts::STATUS_HELPER_YES, crate::workers::material_files(texts::DOCS_NAME).len()));
        } else {
            ui.label(texts::STATUS_HELPER_NO);
        }
        if s.halted {
            ui.colored_label(egui::Color32::from_rgb(255, 150, 120), texts::STATUS_HALT);
        } else {
            ui.label("Защита от расходов: в порядке");
        }
        if ui.button("Проверить снова").clicked() {
            self.refresh();
        }
        self.note_ui(ui, s);
    }

    fn page_expert(&mut self, ui: &mut egui::Ui) {
        ui.heading(texts::MANUAL_TITLE);
        ui.label(texts::MANUAL_HELP);
        ui.add(egui::TextEdit::singleline(&mut self.manual_key).password(true).hint_text("sk-or-v1-…").desired_width(420.0));
        if ui.button(texts::BTN_SAVE_KEY).clicked() {
            self.save_manual();
        }
        ui.separator();
        ui.label("Команды в терминале: steam-workers launch opencode · launch claude · status · chain · router.");
        let s = self.shared.lock().unwrap().clone();
        self.note_ui(ui, &s);
    }
}

/// Открывает окно. Возвращает, когда окно закрыто.
pub fn run(rt: tokio::runtime::Handle) -> anyhow::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 560.0]).with_min_inner_size([720.0, 440.0]).with_title("Steam Workers"),
        ..Default::default()
    };
    eframe::run_native("Steam Workers", opts, Box::new(move |cc| Ok(Box::new(App::new(cc, rt.clone()))))).map_err(|e| anyhow::anyhow!("не удалось открыть окно: {}", e))
}
