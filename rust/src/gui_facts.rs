//! Раздел «Бум Бум» в окне: фраза или файл проекта → что уйдёт в поиск → отчёт; заявки помощника; ключ поиска.
//! Логика шагов — в `facts::flow`; здесь только показ и вызовы. Сетевые шаги идут в фоне, их итоги приходят событиями.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use crate::chain::{self, MEASURED_MODEL};
use crate::facts::FactsError;
use crate::facts::env::{Env, SearchService};
use crate::facts::flow::{self, Line};
use crate::facts::intake::{self, Candidate, Prepared};
use crate::facts::prompt::{self, Label};
use crate::facts::report::{DISCLAIMER, Report, Source};
use crate::facts::request::{self, Request, State as RState};
use crate::facts::{run, search};
use crate::gui::{primary_button, title};
use crate::router::{self, Inner};
use crate::space::{BAD, GOOD};
use crate::{keystore, launch, openrouter};

const NO_KEY: &str = "Сначала войдите через OpenRouter на странице «Начало».";
const OTHER_WINDOW: &str = "Бум Бум уже открыт в другом окне Cosmo Coder.";
const SEARCH_HINT: &str = "Ключ поиска — на странице «Для опытных».";
const SHARED: &str = "Передано. Помощник заберёт это командой facts result.";
const ABOUT: &str = "Идея «свежего взгляда» — по мотивам google/elephant-goldfish-model, лицензия Apache-2.0.";

enum Screen {
    Home,
    Pick(Vec<PathBuf>),
    Consent { file: PathBuf, prepared: Prepared, request: Option<String> },
    /// `sent` — файл уже ушёл выборщику: модель только показывается.
    Lines { source: Source, lines: Vec<Line>, request: Option<String>, sent: bool },
    Running,
    Report { report: Report, error: Option<String>, request: Option<String>, picked: Vec<bool> },
}

/// Итоги фоновых шагов; окно забирает их в начале кадра.
enum Event {
    Models(Vec<(String, bool)>),
    Phrase(Result<Line, String>),
    Files(Vec<PathBuf>),
    Consent { file: PathBuf, request: Option<String>, result: Result<Prepared, String> },
    Extracted { file: PathBuf, request: Option<String>, result: Result<Vec<Candidate>, FactsError> },
    Checked { request: Option<String>, out: flow::Outcome },
    /// Шаг закончился сообщением; `true` — ошибка.
    Note(String, bool),
    Search { ok: Result<(), String>, saved: Option<SearchService> },
    KeyNote(String, bool),
    Shared,
}

/// Общее с фоновыми задачами: события, строки хода, заявки, замок окна.
#[derive(Default)]
struct Live {
    events: Vec<Event>,
    progress: Vec<String>,
    requests: Vec<Request>,
    /// `None` — замок ещё не пробовали.
    locked: Option<bool>,
    /// Своя идущая заявка.
    current: Option<String>,
}

pub(crate) struct FactsPage {
    rt: tokio::runtime::Handle,
    ctx: egui::Context,
    live: Arc<Mutex<Live>>,
    instance: String,
    workspace: PathBuf,
    screen: Screen,
    /// Экран строк, к которому вернуться, если проверка не дала отчёта.
    back: Option<Screen>,
    busy: bool,
    phrase: String,
    models: Option<Vec<(String, bool)>>,
    models_loading: bool,
    model: String,
    note: Option<(String, bool)>,
    halted: bool,
    search_ok: Option<Result<(), String>>,
    search_saved: Option<SearchService>,
    key_service: SearchService,
    key_input: String,
    key_note: Option<(String, bool)>,
}

fn push(live: &Arc<Mutex<Live>>, ctx: &egui::Context, e: Event) {
    live.lock().unwrap().events.push(e);
    ctx.request_repaint();
}

/// Ключ, окружение с известными секретами и свой движок роутера: заново на каждый шаг (новый ключ после входа подхватится).
fn engine() -> Result<(Env, Arc<Inner>), String> {
    let key = keystore::get_key().ok_or_else(|| NO_KEY.to_string())?;
    let env = Env::from_process(Some(&key));
    Ok((env, router::engine(launch::router_config(key), Vec::new())))
}

fn search_state() -> Event {
    let saved = keystore::get_search_key();
    let env = Env { search_key: saved.clone(), ..Env::for_cli() };
    Event::Search { ok: search::available(&env), saved: saved.map(|(s, _)| s) }
}

