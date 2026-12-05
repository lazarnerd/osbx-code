# osbx-code

**Self-hosted web control plane and lightweight sandbox daemon for orchestrating coding agents inside [`osbx`](https://github.com/lazarnerd/osbx) microVM sandboxes.**

For the full architecture, wire protocol, and storage specification, see [docs/DESIGN.md](docs/DESIGN.md).

---

## Scope & Architectural Boundaries

| Component | Owns | Out of Scope |
|---|---|---|
| **`osbx-code` (this repo)** | Web control plane (`osbx-code-server`), Flow/T3 Code-inspired React UI, outbound sandbox daemon (`osbx-code-agent`), structured harness runners (**Claude Code**, **Antigravity `agy`**), multi-thread git worktrees & PTY terminal, multi-repo **Project Brains** (FalkorDB + Postgres/`pgvector` + FastEmbed + MCP), and 3-way **Gortex** code-intelligence integration. | MicroVM lifecycle (`create`/`start`/`stop`/`rm`), image templates, and egress policy management — owned by **`osbx-control`**. |
| **`osbx` & `osbx-kits`** | MicroVM isolation, blind credential injection (`osbx-secretsd` + `osbx-proxy`), Kit v3 composition, harness mixins (`/opt/harnesses/*`), and the `gortex` mixin (`127.0.0.1:7411`). | Web orchestration UI and centralized multi-repo Project Brains. |

---

## Architecture Highlights

- **Outbound-Only Sandbox Connectivity**: Because `osbx` guests have no virtual NIC, `osbx-code-agent` (static `musl` Rust binary) dials *outbound* via an explicit HTTP `CONNECT` connector through the guest egress proxy (`127.0.0.1:3128` → vsock → `osbx-proxy`) to `osbx-code-server`. Zero per-sandbox port forwards are required.
- **Structured Harnesses, Worktrees & PTY**:
  - **Claude Code (`claude`)** via bidirectional `--input-format stream-json --output-format stream-json --verbose` with native `--resume`.
  - **Antigravity (`agy`)** via ACP JSON-RPC over stdio with native `--conversation` resume.
  - **Blind Credential Alignment**: Never stores raw coding-agent API keys; routes selected `osbx` secret slots (`anthropic:personal`, `anthropic:work`, `gemini`) via `HTTPS_PROXY=http://<slot>@127.0.0.1:3128`.
  - Per-thread isolated git worktrees (`/home/agent/.osbx-code/worktrees/<thread_id>`) and an interactive `xterm.js` PTY terminal drawer (`portable-pty` over binary WebSocket frames).
- **Multi-Repo Project Brains**:
  - **FalkorDB** OpenCypher architectural knowledge graph + **PostgreSQL 17 + `pgvector`** (app state, transcripts, hybrid `ts_rank_cd` FTS + 384-dim cosine HNSW vector RRF search, cached repo snapshots).
  - **Local offline embeddings** (`fastembed-rs`, with deterministic offline fallback) + configurable LLM provider (**OpenAI-compatible**, **Anthropic**, or **Ollama**) for incremental repo graph indexing, async session distillation, and memory curation.
  - **Streamable HTTP MCP server** bridged inside every sandbox at `http://127.0.0.1:7420/mcp` (exposing `orient`, `find_entity`, `get_entity`, `read_query`, `list_schema`, `search_knowledge`, `remember`, `correct_graph`, `source_read`, `source_search`).
- **Gortex 3-Way Integration**:
  - Live `hook_mode` switching (`enrich` / `nudge` / `consult-unlock` / `deny` / `none`) and automatic `gortex track` on new worktrees.
  - Proxied read-only `/v1/*` Code Intelligence panel in the web UI (symbol search, callers/callees, diff blast radius).
  - Feeds Gortex's structural code graph into the Brain indexer when present, degrading gracefully when absent.

---

## Repository Layout

```text
osbx-code/
├── .github/workflows/
│   ├── ci.yml                           # Rust (fmt/clippy/test), Web (Bun typecheck/build), compose checks
│   └── publish-images.yml               # Builds & pushes server + Kit v3 OCI images to GHCR
├── Cargo.toml                           # Rust workspace root (edition 2024)
├── crates/
│   ├── osbx-code-proto/                 # Shared WS envelopes, REST DTOs, MCP & binary PTY framing
│   ├── osbx-code-agent/                 # Static musl sandbox daemon
│   └── osbx-code-server/                # Axum host control plane, Brain engine, MCP & Gortex proxy
├── migrations/
│   └── 0001_init.sql                    # PostgreSQL 17 + pgcrypto + pgvector schema
├── web/                                 # React 19 + TypeScript + Vite + Tailwind v4 frontend
├── kits/
│   ├── mixins/osbx-code-agent/          # Kit v3 mixin (descriptor, musl Dockerfile, startup hook)
│   └── workload/osbx-code-base/         # Optional minimal Ubuntu 24.04 + Node 22 dev workload kit
├── docker/
│   └── server.Dockerfile                # Multi-stage host image (Bun + Rust + Debian slim)
├── scripts/
│   └── build-images.sh                  # Local build/push helper for all 3 OCI images
├── docker-compose.yml                   # Host stack: osbx-code-server + postgres + falkordb
├── osbx-compose.yml                     # Example osbx compose profile (pulls GHCR images)
└── docs/DESIGN.md                       # Full architecture & design specification
```

---

## Published OCI Images (GHCR)

Images are built and published automatically by [.github/workflows/publish-images.yml](.github/workflows/publish-images.yml) on pushes to `main`/`master`, `v*` tags, and manual dispatch (pull requests run build-only validation):

| Image | Dockerfile | Kind |
|---|---|---|
| `ghcr.io/lazarnerd/osbx-code/osbx-code-server:latest` | `docker/server.Dockerfile` | Host webapp + Brain engine + MCP server container |
| `ghcr.io/lazarnerd/osbx-code/osbx-code-agent:latest` | `kits/mixins/osbx-code-agent/osbx-code-agent.dockerfile` | Kit v3 mixin (`osbx-code-agent` static musl daemon) |
| `ghcr.io/lazarnerd/osbx-code/osbx-code-base:latest` | `kits/workload/osbx-code-base/osbx-code-base.dockerfile` | Kit v3 minimal Ubuntu 24.04 + Node 22 dev workload |

To build all images locally (e.g. for local testing before pushing):

```bash
./scripts/build-images.sh --registry localhost/osbx-code --tag 0.1.0
```

---

## Quickstart

### 1. Host Stack (Docker Compose)

Starts `ghcr.io/lazarnerd/osbx-code/osbx-code-server:latest` (bound to `127.0.0.1:4100`), PostgreSQL 17 with `pgvector`, and FalkorDB on an internal bridge network:

```bash
# Pull published GHCR image and start
docker compose pull && docker compose up -d

# Or build locally from source
docker compose up -d --build
```

Open **`http://127.0.0.1:4100`** in your browser. In default `local` auth mode, a seeded `local-admin` principal works immediately with zero login friction.

### 2. Sandbox Pairing (Kit v3 & `osbx compose`)

1. In the web UI (**Settings / Pairing**), generate an enrollment token (`osbx_enroll_...`).
2. Validate and inspect the example compose profile (pulls `ghcr.io/lazarnerd/osbx-code/{osbx-code-base,osbx-code-agent}:latest` and `ghcr.io/lazarnerd/osbx-kits/{claude,agy,gortex}:latest` with blind secret slots):

```bash
osbx kit validate \
  kits/mixins/osbx-code-agent/osbx-code-agent.yaml \
  kits/workload/osbx-code-base/osbx-code-base.yaml

osbx compose check
osbx compose plan
```

3. Start the sandbox with your enrollment token:

```bash
osbx compose \
  --arg enroll_token="osbx_enroll_..." \
  --arg project_hint="osbx-code" \
  up -d

# Or test against locally built images:
osbx compose \
  --arg registry=localhost/osbx-code --arg tag=0.1.0 \
  --arg enroll_token="osbx_enroll_..." \
  up -d
```

To add `osbx-code-agent` to your own existing `osbx-compose.yml`, include the published mixin image:

```yaml
kits:
  - source: ghcr.io/lazarnerd/osbx-code/osbx-code-agent:latest
    args:
      server_url: http://127.0.0.1:4100
      server_host: 127.0.0.1
      server_port: "4100"
      enroll_token: "${enroll_token}"
      project_hint: "my-project"
```

---

## Key Environment Variables

### Host Server (`osbx-code-server`)

| Variable | Default | Description |
|---|---|---|
| `OSBX_CODE_BIND` / `OSBX_CODE_BIND_ADDR` | `0.0.0.0:4100` | HTTP/WS listen address |
| `DATABASE_URL` | `postgres://osbx_code:...@127.0.0.1:5432/osbx_code` | PostgreSQL + `pgvector` connection string |
| `FALKORDB_URL` | `redis://127.0.0.1:6379` | FalkorDB Redis-protocol endpoint |
| `OSBX_CODE_AUTH_MODE` | `local` | `local` \| `token` \| `oidc` |
| `OSBX_CODE_AUTH_TOKEN` | _(unset)_ | Static bearer token when `OSBX_CODE_AUTH_MODE=token` |
| `OSBX_CODE_WEB_DIST` / `OSBX_CODE_STATIC_DIR` | `./web/dist` | Built frontend static bundle directory |
| `FASTEMBED_CACHE_DIR` | `.fastembed_cache` | Local ONNX embedding model cache directory |
| `OSBX_CODE_EMBEDDER` | `auto` | `auto` (FastEmbed with offline fallback) \| `mock` |
| `OSBX_CODE_LLM_PROVIDER` | _(unset)_ | Default Brain LLM provider: `openai_compatible` \| `anthropic` \| `ollama` |
| `OSBX_CODE_LLM_BASE_URL` | _(unset)_ | Custom OpenAI-compatible or Ollama base URL |
| `OSBX_CODE_LLM_API_KEY` | _(unset)_ | API key for Brain indexing/distillation LLM |
| `OSBX_CODE_LLM_MODEL` | _(provider default)_ | Model name for Brain indexing/distillation |

### Sandbox Daemon (`osbx-code-agent`)

| Variable | Default | Description |
|---|---|---|
| `OSBX_CODE_SERVER_URL` | `http://127.0.0.1:4100` | Target `osbx-code-server` URL |
| `OSBX_CODE_PROXY` | `$HTTP_PROXY` / `http://127.0.0.1:3128` | Guest egress proxy used for explicit HTTP `CONNECT` tunneling |
| `OSBX_CODE_ENROLL_TOKEN` | _(unset)_ | Enrollment token used on first boot before `credentials.json` exists |
| `OSBX_CODE_STATE_DIR` | `~/.osbx-code` | Persistent state dir (`credentials.json`, `daemon.pid`, managed worktrees) |
| `OSBX_CODE_WORKSPACE_DIR` | `$WORKSPACE_DIR` / `/workspace` | Sandbox workspace root |
| `OSBX_CODE_MCP_PORT` | `7420` | Loopback-only Brain MCP bridge port (`127.0.0.1:<port>/mcp`) |
| `OSBX_CODE_PROJECT_HINT` | _(unset)_ | Optional project slug/repo hint for auto-binding |

---

## Local Development & Verification

```bash
# Rust workspace: tests, lint, formatting
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

# Frontend (Bun — dev server proxies /api and WS to http://127.0.0.1:4100)
bun install --cwd web
bun run --cwd web dev
bun run --cwd web typecheck
bun run --cwd web build

# Kits & Compose validation
osbx kit validate \
  kits/mixins/osbx-code-agent/osbx-code-agent.yaml \
  kits/workload/osbx-code-base/osbx-code-base.yaml
osbx compose check
osbx compose plan
docker compose config -q
sh -n kits/mixins/osbx-code-agent/startup.sh
```

---

## License

See [LICENSE](LICENSE).
