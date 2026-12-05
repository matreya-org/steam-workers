# Design draft: Steam Workers in Rust, one-click start, automatic free-model switching

Status: draft for independent review, 01.12.2026. Nothing below is built yet.

## What the owner asked for
1. The utility starts the coding application itself with the right settings. It never asks the user which model to use.
2. Free models by default, and the utility switches between them automatically.
3. Everything rewritten in Rust, for macOS, Windows and Linux.
4. Fewer manual steps, in the app and on the website.

## Today (Python version, v0.1.1)
- Python 3.9 program frozen with PyInstaller, tkinter window, MCP worker processes, launchers for OpenCode Desktop and Claude Code.
- The OpenRouter key sits in the system key store. Agents started by the launcher receive the real key in their environment, so the launcher refuses to start them unless the key has a spend limit of at most $0.5.
- The user picks a model in the advanced page; the simple page picks the first free model once at launch. No switching while the agent runs.

## Proposal
One Rust program `steam-workers` (GUI by default; subcommands `mcp <name>`, `ask`, `status`, `selftest`).

### 1. Local router with automatic model switching ("free-auto")
- The app runs a small HTTP server on `127.0.0.1` on a random port with a random bearer token created at each launch.
- It speaks the OpenAI chat-completions format (for OpenCode) and the Anthropic messages format (for Claude Code) and forwards to OpenRouter.
- The coding application is configured with one virtual model name, `free-auto`, and a base URL pointing at the local router. The router chooses the real model.
- Model chain: built from OpenRouter's model list, free models only (`:free` ids), text output, tool calling supported, ordered by a preference list then context size. Refreshed every 30 minutes.
- Switching rules: try the first model not on cooldown. On HTTP 429, 5xx, timeout, empty reply or "model unavailable" before any byte reaches the client, put that model on cooldown (for a model's 429 as long as Retry-After says, a few minutes otherwise; 6 hours after three bad replies in a row; an account-wide 429 pauses nothing and is returned to the client) and try the next one. Once a streamed reply has started it cannot be switched; if the stream breaks, the error goes to the client, whose retry lands on the next model.
- The router never sends a non-free model id upstream. Any request that names another model is rewritten to `free-auto` handling.
- The real API key lives only in the app process. The coding application gets the local token, which is useless outside this machine and this session. Because of that the "spend limit at most $0.5" requirement can become a recommendation instead of a blocker.
- Spend guard stays: the key's `usage` is compared with a baseline after requests and on exit; growth stops the router.

### 2. One-click launch
- Button "Open code tool": the app starts the router, writes a throwaway config for the coding application (isolated home, only the local provider, no autoupdate), starts it detached, and keeps the router alive while the app runs.
- OpenCode Desktop: config with a custom provider pointing at the router. Claude Code: environment variables `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` pointing at the router, all model aliases set to `free-auto`.
- Autostart option: when the app starts, start the router and the coding application.

### 3. Rust stack
- GUI: `eframe`/`egui`, dark theme, sidebar layout (Start, Documents, Code, Status, Advanced).
- HTTP client `ureq` (rustls), local server `tiny_http` with threads and chunked streaming, `serde_json`, `regex`, `keyring` (macOS Keychain, Windows Credential Manager, Linux Secret Service, file fallback), `opener`, `directories`, `anyhow`.
- Document helpers (the old "workers") and their MCP stdio server are ported to Rust with the same data folder layout `~/.steam-workers` so existing data keeps working.
- One executable per platform. On Windows the GUI-subsystem executable is also used for the MCP child process (standard handles are inherited from the parent).

### 4. Build and release
- GitHub Actions matrix: windows-latest, macos-latest (Apple Silicon), ubuntu-22.04. `cargo build --release`, macOS `.app` bundle assembled by script and zipped with `ditto`, Linux tar.gz, Windows zip. Smoke tests on the built binaries (router fallback against a fake upstream, MCP handshake, GUI starts under `xvfb` on Linux).
- Tag-only draft release with checksums and provenance attestation, as today.

### 5. Fewer manual steps
- Website: download buttons per platform with direct file links; one-line instructions; technical text collapsed.
- App: key entry is the only mandatory manual step. Later option: sign in with OpenRouter (OAuth PKCE) so even the key is not pasted by hand.

### 6. Phases
P1 core (data folder, key store, OpenRouter client, guards), router with switching, launcher for OpenCode Desktop and Claude Code, command line. P2 GUI. P3 helpers and MCP. P4 packaging, CI, release, website. P5 remove the Python code.

## Known risks (author's view)
- A coding agent mid-task may not tolerate a model change between requests (different tool-call behaviour).
- Free models differ in tool-calling quality; some "support tools" in the list but fail in practice.
- The streaming passthrough is the most complicated part to get right.
- The router makes the app a long-running process; closing the window ends the router and breaks the coding application's connection.
- No code signing yet.

## Questions for reviewers
1. Is the router design sound? What breaks for OpenCode and Claude Code (streaming, tool calls, retries, auth, model names)?
2. Is the security model right: local token, key only in the app, free-only rewriting, spend guard?
3. Is `egui` plus `tiny_http` plus `ureq` a good choice, or is something simpler or safer better?
4. What is missing for an engineer to build phase 1 without guessing?
