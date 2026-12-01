//! Сквозная проверка: настоящая программа, подложной OpenRouter, воркер с материалами, MCP по stdio.
use axum::{routing::{get, post}, Json, Router};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_steam-workers");

async fn fake_upstream() -> u16 {
    let app = Router::new()
        .route("/key", get(|| async { Json(json!({"data": {"label": "t", "limit": 0.5, "usage": 0.0, "free_model_daily_requests": {"remaining": 50}}})) }))
        .route("/models", get(|| async {
            Json(json!({"data": [{"id": "test/model-a:free", "pricing": {"prompt": "0", "completion": "0"}, "context_length": 100000,
                "architecture": {"output_modalities": ["text"]}, "supported_parameters": ["tools"]}]}))
        }))
        .route("/chat/completions", post(|Json(v): Json<Value>| async move {
            assert_eq!(v["model"], "test/model-a:free");
            let prompt = v["messages"][0]["content"].as_str().unwrap().to_string();
            assert!(prompt.contains("Role instructions") && prompt.contains("=== doc.md ==="), "роль и материал должны быть в запросе");
            let content = r#"{"answer":"Цена 42 рубля","dont_know":false,"claims":[{"claim":"цена 42","evidence":"Цена составляет 42 рубля","from_memory":false,"confidence":0.9},{"claim":"выдумка","evidence":null,"from_memory":true,"confidence":0.2}]}"#;
            Json(json!({"model": "test/model-a:free", "choices": [{"message": {"content": content}, "finish_reason": "stop"}], "usage": {"completion_tokens": 20}}))
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    port
}

fn cmd(home: &std::path::Path, port: u16) -> Command {
    let mut c = Command::new(BIN);
    c.env("STEAMWORKERS_HOME", home).env("STEAMWORKERS_KEYSTORE", "file").env("STEAMWORKERS_UPSTREAM", format!("http://127.0.0.1:{}", port))
        .env("STEAMWORKERS_PAUSE_MS", "0").env("STEAMWORKERS_ANTIGRAVITY_CFG", home.join("none.json"));
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_create_ask_and_mcp_roundtrip() {
    let port = fake_upstream().await;
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("key"), "sk-or-v1-testtesttesttesttesttesttesttesttest").unwrap();
    let h = home.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        // создание воркера и материал
        let o = cmd(&h, port).args(["worker", "create", "reader-test", "--role", "reader", "--target", "opencode", "--target", "claude"]).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        std::fs::write(h.join("public_materials/reader-test/doc.md"), "Цена составляет 42 рубля\nв месяц.").unwrap();
        let o = cmd(&h, port).args(["worker", "list"]).output().unwrap();
        assert!(String::from_utf8_lossy(&o.stdout).contains("reader-test · подключён: claude, opencode"));

        // MCP по stdio
        let mut child = cmd(&h, port).args(["mcp", "reader-test"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut rpc = |m: Value| -> Value {
            writeln!(stdin, "{}", m).unwrap();
            if m.get("id").is_none() {
                return Value::Null; // уведомление: ответа нет
            }
            let mut line = String::new();
            out.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        };
        let r = rpc(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "worker-reader-test");
        rpc(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        let r = rpc(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        assert_eq!(r["result"]["tools"][0]["name"], "ask_reader_test");
        let r = rpc(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ask_reader_test", "arguments": {"question": "Сколько стоит?"}}}));
        assert_eq!(r["result"]["isError"], false, "{}", r);
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("[НЕДОВЕРЕННЫЙ ТЕКСТ") && text.contains("Цена 42 рубля"));
        assert!(text.contains("| цена 42 | да |") && text.contains("| выдумка | нет |"), "подтверждение цитатой считается по материалу: {}", text);
        assert!(text.contains("Утверждений без подтверждения текстом: 1 из 2"));
        // охрана: e-mail в вопросе отклоняется до сети
        let r = rpc(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "ask_reader_test", "arguments": {"question": "напиши a.b@example.com"}}}));
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().starts_with("Отказ воркера:"));
        let r = rpc(json!({"jsonrpc": "2.0", "id": 5, "method": "nope"}));
        assert_eq!(r["error"]["code"], -32601);
        drop(stdin);
        let _ = child.wait();

        // отчёт сохранён, журнал и состояние записаны
        assert!(std::fs::read_dir(h.join("reports")).unwrap().count() == 1);
        let ledger = std::fs::read_to_string(h.join("ledger.jsonl")).unwrap();
        assert!(ledger.contains("test/model-a:free") && ledger.contains("\"job\":\"reader-test\""));
        let st: Value = serde_json::from_str(&std::fs::read_to_string(h.join("state.json")).unwrap()).unwrap();
        assert_eq!(st["count"], 1);
        assert_eq!(st["halt"], false);

        // настройки для программ для кода
        let o = cmd(&h, port).args(["worker", "delete", "reader-test"]).output().unwrap();
        assert!(o.status.success());
        assert!(!h.join("workers/reader-test").exists());
    })
    .await
    .unwrap();
}