fn model_name(model: &str, measured: bool) -> String {
    if measured { model.to_string() } else { format!("{model} — не измерено") }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn service_name(s: SearchService) -> &'static str {
    match s {
        SearchService::Parallel => "Parallel",
        SearchService::Exa => "Exa",
    }
}

/// Наблюдатель: замок окна, отметка «запущено», заявки помощника.
async fn watch(live: Arc<Mutex<Live>>, ctx: egui::Context, instance: String) {
    let env = Env::for_cli();
    let mut lock = None;
    let mut seen: HashSet<String> = HashSet::new();
    let mut tick: u64 = 0;
    loop {
        if tick.is_multiple_of(5) {
            if lock.is_none()
                && let Ok(Some(l)) = request::window_lock(&env)
            {
                request::recover(&env, &l, &instance);
                lock = Some(l);
            }
            if lock.is_some() {
                let _ = request::heartbeat(&env, &instance);
            }
            let had = live.lock().unwrap().locked.replace(lock.is_some());
            if had != Some(lock.is_some()) {
                ctx.request_repaint();
            }
        }
        if tick.is_multiple_of(2) && lock.is_some() {
            let mut open = request::open(&env);
            let current = live.lock().unwrap().current.clone();
            if let Some(id) = current
                && !open.iter().any(|r| r.id == id)
                && let Some(r) = request::get(&env, &id)
            {
                open.push(r);
            }
            let fresh = open.iter().any(|r| seen.insert(r.id.clone()));
            let changed = {
                let mut l = live.lock().unwrap();
                let changed = l.requests != open;
                l.requests = open;
                changed
            };
            if fresh {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
            if changed || fresh {
                ctx.request_repaint();
            }
        }
        tick = tick.wrapping_add(1);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

impl FactsPage {
    pub(crate) fn new(rt: tokio::runtime::Handle, ctx: egui::Context) -> FactsPage {
        let live = Arc::new(Mutex::new(Live::default()));
        let instance = prompt::nonce();
        rt.spawn(watch(live.clone(), ctx.clone(), instance.clone()));
        let (l, c) = (live.clone(), ctx.clone());
        rt.spawn(async move { push(&l, &c, search_state()) });
        FactsPage {
            rt,
            ctx,
            live,
            instance,
            workspace: Env::for_cli().workspace,
            screen: Screen::Home,
            back: None,
            busy: false,
            phrase: String::new(),
            models: None,
            models_loading: false,
            model: MEASURED_MODEL.to_string(),
            note: None,
            halted: false,
            search_ok: None,
            search_saved: None,
            key_service: SearchService::Parallel,
            key_input: String::new(),
            key_note: None,
        }
    }

    /// `true` один раз после остановки предохранителем.
    pub(crate) fn take_halted(&mut self) -> bool {
        std::mem::take(&mut self.halted)
    }

    fn spawn(&mut self, work: impl FnOnce(Arc<Mutex<Live>>, egui::Context) + Send + 'static) {
        self.busy = true;
        self.note = None;
        let (live, ctx) = (self.live.clone(), self.ctx.clone());
        self.rt.spawn_blocking(move || work(live, ctx));
    }

    fn load_models(&mut self) {
        if self.models.is_some() || self.models_loading {
            return;
        }
        self.models_loading = true;
        let (live, ctx) = (self.live.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let chain = match keystore::get_key() {
                Some(key) => openrouter::models(&openrouter::client(), &openrouter::upstream_base(), &key).await.map(|m| chain::facts_chain(&m)).unwrap_or_default(),
                None => Vec::new(),
            };
            push(&live, &ctx, Event::Models(flow::models(&chain)));
        });
    }

    fn read_consent(&mut self, file: PathBuf, request: Option<String>) {
        self.spawn(move |live, ctx| {
            let result = engine().and_then(|(env, _)| intake::read_file(&env.scanner(), &file));
            push(&live, &ctx, Event::Consent { file, request, result });
        });
    }

    fn extract(&mut self, file: PathBuf, prepared: &Prepared, request: Option<String>) {
        let model = self.model.clone();
        let consent = intake::consent_hash(prepared, &model);
        let instance = self.instance.clone();
        self.live.lock().unwrap().progress.clear();
        self.screen = Screen::Running;
        let rt = self.rt.clone();
        self.spawn(move |live, ctx| {
            let (env, inner) = match engine() {
                Ok(e) => e,
                Err(why) => return push(&live, &ctx, Event::Note(why, true)),
            };
            if let Some(id) = &request {
                if let Err(why) = flow::take_request(&env, id, &instance) {
                    return push(&live, &ctx, Event::Note(why, true));
                }
                live.lock().unwrap().current = Some(id.clone());
            }
            let result = rt.block_on(run::extract(&inner, &env, &file, &consent, &model));
            if let (Some(id), Err(e)) = (&request, &result)
                && *e != FactsError::ConsentChanged
            {
                finish(&env, &live, id, &instance, None);
            }
            push(&live, &ctx, Event::Extracted { file, request, result });
        });
    }

    fn check(&mut self, source: Source, lines: Vec<Line>, request: Option<String>, sent: bool) {
        let model = self.model.clone();
        let queries = flow::queries(&lines);
        let consent = intake::queries_hash(&queries, &model);
        self.live.lock().unwrap().progress.clear();
        self.back = Some(Screen::Lines { source: source.clone(), lines, request: request.clone(), sent });
        self.screen = Screen::Running;
        let rt = self.rt.clone();
        let instance = self.instance.clone();
        self.spawn(move |live, ctx| {
            let (env, inner) = match engine() {
                Ok(e) => e,
                Err(why) => return push(&live, &ctx, Event::Checked { request, out: flow::Outcome { report: None, error: Some(FactsError::Io(why)) } }),
            };
            let (l, c) = (live.clone(), ctx.clone());
            let progress = move |s: &str| {
                l.lock().unwrap().progress.push(s.to_string());
                c.request_repaint();
            };
            let out = rt.block_on(flow::check(&inner, &env, source, &queries, &consent, &model, &progress));
            if let Some(id) = &request {
                if let Err(e) = flow::settle_request(&env, id, &instance, &out) {
                    eprintln!("Заявка {id}: состояние не записалось: {e}");
                }
                if out.report.is_some() {
                    live.lock().unwrap().current = None;
                }
            }
            push(&live, &ctx, Event::Checked { request, out });
        });
    }

    fn apply(&mut self, e: Event) {
        match e {
            Event::Models(m) => {
                self.models_loading = false;
                if !m.iter().any(|(id, _)| *id == self.model) {
                    self.model = m[0].0.clone();
                }
                self.models = Some(m);
            }
            Event::Phrase(r) => {
                self.busy = false;
                match r {
                    Ok(line) => self.screen = Screen::Lines { source: Source::Phrase, lines: vec![line], request: None, sent: false },
                    Err(why) => self.note = Some((why, true)),
                }
            }
            Event::Files(files) => {
                self.busy = false;
                if files.is_empty() {
                    self.note = Some(("В проектах нет подходящих файлов".into(), true));
                } else {
                    self.screen = Screen::Pick(files);
                }
            }
            Event::Consent { file, request, result } => {
                self.busy = false;
                match result {
                    Ok(prepared) => self.screen = Screen::Consent { file, prepared, request },
                    Err(why) => {
                        self.decline_own(request);
                        self.note = Some((why, true));
                        self.screen = Screen::Home;
                    }
                }
            }
            Event::Extracted { file, request, result } => {
                self.busy = false;
                match result {
                    Ok(c) => self.screen = Screen::Lines { source: Source::File { name: file_name(&file) }, lines: flow::lines(c), request, sent: true },
                    Err(FactsError::ConsentChanged) => {
                        let why = FactsError::ConsentChanged.to_string();
                        self.read_consent(file, request);
                        self.note = Some((why, true));
                    }
                    Err(e) => {
                        self.halted |= flow::is_halt(&e);
                        self.fail(request.as_deref(), &file_name(&file), e.to_string());
                    }
                }
            }
            Event::Checked { request, out } => {
                self.busy = false;
                let back = self.back.take();
                if let Some(e) = &out.error {
                    self.halted |= flow::is_halt(e);
                }
                match (out.report, out.error) {
                    (Some(report), error) => {
                        let picked = vec![false; report.facts.len()];
                        self.screen = Screen::Report { report, error: error.map(|e| e.to_string()), request, picked };
                    }
                    // наружу ничего не ушло: назад к строкам (заявка остаётся «идёт» — править или отменить)
                    (None, error) => {
                        self.screen = back.unwrap_or(Screen::Home);
                        self.note = error.map(|e| (e.to_string(), true));
                    }
                }
            }
            Event::Note(text, error) => {
                self.busy = false;
                self.note = (!text.is_empty()).then_some((text, error));
                if matches!(self.screen, Screen::Running) {
                    self.screen = Screen::Home;
                }
            }
            Event::Search { ok, saved } => {
                self.search_ok = Some(ok);
                self.search_saved = saved;
            }
            Event::KeyNote(text, error) => self.key_note = Some((text, error)),
            Event::Shared => {
                self.busy = false;
                self.note = Some((SHARED.into(), false));
            }
        }
    }

    /// Шаг не удался: для заявки — её текст ошибки, иначе текст как есть; назад к началу.
    fn fail(&mut self, request: Option<&str>, name: &str, why: String) {
        let text = match request {
            Some(_) => format!("Проверка файла {name} не удалась: {why}"),
            None => why,
        };
        self.note = Some((text, true));
        self.screen = Screen::Home;
    }

    /// «Отмена» или сбой чтения, когда заявка уже взята этим окном: она «отклонена». Ждущую не трогаем.
    fn decline_own(&mut self, request: Option<String>) {
        let Some(id) = request else { return };
        if self.live.lock().unwrap().current.as_deref() != Some(id.as_str()) {
            return;
        }
        let instance = self.instance.clone();
        self.spawn(move |live, ctx| {
            let done = flow::decline_request(&Env::for_cli(), &id, &instance).map_err(|e| e.to_string());
            live.lock().unwrap().current = None;
            push(&live, &ctx, Event::Note(done.err().unwrap_or_default(), true));
        });
    }

    fn model_ui(&mut self, ui: &mut egui::Ui, choose: bool) {
        let models = self.models.clone().unwrap_or_else(|| flow::models(&[]));
        let measured = models.iter().find(|(id, _)| *id == self.model).is_some_and(|(_, m)| *m) || self.model == MEASURED_MODEL;
        ui.horizontal(|ui| {
            ui.label("Модель:");
            if choose {
                egui::ComboBox::from_id_salt("facts-model").selected_text(model_name(&self.model, measured)).show_ui(ui, |ui| {
                    for (id, m) in &models {
                        ui.selectable_value(&mut self.model, id.clone(), model_name(id, *m));
                    }
                });
            } else {
                ui.label(model_name(&self.model, measured));
            }
        });
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, key_present: bool) {
        let events = std::mem::take(&mut self.live.lock().unwrap().events);
        for e in events {
            self.apply(e);
        }
        title(ui, "Бум Бум: проверка фактов");
        if !key_present {
            ui.label(NO_KEY);
            return;
        }
        let (locked, requests, progress) = {
            let l = self.live.lock().unwrap();
            (l.locked, l.requests.clone(), l.progress.clone())
        };
        if locked == Some(false) {
            ui.label(OTHER_WINDOW);
            return;
        }
        if let Some(Err(why)) = &self.search_ok {
            ui.label(why.as_str());
            ui.label(SEARCH_HINT);
            return;
        }
        match std::mem::replace(&mut self.screen, Screen::Home) {
            Screen::Home => self.home_ui(ui, &requests),
            Screen::Pick(files) => self.pick_ui(ui, files),
            Screen::Consent { file, prepared, request } => self.consent_ui(ui, file, prepared, request),
            Screen::Lines { source, lines, request, sent } => self.lines_ui(ui, source, lines, request, sent),
            Screen::Running => {
                ui.label("Идёт проверка…");
                for line in progress.iter().filter_map(|l| flow::progress_text(l)) {
                    ui.label(line);
                }
                if matches!(self.screen, Screen::Home) {
                    self.screen = Screen::Running;
                }
            }
            Screen::Report { report, error, request, picked } => self.report_ui(ui, report, error, request, picked),
        }
        if let Some((text, error)) = &self.note {
            ui.colored_label(if *error { BAD } else { GOOD }, text);
        }
    }

    fn home_ui(&mut self, ui: &mut egui::Ui, requests: &[Request]) {
        ui.label("Напишите утверждение или выберите файл проекта. Программа найдёт его в интернете и покажет рядом с меткой цитату со страницы.");
        for r in requests {
            let name = file_name(&r.file);
            ui.group(|ui| match r.state {
                RState::Waiting => {
                    ui.label(format!("Помощник просит проверить файл: {name}"));
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!self.busy, egui::Button::new("Посмотреть")).clicked() {
                            self.load_models();
                            self.read_consent(r.file.clone(), Some(r.id.clone()));
                        }
                        if ui.add_enabled(!self.busy, egui::Button::new("Отклонить")).clicked() {
                            let (id, instance) = (r.id.clone(), self.instance.clone());
                            self.spawn(move |live, ctx| {
                                let env = Env::for_cli();
                                let done = flow::decline_request(&env, &id, &instance).map_err(|e| e.to_string());
                                push(&live, &ctx, Event::Note(done.err().unwrap_or_default(), true));
                            });
                        }
                    });
                }
                RState::Interrupted => {
                    ui.label(format!("Проверка файла {name} прервана"));
                    if ui.add_enabled(!self.busy, egui::Button::new("Запустить заново")).clicked() {
                        self.load_models();
                        self.read_consent(r.file.clone(), Some(r.id.clone()));
                    }
                }
                _ => {
                    ui.label(format!("Идёт проверка файла {name}"));
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.phrase).hint_text("Например: Rust 1.85 вышел с редакцией 2024").desired_width(380.0));
            if ui.add_enabled(!self.busy && !self.phrase.trim().is_empty(), egui::Button::new("Проверить фразу")).clicked() {
                self.load_models();
                let text = self.phrase.clone();
                self.spawn(move |live, ctx| {
                    let r = engine().and_then(|(env, _)| flow::phrase_line(&env, &text));
                    push(&live, &ctx, Event::Phrase(r));
                });
            }
        });
        ui.horizontal(|ui| {
            ui.label("Или файл проекта (текст до 60 КБ):");
            if ui.add_enabled(!self.busy, egui::Button::new("Выбрать")).clicked() {
                self.load_models();
                self.spawn(|live, ctx| push(&live, &ctx, Event::Files(flow::project_files(&Env::for_cli()))));
            }
        });
    }

    fn pick_ui(&mut self, ui: &mut egui::Ui, files: Vec<PathBuf>) {
        let mut chosen = None;
        egui::ScrollArea::vertical().max_height(320.0).id_salt("facts-files").show(ui, |ui| {
            for f in &files {
                let shown = f.strip_prefix(&self.workspace).unwrap_or(f).display().to_string();
                if ui.add_enabled(!self.busy, egui::Button::new(shown).frame(false)).clicked() {
                    chosen = Some(f.clone());
                }
            }
        });
        let cancel = ui.button("Отмена").clicked();
        match (chosen, cancel) {
            (Some(f), _) => self.read_consent(f, None),
            (None, true) => {}
            (None, false) => self.screen = Screen::Pick(files),
        }
    }

    fn consent_ui(&mut self, ui: &mut egui::Ui, file: PathBuf, prepared: Prepared, request: Option<String>) {
        ui.label(intake::consent_text(&prepared, &self.model, flow::PROVIDER));
        self.model_ui(ui, true);
        let (send, cancel) = ui
            .horizontal(|ui| (primary_button(ui, !self.busy, "Отправить").clicked(), ui.add_enabled(!self.busy, egui::Button::new("Отмена")).clicked()))
            .inner;
        if send {
            self.extract(file, &prepared, request);
        } else if cancel {
            self.decline_own(request);
        } else {
            self.screen = Screen::Consent { file, prepared, request };
        }
    }

    fn lines_ui(&mut self, ui: &mut egui::Ui, source: Source, mut lines: Vec<Line>, request: Option<String>, sent: bool) {
        title(ui, "Что уйдёт в поиск");
        ui.label("Отмеченные строки уйдут в поиск как есть. Снимите галочку или поправьте строку.");
        for l in &mut lines {
            ui.horizontal(|ui| {
                ui.checkbox(&mut l.checked, "");
                ui.add(egui::TextEdit::singleline(&mut l.text).desired_width(520.0));
            });
            if let Some(note) = &l.note {
                ui.small(note.as_str());
            }
        }
        self.model_ui(ui, !sent);
        let (go, cancel) = ui
            .horizontal(|ui| (primary_button(ui, !self.busy && lines.iter().any(|l| l.checked), "Искать").clicked(), ui.add_enabled(!self.busy, egui::Button::new("Отмена")).clicked()))
            .inner;
        if go {
            self.check(source, lines, request, sent);
        } else if cancel {
            self.decline_own(request);
        } else {
            self.screen = Screen::Lines { source, lines, request, sent };
        }
    }

    fn report_ui(&mut self, ui: &mut egui::Ui, report: Report, error: Option<String>, request: Option<String>, mut picked: Vec<bool>) {
        ui.label(format!("Модель: {}", model_name(&report.model, report.measured)));
        match report.remaining_before {
            Some(n) => ui.label(format!("Бесплатных запросов до проверки: {n}")),
            None => ui.label("Остаток запросов поставщик не сообщил"),
        };
        ui.label(format!("Запросов к модели: {}", report.requests));
        if let Some(why) = &report.stopped {
            ui.colored_label(BAD, format!("Остановлено: {why}"));
        }
        if let Some(e) = &error {
            ui.colored_label(BAD, e.as_str());
        }
        for (i, f) in report.facts.iter().enumerate() {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if request.is_some() {
                    ui.checkbox(&mut picked[i], "передать");
                }
                ui.label(egui::RichText::new(format!("{}. {}", i + 1, f.claim)).strong());
            });
            ui.label(f.label.title());
            if let Label::Agrees { url, quote } | Label::Contradicts { url, quote } = &f.label {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Цитата: «{quote}»"));
                    if let Some(k) = report.link_number(url) {
                        if flow::web_link(url) {
                            ui.hyperlink_to(format!("[{k}]"), url);
                        } else {
                            ui.label(format!("[{k}]"));
                        }
                    }
                });
            }
            if let Some(line) = &f.line {
                ui.label(format!("Строка файла: {line}"));
            }
            if !f.search_errors.is_empty() {
                ui.label(format!("Поиск: {}", f.search_errors.join("; ")));
            }
        }
        ui.separator();
        ui.small(DISCLAIMER);
        let (copy, share, again) = ui
            .horizontal(|ui| {
                let copy = ui.button("Скопировать").clicked();
                let share = request.is_some() && ui.add_enabled(!self.busy && picked.iter().any(|p| *p), egui::Button::new("Передать в чат")).clicked();
                (copy, share, ui.button("Новая проверка").clicked())
            })
            .inner;
        if copy {
            self.ctx.copy_text(report.markdown());
        }
        if share && let Some(id) = request.clone() {
            let nums: Vec<usize> = picked.iter().enumerate().filter(|(_, p)| **p).map(|(i, _)| i + 1).collect();
            self.spawn(move |live, ctx| match request::share(&Env::for_cli(), &id, &nums) {
                Ok(_) => push(&live, &ctx, Event::Shared),
                Err(e) => push(&live, &ctx, Event::Note(e.to_string(), true)),
            });
        }
        if again {
            self.note = None;
        } else {
            self.screen = Screen::Report { report, error, request, picked };
        }
    }

    /// Ключ поиска и строка «О программе» на странице «Для опытных».
    pub(crate) fn expert_ui(&mut self, ui: &mut egui::Ui) {
        title(ui, "Ключ поиска (Parallel или Exa)");
        ui.label("Нужен для «Бум Бум». Хранится вместе с ключом OpenRouter.");
        ui.horizontal(|ui| {
            for s in [SearchService::Parallel, SearchService::Exa] {
                ui.radio_value(&mut self.key_service, s, service_name(s));
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).desired_width(420.0));
        if ui.add_enabled(!self.key_input.trim().is_empty(), egui::Button::new("Сохранить ключ поиска")).clicked() {
            let (service, key) = (self.key_service, std::mem::take(&mut self.key_input));
            let (live, ctx) = (self.live.clone(), self.ctx.clone());
            self.rt.spawn_blocking(move || {
                let note = match keystore::set_search_key(service, &key) {
                    Ok(()) => Event::KeyNote(format!("Ключ поиска сохранён: {}", service_name(service)), false),
                    Err(e) => Event::KeyNote(e.to_string(), true),
                };
                push(&live, &ctx, note);
                push(&live, &ctx, search_state());
            });
        }
        match &self.key_note {
            Some((text, error)) => {
                ui.colored_label(if *error { BAD } else { GOOD }, text);
            }
            None => {
                if let Some(s) = self.search_saved {
                    ui.label(format!("Ключ поиска сохранён: {}", service_name(s)));
                }
            }
        }
        ui.separator();
        ui.small(ABOUT);
    }
}

/// Итог своей заявки: номер отчёта — «готова», без номера — «ошибка». Своей идущей заявки больше нет.
/// Заявку, которую уже пометило другое окно, итог не трогает (только запись в журнал).
fn finish(env: &Env, live: &Arc<Mutex<Live>>, id: &str, instance: &str, report: Option<&str>) {
    if let Err(e) = flow::finish_request(env, id, instance, report) {
        eprintln!("Заявка {id}: состояние не записалось: {e}");
    }
    live.lock().unwrap().current = None;
}
