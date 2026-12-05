//! Отчёт «Бум Бум»: сохранение в данных программы, чтение по номеру, текст для человека.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::env::Env;
use super::prompt::Label;

/// Подпись под каждым отчётом.
pub const DISCLAIMER: &str = "Метка значит „так написано на найденной странице“, а не „это правда“; страница могла быть написана, чтобы обмануть проверку.";

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum Source {
    Phrase,
    File { name: String },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Fact {
    pub claim: String,
    pub line: Option<String>,
    pub label: Label,
    /// Адреса найденных страниц по порядку выдачи.
    pub pages: Vec<String>,
    /// Почему поиск не дал страниц: строки без ключа и без адресов. В текст для чата не идут.
    #[serde(default)]
    pub search_errors: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Report {
    /// 16 знаков `[0-9a-f]`, он же имя файла.
    pub id: String,
    pub created: String,
    pub source: Source,
    pub model: String,
    /// Модель та, на которой «Бум Бум» измерен.
    pub measured: bool,
    pub facts: Vec<Fact>,
    /// Бесплатных запросов на сегодня до проверки; `None` — поставщик не сообщил.
    pub remaining_before: Option<u64>,
    /// Сколько раз вызвана модель.
    pub requests: u32,
    /// Почему ход остановлен раньше времени.
    pub stopped: Option<String>,
}

/// Ровно 16 знаков `[0-9a-f]`: такой номер не выводит из папки отчётов.
pub fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn reports_dir(env: &Env) -> PathBuf {
    env.data_dir.join("facts").join("reports")
}

/// Одна строка: управляющие символы (переводы строк тоже) — пробелы.
fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

impl Report {
    /// Во временный файл рядом и `rename`.
    pub fn save(&self, env: &Env) -> anyhow::Result<()> {
        anyhow::ensure!(valid_id(&self.id), "неверный номер отчёта");
        let dir = reports_dir(env);
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("{}.json.tmp", self.id));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, dir.join(format!("{}.json", self.id)))?;
        Ok(())
    }

    /// Неверный номер отклоняется до обращения к диску.
    pub fn load(env: &Env, id: &str) -> anyhow::Result<Report> {
        anyhow::ensure!(valid_id(id), "неверный номер отчёта");
        let raw = std::fs::read(reports_dir(env).join(format!("{id}.json")))?;
        let report: Report = serde_json::from_slice(&raw)?;
        anyhow::ensure!(report.id == id, "номер внутри отчёта не совпадает с именем файла");
        Ok(report)
    }

    /// Все адреса отчёта без повторов по порядку утверждений; номер ссылки `[k]` — место в этом списке с 1.
    pub fn links(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for f in &self.facts {
            let label_url = match &f.label {
                Label::Agrees { url, .. } | Label::Contradicts { url, .. } => Some(url.as_str()),
                _ => None,
            };
            for u in f.pages.iter().map(String::as_str).chain(label_url) {
                if !out.contains(&u) {
                    out.push(u);
                }
            }
        }
        out
    }

    /// Номер ссылки `[k]` адреса в этом отчёте.
    pub fn link_number(&self, url: &str) -> Option<usize> {
        self.links().iter().position(|u| *u == url).map(|i| i + 1)
    }

    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let source = match &self.source {
            Source::Phrase => "фраза".to_string(),
            Source::File { name } => format!("файл {}", one_line(name)),
        };
        out.push_str(&format!("Бум Бум: {source}\n"));
        let measured = if self.measured { "" } else { " — модель не измерена" };
        out.push_str(&format!("Модель: {}{measured}\n", one_line(&self.model)));
        match self.remaining_before {
            Some(n) => out.push_str(&format!("Бесплатных запросов до проверки: {n}; запросов к модели: {}\n", self.requests)),
            None => out.push_str(&format!("остаток бесплатных запросов неизвестен; запросов к модели: {}\n", self.requests)),
        }
        if let Some(why) = &self.stopped {
            out.push_str(&format!("остановлено: {}\n", one_line(why)));
        }
        out.push('\n');
        for (i, f) in self.facts.iter().enumerate() {
            out.push_str(&format!("{}. {} — {}", i + 1, one_line(&f.claim), one_line(&f.label.title())));
            if let Label::Agrees { url, quote } | Label::Contradicts { url, quote } = &f.label {
                out.push_str(&format!(": «{}»", one_line(quote)));
                if let Some(k) = self.link_number(url) {
                    out.push_str(&format!(" [{k}]"));
                }
            }
            if !f.search_errors.is_empty() {
                let why: Vec<String> = f.search_errors.iter().map(|e| one_line(e)).collect();
                out.push_str(&format!("; поиск: {}", why.join("; ")));
            }
            if let Some(line) = &f.line {
                out.push_str(&format!("; строка файла: «{}»", one_line(line)));
            }
            out.push('\n');
        }
        let links = self.links();
        if !links.is_empty() {
            out.push_str("\nСсылки:\n");
            for (k, u) in links.iter().enumerate() {
                out.push_str(&format!("[{}] {}\n", k + 1, one_line(u)));
            }
        }
        out.push('\n');
        out.push_str(DISCLAIMER);
        out
    }
}
