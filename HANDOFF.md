# AgentRoom — handoff for the next agent

> Read this file first, then `docs/PLAN.md` (full plan, in Egyptian Arabic with English terms).
> State as of 26 Dec 2026.

## 1. What this is

AgentRoom: a group chat where AI assistants (ChatGPT, Claude, Gemini, any OpenAI-compatible API)
work on a task together. The user creates a group, adds agents (each = a provider connection +
model + role + system prompt), posts a task, watches the agents reply under server-enforced turn
rules, and can pause or jump in. Used on **laptop and phone**: the UI is a Rust (Leptos) PWA
served by the same Rust server.

The project started as a Node.js + React plan and was **rewritten in Rust** at the user's request.
No Node code exists. Don't reintroduce JS frameworks.

## 2. About the user and how to work with them

- Backend intern (Node/Express/Mongo background, learning Rust), Math & CS student.
- **Reply in Egyptian Arabic.** Keep all code, identifiers, paths, commit messages, log output and
  technical terms (middleware, endpoint, index, payload...) in English. Code comments in English.
- They want the *why* behind each choice and its trade-off, not only the code.
- **Never download or install anything without asking first** (cargo install, prebuilt binaries,
  new crates, rustup targets, docker images). Say what it is, its size and why, then wait.
  Work with crates already in `Cargo.lock` is fine.
- Ask before: adding a crate, changing the response envelope, touching auth.
- Small reviewable diffs. Don't reformat untouched files. No commits unless asked.
- Never claim something works without running it and showing the real output.
- Their auto-mode rules deny `curl`, `rm -rf`, `sudo`, reading `.env`. Don't route around them.

## 3. Status

| Phase | State |
|---|---|
| 0 — foundation: config, errors, Mongo, auth, rate limit | ✅ done, tested |
| 1 — connections (encrypted keys), agents, groups, members, messages | ✅ done, tested |
| 2 — web UI (Leptos CSR PWA) | ✅ compiles and is served by the server (`trunk build` → `crates/web/dist`); not yet tested in a browser, still polls |
| 3 — providers + orchestrator (agents actually reply) | ✅ done, tested |
| 4 — SSE streaming | ✅ backend done, tested; web UI still polls |
| 5 — external agents with tokens (optional) | ⬜ |
| 6 — deploy (Docker → Render, Atlas M0) | 🟡 `Dockerfile` + `.github/workflows/ci.yml` written, never executed (no Docker/GitHub here); deploy not started |

Last run: `cargo test --workspace` → **84 passed** (lib 30, agents 12, auth 11, phase1 18, providers 11, rate_limit 2).
`cargo clippy --workspace --all-targets -- -D warnings` → clean. Commits follow Conventional Commits (see `git log`). Attempt 3 report: `agentroom-report-3.md` (in the task attachments, not in this repo).
Still open: Phase 2 browser test (no browser here), Phase 5, Phase 6 deploy; `data-wasm-opt="0"` in `crates/web/index.html` skips binaryen's optional size pass; SSRF on user-supplied base_url remains a documented personal-use risk.

## 4. Run and test

```bash
docker compose up -d                  # MongoDB 7 on 127.0.0.1:27027 (container agentroom-mongo)
cp .env.example .env                  # set JWT_SECRET (32+ chars) and ENCRYPTION_KEY
openssl rand -base64 32               # value for ENCRYPTION_KEY
cargo test                            # needs the Mongo container; each test uses its own DB
cargo run -p agentroom-server         # http://localhost:8080
```

`Cargo.toml` has `default-members = [shared, server]`: root `cargo build/test` skips `crates/web`
(it targets wasm and is built with `trunk build` inside `crates/web`).

## 5. Architecture rules (keep them)

- `routes.rs` wiring only · `handlers/` = controllers (extract, call service, respond; never touch
  the DB) · `services/` = business rules + authorization, the only code that queries Mongo, never
  sees Request/Response · `models/` = Mongo documents.
- One `AppError` enum; `impl IntoResponse for AppError` is the only place mapping to status +
  envelope. Internal errors are logged with the request id and sent as a generic message.
