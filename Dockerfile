# AgentRoom — API server + web UI in one small image.
#
#   docker build -t agentroom .
#   docker run --rm -p 8080:8080 \
#     -e MONGODB_URI=mongodb://host.docker.internal:27027 \
#     -e JWT_SECRET=... -e ENCRYPTION_KEY=... \
#     agentroom
#
# No secrets are baked into the image: MONGODB_URI, JWT_SECRET and ENCRYPTION_KEY
# are required at runtime (see .env.example). The browser app and the API share the
# same origin, so the session cookie and the SSE stream work without CORS.

# syntax=docker/dockerfile:1

# ---- 1. Web UI: Leptos CSR → WebAssembly + static assets, built by Trunk ----------
FROM rust:1-bookworm AS web
WORKDIR /src
# Trunk 0.22.3 (MSRV 1.96.1) is compiled from source: the prebuilt release binary
# needs glibc 2.39 and bookworm ships 2.36.
RUN rustup target add wasm32-unknown-unknown \
 && cargo install trunk --locked --version 0.22.3
COPY . .
WORKDIR /src/crates/web
# Trunk.toml: target = index.html, dist = dist, release = true.
RUN trunk build

# ---- 2. API server (axum + MongoDB driver) ----------------------------------------
FROM rust:1-bookworm AS server
WORKDIR /src
# The MongoDB driver pulls aws-lc-rs (via rustls); its -sys crate needs CMake.
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake \
 && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --locked --release -p agentroom-server --bin agentroom-server

# ---- 3. Runtime -------------------------------------------------------------------
FROM debian:bookworm-slim
# ca-certificates: TLS to the LLM providers. Nothing else is needed at runtime.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin agentroom
COPY --from=server /src/target/release/agentroom-server /usr/local/bin/agentroom-server
COPY --from=web /src/crates/web/dist /app/web

ENV BIND_ADDR=0.0.0.0:8080 \
    WEB_DIR=/app/web \
    APP_ENV=production \
    RUST_LOG=info,agentroom_server=info

USER 10001
EXPOSE 8080
CMD ["agentroom-server"]
