# Rust rewrite, phase 1 specification (01.12.2026)

Replaces the open questions of `rust-rewrite-design.md`. Two independent EGM reviews (design and implementation readiness) and a traffic capture of the real clients drove the decisions below.

## 0. Decisions that changed after review
1. **The key limit stays mandatory for agents.** A coding agent runs as the same OS user and can read the key store, so "the key lives only in the app" is false. The router adds defence in depth, not a replacement. Agents are launched only if the key's own limit is at most $0.5 (checked with `GET /api/v1/key`).
2. **The spend check is an alarm, the server-side limit is the cap.**
3. **No manual key creation:** "Sign in with OpenRouter" (OAuth PKCE, localhost callback on any port, `limit=0.5` and `key_label=Steam Workers` prefilled; the user may change the form, so the limit is verified after the exchange). Pasting a key stays as the fallback.
4. **Stack:** `tokio` + `axum` + `reqwest` (rustls) for the router; blocking `reqwest` for one-shot calls; `eframe/egui` for the window (phase 2). `tiny_http`/`ureq` rejected: weak streaming and cancellation.
5. **Free means priced at zero** in `/api/v1/models` (`pricing.prompt == "0"` and `pricing.completion == "0"`), not just the `:free` suffix.

## 1. Captured client traffic (stub server, 01.12.2026)
| Client | Request | Notes |
|---|---|---|
| OpenCode CLI 2.4.3 | `POST /v1/chat/completions`, `Authorization: Bearer`, `stream: true`, `stream_options: {include_usage: true}`, `max_completion_tokens: 32000`, 12 tools | A second small request (title) carries `reasoning_effort` and no tools. Extra headers `x-opencode-*`, `traceparent`, `b3`. |
| Claude Code 2.1.325 | `POST /v1/messages?beta=true`, `Authorization: Bearer`, `stream: true`, `max_tokens: 32000`, 12 tools | Body fields: `context_management, max_tokens, messages, metadata, model, output_config, stream, system, thinking, tools`. Headers `anthropic-beta`, `anthropic-version`, `x-app`, `x-claude-code-session-id`. With `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` no `count_tokens` and no models call were seen for a one-word prompt. |

Verified OpenCode config (accepted, run completed):
```json
{"$schema":"https://opencode.ai/config.json","model":"steamworkers/free-auto","small_model":"steamworkers/free-auto","enabled_providers":["steamworkers"],
 "providers":{"steamworkers":{"name":"Steam Workers","package":"@ai-sdk/openai-compatible",
   "settings":{"baseURL":"http://127.0.0.1:PORT/v1","apiKey":"<local token>"},"models":{"free-auto":{"name":"Free (auto)"}}}}}
```
Claude Code environment: `ANTHROPIC_BASE_URL=http://127.0.0.1:PORT`, `ANTHROPIC_AUTH_TOKEN=<local token>`, `ANTHROPIC_API_KEY=""`, every model alias set to `free-auto`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, `DISABLE_AUTOUPDATER=1`, own `CLAUDE_CONFIG_DIR`.

## 2. Router wire contract
Listens on `127.0.0.1:<stable port per session>`; token from the OS random source (32 bytes, base64url).
| Route | Upstream | Request rewriting | Response |
|---|---|---|---|
| `POST /v1/chat/completions` | `https://openrouter.ai/api/v1/chat/completions` | Rebuild body from allowlist: `messages, tools, tool_choice, stream, stream_options, temperature, top_p, max_tokens, max_completion_tokens, stop, response_format, reasoning_effort, parallel_tool_calls`. Set `model` to the chosen chain model. Drop `models, provider, plugins, transforms, route`. | Stream passthrough (SSE) or JSON. |
| `POST /v1/messages` (any query) | `https://openrouter.ai/api/v1/messages` | Allowlist: `messages, system, tools, tool_choice, stream, max_tokens, temperature, top_p, stop_sequences, thinking, metadata`. Drop server tools (any tool with a `type` other than a plain function), `context_management`, `output_config`, `plugins`, `provider`. Set `model`. Keep `anthropic-version`; drop `anthropic-beta` values the upstream rejects (log, do not fail). | Stream passthrough or JSON. |
| `GET /v1/models` | local | none | `{"object":"list","data":[{"id":"free-auto"}]}` |
| anything else | none | none | 404 `{"error":{"message":"not available"}}` |
Common rules: accept the token as `Authorization: Bearer` or `x-api-key`; require `Host` to be `127.0.0.1:PORT` or `localhost:PORT`; reject any request that has an `Origin` header; send no CORS headers; the upstream gets `Authorization: Bearer <real key>`, `X-Title: Steam Workers`, `Content-Type`, nothing else from the client.