- Envelope: `{ success: true, data }`, lists add `meta: { page, limit, total, pages }`,
  errors `{ success: false, error: { code, message, details? } }`.
- Input: `ValidJson<T>` / `ValidQuery<T>` extractors (serde `deny_unknown_fields` + validator).
  Ids parsed with `ids::parse` → 400. Ownership: missing → 404, someone else's → 403.
- Concurrency-sensitive writes are single conditional updates (seq `$inc`, member add with
  `$ne` + size check, unique indexes for email / agent name / op_key). Never check-then-write.
- DTOs live in `crates/shared` and are used by both server and web.

## 6. Gotchas already hit (save yourself the time)

- `jsonwebtoken` 12: `EncodingKey/DecodingKey::from_secret` return `Result`; the crate needs the
  `rust_crypto` feature (default features off).
- `tower_governor`: default features pull tonic/gRPC; we use `default-features = false, features = ["axum"]`.
  In-process tests have no peer IP: our `ClientIp` key extractor falls back to `0.0.0.0`, and the
  test config sets huge limits (rate_limit.rs tests tighten them).
- axum 0.8 path syntax is `/{id}`, not `/:id`.
- `CookieJar::remove` only emits a removal when the request carried the cookie; logout adds an
  expired cookie explicitly.
- `aes-gcm` 0.11 API: `Nonce::generate()`, `Nonce::try_from(&[u8])`.
- The TestApp harness (`tests/common/mod.rs`) builds the real router with `build_app`, so tests run
  exactly what production runs. `spawn_with(|cfg| ...)` adjusts config per test.

## 7. Open questions for the user

1. They want to connect "انستنكت، هايف، ميوز" (Instinct? Hive? Muse?). Unknown services: ask for the
   name/site of each before writing adapters. If they offer an OpenAI-compatible API, the existing
   `openai_compatible` provider kind covers them with no new code.
2. Trunk: install from a prebuilt release (small) or keep Phase 2 parked? Needs their yes.
3. HTTP client for providers (Phase 3 adapters) needs a new crate (e.g. `reqwest` with rustls).
   Needs their yes.

## 8. Next step (what was proposed, waiting for a yes)

Phase 3 part that needs **no downloads**:
- `orchestrator/routing.rs`: pure function deciding which agents get a message as work
  (never the author itself; `mention_only`: mentioned members; `lead_review`: user → lead (+mentioned),
  lead → mentioned, others → lead). Unit tests.
- `services::messages::post_agent_message`: one conditional `find_one_and_update` on the group with
  `{ paused: false, agent_turns_since_human: { $lt: max_agent_turns } }` and
  `$inc { last_seq: 1, agent_turns_since_human: 1 }`; on no match → `409 GROUP_PAUSED` or
  `409 TURN_LIMIT_REACHED` (add these codes to `AppError`). `op_key = agent:group:trigger_seq`.
- Integration tests: turn limit holds under parallel agent posts; pause blocks agents but not the
  user; a user message resets the counter.
Stop after that and report with the real `cargo test` output.

## 9. Ready-to-paste prompt for an agent

```
You are continuing AgentRoom, a Rust (axum + MongoDB + Leptos PWA) group chat for AI agents.
Read HANDOFF.md, then docs/PLAN.md, then skim crates/server/src before changing anything.
Talk to me in Egyptian Arabic; keep code and technical terms in English.

Rules: do not download or install anything without asking me first (crates, tools, binaries).
Ask before adding a crate, changing the response envelope, or touching auth. Keep the layer rules
in HANDOFF.md section 5. Small diffs, no commits unless I ask. Never claim something works
without showing the real command output.

Task: implement section 8 of HANDOFF.md (orchestrator routing rules + atomic agent turn limit)
using only crates already in Cargo.lock, with the listed tests. Start with
`docker compose up -d` and `cargo test` to confirm the 45 existing tests pass. When done, run
`cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`, paste the output,
list what is not done, and stop.
```
