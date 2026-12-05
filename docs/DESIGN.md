# osbx-code — Architecture & Design Specification

## 1. Purpose & Scope

**`osbx-code`** is a self-hosted web control plane and lightweight sandbox agent for setting up, orchestrating, and inspecting coding agents (starting with **Claude Code** and **Antigravity `agy`**) running inside [`osbx`](https://github.com/lazarnerd/osbx) microVM sandboxes.

### Architectural Boundaries

| Component | Responsibility | Out of Scope |
|---|---|---|
| **`osbx-code` (this repo)** | Control plane for running coding agents inside osbx sandboxes, agent configuration/setup, multi-thread/worktree orchestration, Flow-inspired Project Brains (FalkorDB + Postgres/`pgvector` + MCP), Gortex 3-way code-intelligence integration, and the Flow/T3 Code-inspired web UI. | Sandbox VM lifecycle (`create`/`start`/`stop`/`rm`, templates, egress policy management) — owned by **`osbx-control`** later. |
| **`osbx` & `osbx-kits`** | MicroVM isolation, blind credential injection (`osbx-secretsd` + `osbx-proxy`), Kit v3 composition, harness mixins (`/opt/harnesses/*`, `/etc/relay/harnesses.d/*`), and the `gortex` mixin (`127.0.0.1:7411`). | Web orchestration UI and centralized multi-repo Project Brains. |

---

## 2. System Architecture

```mermaid
flowchart LR
    Browser["Web UI (React + Vite + Tailwind)<br/>Flow / T3 Code Inspired"]

    subgraph HostDocker["Host Docker Compose Stack"]
        Server["osbx-code-server (Rust / Axum)<br/>Control Plane • Brain Engine • MCP • LLM Indexer • FastEmbed"]
        PG[("Postgres + pgvector<br/>App State • Transcripts • FTS • Embeddings • Repo Cache")]
        Falkor[("FalkorDB<br/>OpenCypher Knowledge Graphs")]
    end

    subgraph HostOSBX["Host osbx Runtime"]
        Proxy["osbx Policy Proxy<br/>(egress allowlist + blind secrets)"]
    end

    subgraph Sandbox["osbx MicroVM Sandbox (no virtual NIC)"]
        Agent["osbx-code-agent (static Rust binary)<br/>WS Tunnel • Harness Runner • Git/Worktrees • PTY"]
        LocalMCP["Local Brain MCP Bridge<br/>127.0.0.1:7420/mcp"]
        Gortex["Gortex Daemon (gortex mixin)<br/>127.0.0.1:7411 (/v1/* & /mcp)"]
        Harnesses["Coding Harnesses<br/>Claude Code • agy (extensible)"]
        WS[("/workspace + git worktrees")]
    end

    Browser <-->|"HTTPS / WSS"| Server
    Server <--> PG
    Server <--> Falkor

    Agent <-->|"Outbound WS + HTTP via CONNECT<br/>127.0.0.1:3128 → vsock"| Proxy
    Proxy <-->|"Allowed host target"| Server

    Agent --- LocalMCP
    Agent <-->|"HTTP /v1/* + CLI hook_mode"| Gortex
    Agent <-->|"stream-json / ACP / PTY"| Harnesses
    Harnesses <-->|"MCP (Brain)"| LocalMCP
    Harnesses <-->|"MCP + Hooks (Gortex)"| Gortex
    Harnesses <--> WS
    Gortex --- WS
```

### Key Design Pillars

1. **Outbound-only sandbox connectivity**: Because `osbx` guests have no virtual NIC, `osbx-code-agent` dials *outbound* through the guest egress proxy (`127.0.0.1:3128` → vsock → host policy proxy) to the host webapp container. Zero per-sandbox static host port forwarding is required, and sandboxes auto-register on boot—even across remote `osbx` hosts.
2. **Full Rust backend & agent**: Shared `osbx-code-proto` wire types across the static musl sandbox agent and the Axum host server, matching the `osbx` and `osbx-kits` Rust ecosystem.
3. **Composable Kit v3 packaging**: Delivered primarily as a **mixin kit** (`osbx-code-agent`) that layers onto any workload kit alongside harness mixins (`claude`, `agy`, etc.) and `gortex`, accompanied by an optional minimal workload kit (`osbx-code-base`) and an example `osbx-compose.yml`.
4. **Native Flow-inspired Project Brains**: Multi-repo Brains backed by **FalkorDB** (OpenCypher architectural knowledge graph) + **Postgres with `pgvector`** (app state, transcripts, hybrid FTS + vector memory, cached source snapshots) + **local offline embeddings** (`fastembed-rs`) + configurable LLM provider for indexing and session distillation.
5. **3-way Gortex integration**: Manages in-sandbox Gortex (`hook_mode`, worktree tracking), bridges `/v1/*` to a Code Intelligence panel in the UI, and feeds Gortex's structural code graph into the Brain indexer for higher accuracy at lower token cost.

---

## 3. Repository & Workspace Layout

```text
osbx-code/
├── .github/workflows/
│   ├── ci.yml                         # Rust fmt/clippy/test, Bun typecheck/build, compose checks
│   └── publish-images.yml             # Builds & pushes server + Kit v3 OCI images to GHCR
├── Cargo.toml                         # Rust workspace root
├── crates/
│   ├── osbx-code-proto/               # Shared wire protocol, RPC frames, domain DTOs, MCP/Gortex tunnel types
│   ├── osbx-code-agent/               # Static musl sandbox daemon (WS client, harnesses, PTY, git, MCP/Gortex bridges)
│   └── osbx-code-server/              # Axum host server (API, WS hub, Brain engine, FalkorDB, pgvector, FastEmbed, LLM)
├── migrations/                        # sqlx Postgres migrations (including pgvector schema)
├── web/                               # React + TypeScript + Vite + Tailwind CSS + shadcn/ui frontend
├── kits/
│   ├── mixins/
│   │   └── osbx-code-agent/           # Kit v3 mixin (osbx-code-agent.yaml, Dockerfile, startup hook)
│   └── workload/
│       └── osbx-code-base/            # Optional minimal Ubuntu 24.04 dev workload kit
├── docker/
│   └── server.Dockerfile              # Multi-stage build (React static assets + Rust server + FastEmbed cache dir)
├── scripts/
│   └── build-images.sh                # Local build/push helper for GHCR OCI images
├── docker-compose.yml                 # Host deployment: ghcr.io/lazarnerd/osbx-code/osbx-code-server + postgres + falkordb
├── osbx-compose.yml                   # Example osbx compose profile (pulls GHCR kit images)
└── docs/
    └── DESIGN.md                      # This document
```

---

## 4. Networking, Security & Authentication

### 4.1 Crossing the `osbx` Egress Proxy Safely

In `osbx`, guest processes reach external destinations exclusively via the local proxy listener at `127.0.0.1:3128` (bridged over `virtio-vsock` to the host's `osbx-proxy`).

- **Explicit HTTP `CONNECT` dialer**: A standard HTTP client pointed at `http://127.0.0.1:4100` inside the guest would hit *guest loopback* (because `NO_PROXY` typically includes `127.0.0.1,localhost`). Therefore, `osbx-code-agent` implements an **explicit proxy-aware connector**: when `OSBX_CODE_PROXY` (defaulting to `HTTP_PROXY` / `http://127.0.0.1:3128` when inside an osbx sandbox) is configured, the agent opens a TCP connection to `127.0.0.1:3128` and issues `CONNECT <server_host>:<server_port> HTTP/1.1` directly—allowing it to reach host-published endpoints (e.g., `127.0.0.1:4100`, host LAN IP, or TLS domain) as a raw TCP/WebSocket tunnel.
- **Kit `network-policy@1` capability**: The `osbx-code-agent` mixin kit declares a `network-policy@1` allow rule parameterized by kit args (`server_host`, `server_port`) so the sandbox egress policy permits traffic strictly to the configured `osbx-code-server` endpoint (without TLS MITM interception on the tunnel, keeping WebSocket upgrades clean).

### 4.2 Authentication & Future `osbx-control` Readiness

- **Web UI Auth (Single-User Local-First, Multi-User Ready)**:
  - All database tables (`projects`, `brains`, `sandboxes`, `threads`, `enrollment_tokens`) are scoped through a `Principal` / `users` model (with a seeded default local admin principal in single-user mode).
  - When bound to loopback (`127.0.0.1`), local-first mode works with zero login friction out of the box, with an optional static password/bearer-token gate (`OSBX_CODE_AUTH_MODE=local|token|oidc`) for remote/LAN exposure.
  - Auth middleware extracts a normalized `Principal` struct, enabling `osbx-control` to plug in multi-user OIDC/JWT + RBAC later without schema rewrites.
- **Sandbox Agent Enrollment & Credentials**:
  - Users generate an **enrollment token** (reusable or one-time, optionally scoped to a project) in the webapp UI, or pass a pre-shared token via `osbx` secret / kit arg (`enroll_token`) / interactive pairing code.
  - On first connect, `osbx-code-agent` exchanges the enrollment token at `POST /api/v1/agents/enroll` for a unique `sandbox_id` and high-entropy per-sandbox bearer token, persisted at `/home/agent/.osbx-code/credentials.json` (`0600`, inside the kit's `host-mount@1` directory).
  - Subsequent WebSocket connections authenticate via `Authorization: Bearer <sandbox_token>`. Sandboxes can be revoked individually from the UI.
- **Coding Agent Accounts / Subscriptions (Blind Credential Alignment)**:
  - `osbx-code` **never** stores raw LLM provider API keys for sandboxed coding agents.
  - Multi-account/subscription selection in the UI strictly enumerates slots granted to that sandbox via `osbx` secrets (e.g., `anthropic:personal`, `anthropic:work`, detected from sandbox environment/slot metadata) and passes the selected slot name into `HTTPS_PROXY=http://<account>@127.0.0.1:3128` (plus isolated per-slot state dirs if needed), matching `osbx-proxy`'s `Proxy-Authorization` multi-account injection contract.

---

## 5. Sandbox Agent (`osbx-code-agent`)

A small, self-contained static Rust binary (`x86_64-unknown-linux-musl` / `aarch64-unknown-linux-musl`) with zero runtime dependencies in the guest.

### 5.1 Kit v3 Packaging

**Mixin kit (`kits/mixins/osbx-code-agent/osbx-code-agent.yaml`)**:
- `kind: mixin`, `provides: [osbx-code-agent@0.1.0]`.
- **Kit args**:
  - `server_url` (e.g., `http://127.0.0.1:4100` or `https://code.example.com`)
  - `server_host` / `server_port` (used for `network-policy@1` allow rule)
  - `enroll_token` (optional; or provided via env/osbx secret)
  - `project_hint` (optional project slug/repo hint for auto-binding)
  - `mcp_port` (default `7420`, loopback-only Brain MCP bridge)
- **Capabilities**:
  - `com.docker.sandbox/host-mount@1` → `/home/agent/.osbx-code` (`0700`: credentials, agent state, managed worktrees metadata)
  - `com.docker.sandbox/network-policy@1` → allow `server_host:server_port`
  - `com.docker.sandbox/lifecycle@1` → startup hook drops to `agent`, prepends `/opt/harnesses/*/bin` and `/opt/harnesses/*/node_modules/.bin` to `PATH`, and launches `osbx-code-agent daemon` detached.

**Optional minimal workload kit (`kits/workload/osbx-code-base/`)**:
- Ubuntu 24.04 dev base (`git`, `curl`, `ca-certificates`, `ripgrep`, `jq`, `build-essential`, `sbx@1`) for users who don't already have a custom workload kit.

### 5.2 Multiplexed WebSocket Control Protocol (`osbx-code-proto`)

The agent maintains a single persistent WebSocket (`GET /api/v1/agents/ws`) with automatic exponential backoff reconnect, sequence numbers, and bounded ring-buffer event replay on brief disconnects. Frames are typed JSON envelopes (with binary frames reserved for high-throughput PTY I/O):

| Channel / Domain | Direction | Messages |
|---|---|---|
| **Lifecycle & Inventory** | Agent → Server | `Hello` (sandbox name, workspace path, git remote/branch, detected harnesses, detected `osbx` secret account slots, Gortex status), `Heartbeat`, `InventoryUpdated` |
| **Agent Setup Sync** | Server → Agent | `SyncSetup` (MCP server list, managed instruction blocks for `CLAUDE.md`/`AGENTS.md`, skills `SKILL.md` files, default harness presets) → `SetupAck` |
| **Threads & Turns** | Bidirectional | `StartTurn`, `SteerTurn`, `InterruptTurn`, `AnswerPrompt` (tool approvals / questions) ↔ `TurnEvent` (`assistant_delta`, `thinking_delta`, `tool_start`, `tool_output`, `tool_end`, `prompt_request`, `turn_complete`, `turn_error`, `usage`) |
| **Worktrees & Git** | Server → Agent | `CreateWorktree`, `RemoveWorktree`, `ListWorktrees`, `GitStatus`, `GitDiff`, `GitLog`, `ReadFile`, `ListTree` |
| **PTY Terminal** | Bidirectional | `PtyOpen`, `PtyResize`, `PtyClose` + binary `PtyData(pty_id, bytes)` |
| **Brain MCP Tunnel** | Agent → Server | `McpRequest(req_id, brain_scope, jsonrpc_payload)` ↔ `McpResponse(req_id, jsonrpc_payload)` |
| **Gortex Bridge** | Server → Agent | `GortexHttpProxy(req_id, method, path, body)` ↔ `GortexHttpResponse`, plus `GortexSetHookMode`, `GortexTrackPath` |

### 5.3 Harness Discovery & Structured Adapters

On startup (and on demand), `osbx-code-agent` scans `/etc/relay/harnesses.d/*.yaml`, `/opt/harnesses/*/bin`, `/opt/harnesses/*/node_modules/.bin`, and `PATH`.

```rust
#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    async fn probe(&self, binary: &Path) -> Result<HarnessCapabilities>;
    async fn start_turn(&self, ctx: TurnContext, events: mpsc::Sender<TurnEvent>) -> Result<ActiveTurnHandle>;
}
```

**v1 Adapters**:
1. **Claude Code (`claude`)**:
   - Drives `claude` in bidirectional streaming JSON mode (`--input-format stream-json --output-format stream-json --verbose`), with `--resume <native_session_id>` for native lossless resume across turns and sandbox restarts.
   - Maps Claude stream events (text deltas, thinking blocks, tool_use/tool_result, cost/token usage, permission/control requests) into canonical `TurnEvent`s.
   - Supports permission modes (`default`, `acceptEdits`, `plan`, `bypassPermissions`), model/effort selection, and `osbx` secret account slot routing via `HTTPS_PROXY`.
2. **Antigravity (`agy`)**:
   - Drives `agy` via **ACP (Agent Client Protocol)** JSON-RPC over stdio (with native conversation resume via `--conversation <id>`), mapping ACP session updates, tool calls, reasoning blocks, and interactive permission/question prompts into canonical `TurnEvent`s.
3. **Future Adapters (post-v1 via same trait)**: Codex (`codex app-server`), Gemini CLI (`--output-format stream-json` / ACP), OpenCode (`opencode serve` / ACP), plus a generic PTY fallback runner.

### 5.4 Agent Setup Synchronization

From the webapp's **Agent Setup** view (per-project defaults + per-sandbox overrides), the server pushes a declarative setup bundle to the agent whenever config changes or on reconnect:
- **MCP Servers**: Automatically writes/merges user-configured MCP entries **plus** the sandbox agent's local Brain MCP bridge (`http://127.0.0.1:7420/mcp`) into Claude Code (`~/.claude.json` / `.mcp.json` non-invasively) and `agy` MCP config.
- **Project Instructions**: Writes managed marker-bounded blocks (`<!-- osbx-code:start --> ... <!-- osbx-code:end -->`) into user-level or harness instruction locations without dirtying tracked repo files unless explicitly requested.
- **Skills**: Syncs project/Brain `SKILL.md` bundles into harness skill discovery directories.
- **Presets**: Default harness, model, effort, permission mode, and allowed `osbx` secret account slots.

### 5.5 Multi-Thread Git Worktrees & PTY

- **Worktree Modes per Thread**:
  - `workspace_root`: runs directly in `$WORKSPACE_DIR` (`/workspace`).
  - `worktree`: agent creates an isolated git worktree (`git worktree add -b <branch> /home/agent/.osbx-code/worktrees/<thread_id> <base_ref>`) so multiple threads run concurrently in the same sandbox without file contention. When Gortex is active, the agent also invokes `gortex track <worktree_path>` (non-fatal).
- **PTY Drawer**: Powered by `portable-pty`, spawns `$SHELL` inside the active thread's working directory (worktree or `/workspace`) with full resize and ANSI color streaming to xterm.js in the browser.

---

## 6. Project "Brains" Engine (Flow-Inspired)

### 6.1 Multi-Repo Binding Model

- Users create any number of named **Brains** (e.g., `"osbx-ecosystem"` or `"single-app"`).
- Each **Project** can bind to zero or one Brain; multiple Projects can share the **same** Brain (many-to-one), allowing cross-repo architecture graphs, contracts, and memories.

### 6.2 Storage Architecture

1. **FalkorDB (OpenCypher Knowledge Graph)** — one graph key per Brain (`brain_<uuid>`):
   - **Node Labels**: `Repository`, `Service`, `APIEndpoint`, `Capability`, `UsageContract`, `Workflow`, `Database`, `DatabaseTable`, `ExternalService`, `Concept`.
   - **Edge Types**: `OWNS`, `CALLS`, `CALLS_WITH_CONTRACT`, `PROVIDES_CAPABILITY`, `USES_CAPABILITY`, `READS`, `WRITES`, `TOUCHES`, `CALLER`, `CALLEE`, `RELATES_TO`.
   - Every node/edge carries provenance metadata (`id`, `name`, `description`, `aliases`, `repo`, `evidence` as `file:line`, `confidence`, `indexed_sha`, `updated_at`, `created_by`).
   - Vector/description embeddings of graph nodes are indexed in Postgres `pgvector` (referencing `brain_id` + `node_id`) for fast semantic `find_entity` lookup alongside lexical/alias matching.

2. **Postgres + `pgvector` (App State, Hybrid Knowledge & Repo Snapshots)**:
   - **Core Control Plane Tables**: `users`, `auth_tokens`, `projects`, `sandboxes`, `enrollment_tokens`, `agent_setup_profiles`, `threads`, `turns`, `turn_events`.
   - **Brain Knowledge Tables**:
     - `brains` (id, name, description, llm_provider_config_encrypted_or_ref, indexing_status)
     - `brain_projects` (brain_id, project_id, repo_slug, git_url_optional, last_indexed_sha, last_indexed_at)
     - `brain_documents` (id, brain_id, project_id, kind: `notes | doc | skill | memory`, title, content, metadata_json, `tsv` generated `tsvector`, `embedding` `vector(768)` or `vector(384)`, status, created_at, updated_at)
     - `brain_node_embeddings` (brain_id, node_id, node_type, name, description, aliases, evidence, `tsv`, `embedding`)
     - `brain_repo_files` (brain_id, repo_slug, commit_sha, path, content_text, `tsv`) — cached indexed revision enabling cross-repo `source_read` and `source_search` even when a sibling repo's sandbox is offline.
     - `brain_graph_flags` (corrections submitted via `correct_graph`, pending/verified/applied).
   - **Hybrid Retrieval**: Combines Postgres `ts_rank_cd` (BM25/FTS lexical score) with `pgvector` HNSW cosine similarity via **Reciprocal Rank Fusion (RRF)**, boosting same-repo matches while keeping all repos in the Brain eligible.

### 6.3 Local Offline Embeddings & Configurable LLM Provider

- **Local Offline Embeddings (`fastembed-rs` / ONNX Runtime)**:
  - Runs in-process inside `osbx-code-server` (zero external embedding API cost, works offline).
  - Default model (e.g., `BAAI/bge-base-en-v1.5` or `nomic-embed-text-v1.5` / `embeddinggemma` ONNX) is pre-baked into the Docker image cache at build time.
- **Configurable LLM Provider (for Indexing & Distillation)**:
  - Configured per Brain or globally in Settings: **OpenAI-compatible** (OpenAI, OpenRouter, LiteLLM, vLLM), **Anthropic**, or **Ollama** (local).
  - Used for:
    1. **Repo Graph Indexer**: Incremental commit-diff indexing. Fetches git file tree + selected source files from a connected sandbox agent (or optional Git URL) + structural code-graph summary from **Gortex** (when available), then prompts the LLM to emit structured graph upserts (nodes, edges, file:line anchors) into FalkorDB and updates `brain_node_embeddings` + `brain_repo_files`.
    2. **Session Distiller**: Runs asynchronously after turns complete (or on demand), distilling raw `turn_events` into structured `notes` documents (goal, completed work, discoveries, decisions, blockers, next action) linked to the thread.
    3. **Memory Curator**: Processes `remember` calls from agents—deduplicating, linking to relevant graph entities, embedding, and filing as durable memories/docs.
    4. **Graph Correction Verifier**: Validates `correct_graph` flags against `brain_repo_files` (or live sandbox read) before applying updates to FalkorDB.

### 6.4 Brain MCP Server & Local Sandbox Bridge

`osbx-code-server` implements a **Streamable HTTP MCP server** exposing Flow-compatible Brain tools:

| MCP Tool | Behavior |
|---|---|
| `orient` | Returns one-page repo bearings, key graph entrypoints, current thread notes ID, recent thread notes, and Brain docs/skills index. Also injected automatically at new thread start. |
| `find_entity` | Batchable (`q` / `qs`) hybrid lexical + vector search over graph nodes with `file:line` anchors. |
| `get_entity` | Batchable (`id` / `ids`) lookup of graph nodes (full 1-hop incoming/outgoing edges + anchored docs) OR `notes:` / `doc:` / `skill:` / `memory:` documents. |
| `read_query` | Read-only OpenCypher traversal against FalkorDB (writes strictly rejected by AST/keyword guard + read-only transaction). |
| `list_schema` | Lists Brain node labels and relationship types. |
| `search_knowledge` | Batchable hybrid FTS + `pgvector` search over notes, docs, skills, and memories (supports filters like `type:notes`, `repo:<slug>`, `node:<id>`). |
| `remember` | Instant, non-blocking save of a durable user rule/decision/discovery queued to the curator. |
| `correct_graph` | Flags stale or contradicting graph nodes/edges with `file:line` evidence for background verification. |
| `source_read` / `source_search` | Reads or greps committed source of any repo bound to the Brain from `brain_repo_files` (or live sandbox fallback). |

**Local Sandbox Bridge**:
- `osbx-code-agent` listens on `http://127.0.0.1:7420/mcp` inside the guest.
- Coding harnesses (`claude`, `agy`) talk to `127.0.0.1:7420/mcp` without needing bearer tokens or extra proxy rules.
- The agent wraps each JSON-RPC MCP call into an `McpRequest` frame over its authenticated WebSocket tunnel to `osbx-code-server`, which resolves the sandbox's bound Project & Brain and returns the MCP response. Rebinding a project's Brain in the UI takes effect immediately for all live harnesses.

---

## 7. Gortex 3-Way Integration

Gortex (`zzet/gortex`, already shipped as `kits/mixins/gortex` in `osbx-kits`) runs inside the sandbox on `127.0.0.1:7411` with an HTTP JSON API (`/v1/*`), MCP endpoint (`/mcp`), and coding-harness hooks.

### 7.1 In-Sandbox Lifecycle & Control
- `osbx-code-agent` probes `http://127.0.0.1:7411` and `gortex daemon status` on startup and periodically.
- Reports Gortex availability, version, current `hook_mode`, and tracked workspaces in `Hello` / `InventoryUpdated`.
- Handles server commands:
  - `GortexSetHookMode(mode)`: runs `gortex install --yes --hook-mode <mode>` (or `--no-hooks` for `none`) inside the sandbox so users can switch posture (`enrich` / `nudge` / `consult-unlock` / `deny` / `none`) live from the UI.
  - `GortexTrackPath(path)`: ensures `/workspace` and newly created thread git worktrees are tracked by Gortex without ever running `gortex init` (keeping git working trees clean).

### 7.2 Webapp UI Code-Intelligence Bridge
- `osbx-code-server` exposes `/api/v1/sandboxes/:id/gortex/*`, proxying allowed read-only Gortex `/v1/*` endpoints over the sandbox agent's WebSocket tunnel (`GortexHttpProxy`).
- Powers the frontend's **Gortex Code Intelligence Panel**: daemon status badge, live `hook_mode` selector, symbol/file search, callers/callees graph, and blast-radius/impact preview for files touched in a thread's Git diff.

### 7.3 Gortex → Brain Indexer Synergy
- When the Brain's **Repo Graph Indexer** runs against a repo whose sandbox has Gortex online:
  1. The server queries Gortex via `GortexHttpProxy` for high-signal structural metadata (tracked modules/packages, exported symbols, entrypoints, cross-module call/import topology).
  2. This verified structural digest is passed to the Brain's indexing LLM alongside key manifests (`Cargo.toml`, `package.json`, `kit.yaml`, READMEs) and changed files.
  3. Result: **dramatically lower LLM token usage** and **higher-accuracy architectural graphs** (fewer hallucinated edges, exact `file:line` anchors), cleanly separating Gortex's live symbol-level AST graph from the Brain's cross-repo architectural & episodic memory graph.
- When Gortex is not installed in a sandbox, the Brain indexer degrades gracefully to standard git-tree + file-sampling indexing.

---

## 8. Host Webapp Server (`osbx-code-server`) & Deployment

### 8.1 Core API Surface

- **Browser Realtime Stream**: `GET /api/v1/events/ws` (multiplexed subscriptions for thread turn events, sandbox connection status, indexing job progress, Gortex status, and PTY streams).
- **Projects & Sandboxes**:
  - `GET/POST/PATCH/DELETE /api/v1/projects`
  - `GET /api/v1/sandboxes`, `POST /api/v1/sandboxes/enrollment-tokens`, `DELETE /api/v1/sandboxes/:id`
  - `GET/PUT /api/v1/projects/:id/setup` (MCP servers, instructions, skills, harness presets → pushes `SyncSetup` to connected sandboxes)
- **Threads, Turns & Worktrees**:
  - `GET/POST/PATCH/DELETE /api/v1/threads`
  - `POST /api/v1/threads/:id/turns` (prompt, harness, model, effort, permission_mode, osbx_account_slot, queue/steer mode)
  - `POST /api/v1/threads/:id/interrupt`, `POST /api/v1/threads/:id/prompts/:req_id/respond`
  - `GET /api/v1/threads/:id/git/status`, `GET /api/v1/threads/:id/git/diff`
- **Brains**:
  - `GET/POST/PATCH/DELETE /api/v1/brains`
  - `POST /api/v1/brains/:id/projects/:project_id` (bind/unbind)
  - `POST /api/v1/brains/:id/index` (trigger incremental or full repo indexing job)
  - `GET /api/v1/brains/:id/graph` (subgraph/nodes/edges for UI visualization)
  - `POST /api/v1/brains/:id/query` (read-only Cypher explorer)
  - `GET/POST/PATCH/DELETE /api/v1/brains/:id/documents` (notes, docs, skills, memories) + `GET /api/v1/brains/:id/search`
- **Gortex Proxy**:
  - `GET /api/v1/sandboxes/:id/gortex/status`
  - `PUT /api/v1/sandboxes/:id/gortex/hook-mode`
  - `POST /api/v1/sandboxes/:id/gortex/query` (proxied `/v1/*` symbol/impact queries)
- **Agent Endpoint**:
  - `POST /api/v1/agents/enroll`
  - `GET /api/v1/agents/ws`

### 8.2 Docker Compose Stack (`docker-compose.yml`)

Three services on an internal Docker bridge network, exposing only the webapp HTTP/WS port on the host (default `127.0.0.1:4100:4100`):

1. **`osbx-code-server`** (`ghcr.io/lazarnerd/osbx-code/osbx-code-server:latest`): Rust Axum server + built React static bundle + configurable `fastembed-rs` ONNX model cache. Persistent volume for model/runtime data.
2. **`postgres`** (`pgvector/pgvector:pg17`): Relational state, transcripts, FTS, vector embeddings, cached repo snapshots.
3. **`falkordb`** (`falkordb/falkordb:latest`): OpenCypher knowledge graphs with AOF/RDB persistence volume.

Published Kit v3 OCI images (built by `.github/workflows/publish-images.yml`):
- `ghcr.io/lazarnerd/osbx-code/osbx-code-agent:latest` (sandbox daemon mixin)
- `ghcr.io/lazarnerd/osbx-code/osbx-code-base:latest` (minimal Ubuntu 24.04 + Node 22 dev workload)

---

## 9. Frontend UX Specification (Flow / T3 Code Inspired)

Built with **React 19 + TypeScript + Vite + Tailwind CSS + shadcn/ui primitives + xterm.js + React Flow (or Cytoscape)**, dark-first with a light theme toggle, crisp spacing, keyboard shortcuts (`Cmd/Ctrl+K` command palette), and responsive split panes.

### 9.1 Workspace Layout

```text
┌───────────────────┬───────────────────────────────────────┬──────────────────────────┐
│  Sidebar          │  Main Workspace (Thread / Brain /     │  Collapsible Inspector   │
│                   │  Agent Setup)                         │                          │
│  [Projects]       │                                       │  Tabs:                   │
│   ▾ osbx-code     │  Header: Branch • Worktree • Harness  │  • Git Diff (files +     │
│     ● sbx-dev-1   │          • Brain Badge • Gortex Badge │    unified/split diff)   │
│       • Thread A  │                                       │  • Gortex Code Intel     │
│       • Thread B  │  Streaming Timeline:                  │    (hook_mode, symbols,  │
│   ▾ osbx          │   - User messages                     │    callers, impact)      │
│     ○ sbx-offline │   - Collapsible Thinking blocks       │  • Sandbox Info          │
│                   │   - Structured Tool Call cards        │    (harnesses, secret    │
│  ───────────────  │   - Interactive Approval / Q cards    │    slots, MCP status)    │
│  [Brains]         │                                       │                          │
│   • osbx-eco      │  ───────────────────────────────────  │                          │
│  [Agent Setup]    │  Composer:                            │                          │
│  [Settings]       │   [Harness][Model][Effort][Account]   │                          │
│                   │   [Worktree][Perm Mode]  [Send/Stop]  │                          │
├───────────────────┴───────────────────────────────────────┴──────────────────────────┤
│  Collapsible Bottom Drawer: xterm.js Sandbox Terminal (scoped to thread cwd/worktree)│
└──────────────────────────────────────────────────────────────────────────────────────┘
```

### 9.2 Key Views

1. **Thread Workspace**: Real-time streaming markdown, syntax-highlighted code blocks, collapsible reasoning/thinking blocks, expandable tool-call cards (file reads/edits, shell commands, Brain MCP calls, Gortex queries), inline interactive approval/question prompts, message queuing/steering, and mid-turn interrupt.
2. **Git Diff Panel**: Live status of the active thread's workspace/worktree, file list with +/- counts, and syntax-highlighted diff viewer.
3. **Terminal Drawer**: Interactive `xterm.js` PTY shell connected directly to the sandbox at the thread's working directory.
4. **Gortex Code Intelligence Panel**: Live daemon status, instant `hook_mode` switcher (`enrich` / `nudge` / `consult-unlock` / `deny` / `none`), symbol search, call-chain explorer, and blast-radius view for modified files.
5. **Brain Hub**:
   - Create/manage Brains, bind/unbind Projects, trigger/monitor repo indexing jobs, and configure Brain LLM providers.
   - **Interactive Knowledge Graph Canvas**: Pan/zoom FalkorDB entities and edges, filter by node type/repo, inspect node details & `file:line` evidence, run read-only Cypher queries.
   - **Knowledge & Memory Explorer**: Hybrid semantic + lexical search across distilled conversation notes, curated memories, docs, and skills, with inline creation/editing and `correct_graph` flag review.
6. **Agent Setup View**: Manage MCP servers (showing auto-wired Brain MCP & Gortex MCP), project instruction blocks, skills, default harness/model/permission presets, and inspect available `osbx` secret account slots per sandbox.

---

## 10. Phased Implementation Plan

| Phase | Deliverables |
|---|---|
| **Phase 1 — Foundation & Protocol** | Rust workspace scaffolding (`osbx-code-proto`, `osbx-code-agent`, `osbx-code-server`), Postgres + `pgvector` migrations, FalkorDB client wrapper, `docker-compose.yml`, explicit HTTP `CONNECT` proxy dialer, sandbox enrollment & multiplexed WebSocket tunnel. |
| **Phase 2 — Sandbox Agent & Harnesses** | Harness discovery (`/etc/relay/harnesses.d`, `/opt/harnesses`), **Claude Code** stream-json adapter, **Antigravity (`agy`)** ACP adapter, `osbx` secret account slot routing, git worktree manager + git status/diff RPCs, `portable-pty` terminal streaming, and declarative Agent Setup sync. |
| **Phase 3 — Project Brains Engine** | Multi-repo Brain CRUD, FalkorDB schema & read-only Cypher executor, `fastembed-rs` local embeddings + Postgres `pgvector`/FTS hybrid search, Streamable HTTP MCP server + sandbox local MCP bridge (`127.0.0.1:7420`), configurable LLM client, repo graph indexer, and async session distiller. |
| **Phase 4 — Gortex 3-Way Integration** | In-sandbox Gortex detection, `hook_mode` control, automatic worktree tracking, `/v1/*` HTTP proxy over WS tunnel, and feeding Gortex structural graphs into the Brain repo indexer. |
| **Phase 5 — Frontend & Kit v3 Packaging** | Full Flow/T3 Code-inspired React/Vite/Tailwind UI (Sidebar, Thread Workspace, Git Diff, xterm.js Terminal, Gortex Code-Intel panel, Brain Graph Canvas & Knowledge Explorer, Agent Setup), `kits/mixins/osbx-code-agent`, `kits/workload/osbx-code-base`, `osbx-compose.yml`, `server.Dockerfile`, and end-to-end verification tests. |