## 3. Model chain, switching and quota
- Chain source: `GET /api/v1/models`; keep models with price zero, output modality `text`, `supported_parameters` containing `tools`, context at least 32768; exclude ids containing `lyria` or `lfm-3-1.7b`; order: preferred list first (nemotron-3-ultra, particle-1, nemotron-3.5-super-vl, ernie-5.5-flash-preview, gemma-4-31b), then by context descending; `openrouter/free` last. If the refresh fails keep the last good chain (cached in `chain.json`).
- Before a request read `free_model_daily_requests.remaining` from `/api/v1/key` (cached 60 s). If 0: answer 429 with a clear message and do not cascade.
- Failover (before the first content byte reaches the client): HTTP 429 from a provider, 5xx, connect or first-byte timeout (60 s), empty body, or an SSE stream whose first event is an error. A 429 naming a provider cools that model for its Retry-After (10 s to 30 min, 5 min if absent); an unexplained 429 cools it for its Retry-After (same bounds, 1 min if absent); three bad replies in a row for 6 h. An account-wide 429 (no provider named, and a header `x-ratelimit-remaining`, `error_type` `rate_limit_exceeded` or free-tier text) stops the cascade and pauses nothing; the daily counter is re-read. A 429 carried inside a 200 answer or stream is treated the same way. Maximum 4 attempts per request.
- Streaming rule: buffer upstream bytes until the first content event is complete, then forward everything. After that no switching; a broken stream is closed with an error event. Client disconnect cancels the upstream request. Idle timeout between chunks 120 s.
- State in `state.json` (same keys as the Python version: `day, count, cooldown{model:epoch}, fails{model:n}, usage_baseline, halt`), updated under a file lock; unknown keys are preserved; a corrupt file is moved to `state.json.bad` and a fresh one started.

## 4. Process model
- `steam-workers launch <opencode|claude>` (and the window button in phase 2): starts the router in the same process, writes the throwaway config, starts the coding application detached, then keeps running (router alive) until the application exits, waits 45 s, compares the key `usage` with the baseline and exits; growth sets `halt`.
- The window (phase 2) owns the router; closing the window with a coding application running asks for confirmation.
- Single-instance check for OpenCode Desktop as in Python (refuse if already running).
- Refusals and exit codes: 0 ok, 2 refused by a guard (message printed), 3 network, 4 missing program, 5 halted.

## 5. Crates (Cargo.toml, edition 2021)
`tokio` (rt-multi-thread, macros, signal), `axum`, `reqwest` (rustls-tls, stream, json, blocking), `futures-util`, `serde`, `serde_json`, `regex`, `directories`, `keyring` (apple-native, windows-native, sync-secret-service, crypto-rust) with a file fallback, `clap` (derive), `anyhow`, `thiserror`, `rand`, `sha2`, `base64`, `fs2` (file lock), `opener`, `tempfile` (tests). Phase 2 adds `eframe`.
Module tree: `main, cli, paths, state, keystore, guards, openrouter, chain, router, launch (opencode, claude), oauth, errors`.

## 6. Data folder compatibility (`~/.steam-workers`, `STEAMWORKERS_HOME`, `STEAMWORKERS_KEYSTORE=file` honoured)
`state.json`, `ledger.jsonl` (one JSON per attempt: ts, job, model, http, ok, seconds, tokens), `settings.json` (`consent_public, autostart_ide, ide`), `blocklist.txt`, `key` (file fallback, mode 0600), `workers/<name>/worker.json`, `public_materials/<name>/`, `reports/`, `agent/` (isolated home and configs). Reads and writes unchanged keys.

## 7. Test matrix (fake upstream is an in-process axum server; upstream base URL is injectable; clock is injectable)
| Case | Expected |
|---|---|
| first model 429, second ok | client gets the second model's reply; first on cooldown as in section above |
| first model 5xx / connect timeout / empty body / in-stream error first event | next model |
| all models fail | 502 with a plain message, nothing cascades beyond 4 attempts |
| account-wide 429 | one attempt, clear 429 to the client |
| stream breaks after first content | stream closed with an error event, no switch |
| client disconnects mid-stream | upstream request cancelled |
| body names a paid model or carries `models`/`provider`/`plugins` | stripped or rewritten, upstream never sees them |
| token missing or wrong, `Origin` present, bad `Host` | 401 / 403 / 403 |
| cooldown expiry (injected clock) | model usable again |
| key limit above $0.5 or missing | launch refuses with exit code 2 |
| `STEAMWORKERS_HOME` data from the Python version | read without loss |
Python `selftest.py` mapping: guards, chain, state, key store, config generation, status texts keep their cases as Rust unit tests.

## 8. Phase 1 done when
`cargo test` passes on macOS, Windows and Linux in CI; `steam-workers launch opencode` and `steam-workers launch claude` start the real applications against the router in a manual run on macOS with a free key; the traffic of those runs shows model switching in the ledger when a model is forced to fail.
