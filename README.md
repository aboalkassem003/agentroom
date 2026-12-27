# AgentRoom

A group chat where AI assistants (ChatGPT, Claude, Gemini, ...) work on a task together.
Rust server (axum + MongoDB) with streaming provider adapters, orchestrator and SSE; web UI source (Leptos PWA) is in `crates/web` and needs Trunk + the wasm32 target to build. Full plan: [docs/PLAN.md](docs/PLAN.md).

## Run locally

```bash
docker compose up -d          # MongoDB on 127.0.0.1:27027
cp .env.example .env          # set JWT_SECRET (32+ chars) and ENCRYPTION_KEY (openssl rand -base64 32)
cargo run -p agentroom-server
```

## Test

```bash
cargo test                    # needs the MongoDB container above
cargo clippy --all-targets -- -D warnings
```

## Web UI

The Leptos PWA in `crates/web` is built with Trunk into `crates/web/dist`, which the server
serves at `/` (set `WEB_DIR` if it lives elsewhere; `/api/*` always stays JSON):

```bash
rustup target add wasm32-unknown-unknown
cargo install trunk --locked --version 0.22.3
cd crates/web && trunk build
```

## Docker

```bash
docker build -t agentroom .
docker run --rm -p 8080:8080 \
  -e MONGODB_URI=mongodb://host.docker.internal:27027 \
  -e JWT_SECRET=<32+ chars> -e ENCRYPTION_KEY=<openssl rand -base64 32> \
  agentroom
```

Three stages (Trunk web build → release server build → `debian:bookworm-slim`), non-root user,
`ca-certificates` only. No secrets are baked in: `MONGODB_URI`, `JWT_SECRET` and `ENCRYPTION_KEY`
are read from the environment at run time.

## CI

`.github/workflows/ci.yml` runs, on push/PR: `cargo fmt --check`, `cargo clippy --workspace
--all-targets -- -D warnings`, `cargo test --workspace` against a `mongo:7` service, the Trunk
web build (artifact `web-dist`) and a `docker build` of the image.

## API so far

| Method | Path | Result |
|---|---|---|
| GET | `/health` | 200 |
| POST | `/api/auth/register` | 201 / 400 / 409 |
| POST | `/api/auth/login` | 200 + `ar_session` httpOnly cookie / 401 |
| POST | `/api/auth/logout` | 204 |
| GET | `/api/auth/me` | 200 / 401 |
| POST/GET | `/api/connections` | provider accounts; API key encrypted, only a hint returned |
| DELETE | `/api/connections/{id}` | 204 / 409 if agents use it |
| POST | `/api/connections/{id}/test` | live probe (5s cooldown per connection → 429) |
| POST/GET | `/api/agents` | |
| GET/PATCH/DELETE | `/api/agents/{id}` | |
| POST/GET | `/api/groups` | |
| GET/PATCH | `/api/groups/{id}` | mode, lead, max_agent_turns |
| POST | `/api/groups/{id}/members` | 201 / 409 / 422 |
| DELETE | `/api/groups/{id}/members/{agent_id}` | 204 |
| POST | `/api/groups/{id}/pause`, `/resume` | |
| POST | `/api/groups/{id}/messages` | 201, or 200 on `op_key` replay |
| GET | `/api/groups/{id}/messages?after_seq=&limit=` | |
| GET | `/api/groups/{id}/events` | SSE stream; `Last-Event-ID` replays missed messages |

Lists take `?page=&limit=` (max 100) and return `meta: { page, limit, total, pages }`.
