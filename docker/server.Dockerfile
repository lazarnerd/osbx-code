# syntax=docker/dockerfile:1.7
# Multi-stage host deployment image for osbx-code-server.
# Builds the React/Vite frontend with Bun, compiles osbx-code-server with Rust,
# and packages a slim Debian Bookworm runtime with static assets, SQL migrations,
# and a configurable FastEmbed local model cache directory.

ARG BUN_VERSION=1
ARG RUST_VERSION=1

# ---------------------------------------------------------------------------
# Stage 1: Build Frontend Static Bundle (web/dist)
# ---------------------------------------------------------------------------
FROM oven/bun:${BUN_VERSION} AS web-builder

WORKDIR /src/web

COPY web/package.json web/bun.lock* ./
RUN bun install --frozen-lockfile || bun install

COPY web/ ./
RUN bun run build

# ---------------------------------------------------------------------------
# Stage 2: Build Rust Host Server (osbx-code-server)
# ---------------------------------------------------------------------------
FROM rust:${RUST_VERSION}-bookworm AS server-builder

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        cmake \
        g++ \
        libssl-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src

COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
COPY migrations ./migrations

RUN cargo build --release --locked --bin osbx-code-server \
    || cargo build --release --bin osbx-code-server

# ---------------------------------------------------------------------------
# Stage 3: Minimal Debian Bookworm Runtime
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        git \
        libgcc-s1 \
        libssl3 \
        libstdc++6 \
    && rm -rf /var/lib/apt/lists/*

ARG FASTEMBED_CACHE_DIR=/var/lib/osbx-code/fastembed

ENV OSBX_CODE_BIND_ADDR=0.0.0.0:4100 \
    OSBX_CODE_STATIC_DIR=/app/web/dist \
    OSBX_CODE_MIGRATIONS_DIR=/app/migrations \
    FASTEMBED_CACHE_DIR=${FASTEMBED_CACHE_DIR} \
    RUST_LOG=info,osbx_code_server=info

RUN groupadd --system osbx \
    && useradd --system --gid osbx --home-dir /var/lib/osbx-code --shell /usr/sbin/nologin osbx \
    && mkdir -p /app/web/dist /app/migrations "${FASTEMBED_CACHE_DIR}" \
    && chown -R osbx:osbx /app /var/lib/osbx-code

WORKDIR /app

COPY --from=server-builder --chmod=0755 /src/target/release/osbx-code-server /usr/local/bin/osbx-code-server
COPY --from=web-builder /src/web/dist /app/web/dist
COPY migrations /app/migrations

USER osbx

EXPOSE 4100

HEALTHCHECK --interval=15s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS http://127.0.0.1:4100/healthz >/dev/null || curl -fsS http://127.0.0.1:4100/api/v1/health >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/osbx-code-server"]
