import type {
  AgentSetupProfile,
  Brain,
  BrainDocument,
  BrainGraphFlag,
  BrainSubgraph,
  EnrollmentToken,
  GitDiffResponse,
  GitStatusResponse,
  GortexImpactEntry,
  GortexSymbolMatch,
  Project,
  Sandbox,
  Thread,
  Turn,
} from '../types/api';

const now = new Date().toISOString();
const minsAgo = (m: number) => new Date(Date.now() - m * 60_000).toISOString();

export const DEMO_PROJECTS: Project[] = [
  {
    id: 'proj-osbx-code',
    name: 'osbx-code',
    slug: 'osbx-code',
    description: 'Self-hosted web control plane and lightweight sandbox agent for osbx microVMs',
    repo_url: 'https://github.com/lazarnerd/osbx-code',
    default_branch: 'main',
    brain_id: 'brain-osbx-eco',
    created_at: minsAgo(480),
    updated_at: minsAgo(4),
  },
  {
    id: 'proj-osbx',
    name: 'osbx',
    slug: 'osbx',
    description: 'MicroVM isolation runtime, blind credential proxy, and Kit v3 composition engine',
    repo_url: 'https://github.com/lazarnerd/osbx',
    default_branch: 'main',
    brain_id: 'brain-osbx-eco',
    created_at: minsAgo(1440),
    updated_at: minsAgo(90),
  },
];

export const DEMO_SANDBOXES: Sandbox[] = [
  {
    id: 'sbx-dev-1',
    project_id: 'proj-osbx-code',
    name: 'sbx-dev-1',
    status: 'online',
    workspace_path: '/workspace',
    git_remote: 'git@github.com:lazarnerd/osbx-code.git',
    git_branch: 'feat/ws-tunnel-reconnect',
    harnesses: [
      {
        id: 'claude',
        name: 'Claude Code',
        binary_path: '/opt/harnesses/claude/bin/claude',
        version: '1.0.38',
        protocol: 'stream-json',
        available: true,
        models: ['claude-sonnet-4-5', 'claude-opus-4-1', 'claude-haiku-3-5'],
      },
      {
        id: 'agy',
        name: 'Antigravity (agy)',
        binary_path: '/opt/harnesses/agy/bin/agy',
        version: '0.9.4',
        protocol: 'acp',
        available: true,
        models: ['gemini-2.5-pro', 'gemini-2.5-flash', 'claude-sonnet-4-5'],
      },
    ],
    secret_slots: [
      { slot: 'anthropic:personal', provider: 'anthropic', label: 'Personal Max', is_default: true },
      { slot: 'anthropic:work', provider: 'anthropic', label: 'Work Enterprise' },
      { slot: 'gemini:default', provider: 'google', label: 'Gemini Workspace' },
    ],
    gortex: {
      available: true,
      running: true,
      version: '0.7.2',
      endpoint: 'http://127.0.0.1:7411',
      hook_mode: 'enrich',
      tracked_workspaces: [
        '/workspace',
        '/home/agent/.osbx-code/worktrees/thr-ws-reconnect',
      ],
      indexed_files: 142,
      indexed_symbols: 1846,
    },
    mcp_synced: true,
    mcp_endpoints: [
      { name: 'brain-mcp (auto)', url: 'http://127.0.0.1:7420/mcp', managed: true, status: 'connected' },
      { name: 'gortex-mcp (auto)', url: 'http://127.0.0.1:7411/mcp', managed: true, status: 'connected' },
      { name: 'context7', url: 'https://mcp.context7.com/mcp', managed: false, status: 'synced' },
    ],
    last_seen_at: now,
    created_at: minsAgo(360),
  },
  {
    id: 'sbx-osbx-offline',
    project_id: 'proj-osbx',
    name: 'sbx-osbx-core',
    status: 'offline',
    workspace_path: '/workspace',
    git_remote: 'git@github.com:lazarnerd/osbx.git',
    git_branch: 'main',
    harnesses: [
      {
        id: 'claude',
        name: 'Claude Code',
        binary_path: '/opt/harnesses/claude/bin/claude',
        version: '1.0.35',
        protocol: 'stream-json',
        available: true,
        models: ['claude-sonnet-4-5', 'claude-opus-4-1'],
      },
    ],
    secret_slots: [{ slot: 'anthropic:work', provider: 'anthropic', label: 'Work Enterprise', is_default: true }],
    gortex: {
      available: true,
      running: false,
      version: '0.7.1',
      endpoint: 'http://127.0.0.1:7411',
      hook_mode: 'nudge',
      tracked_workspaces: ['/workspace'],
    },
    mcp_synced: true,
    last_seen_at: minsAgo(52),
    created_at: minsAgo(900),
  },
];

export const DEMO_THREADS: Thread[] = [
  {
    id: 'thr-ws-reconnect',
    project_id: 'proj-osbx-code',
    sandbox_id: 'sbx-dev-1',
    title: 'Explicit CONNECT proxy dialer & WS ring buffer',
    status: 'waiting_approval',
    worktree_mode: 'worktree',
    worktree_path: '/home/agent/.osbx-code/worktrees/thr-ws-reconnect',
    branch: 'feat/ws-tunnel-reconnect',
    harness: 'claude',
    model: 'claude-sonnet-4-5',
    effort: 'high',
    permission_mode: 'default',
    osbx_account_slot: 'anthropic:personal',
    native_session_id: 'sess_01J9KX7M2P',
    created_at: minsAgo(38),
    updated_at: minsAgo(1),
  },
  {
    id: 'thr-gortex-bridge',
    project_id: 'proj-osbx-code',
    sandbox_id: 'sbx-dev-1',
    title: 'Feed Gortex AST digest into Brain indexer',
    status: 'idle',
    worktree_mode: 'workspace_root',
    worktree_path: '/workspace',
    branch: 'main',
    harness: 'agy',
    model: 'gemini-2.5-pro',
    effort: 'medium',
    permission_mode: 'acceptEdits',
    osbx_account_slot: 'gemini:default',
    native_session_id: 'conv_agy_481a',
    created_at: minsAgo(180),
    updated_at: minsAgo(25),
  },
];

export const DEMO_TURNS: Record<string, Turn[]> = {
  'thr-ws-reconnect': [
    {
      id: 'turn-1',
      thread_id: 'thr-ws-reconnect',
      prompt:
        'Implement the explicit HTTP CONNECT dialer in `osbx-code-agent` so it crosses `127.0.0.1:3128` even when `server_url` is `http://127.0.0.1:4100`, and add a bounded ring buffer for WS event replay on brief disconnects.',
      harness: 'claude',
      model: 'claude-sonnet-4-5',
      effort: 'high',
      permission_mode: 'default',
      osbx_account_slot: 'anthropic:personal',
      status: 'running',
      usage: { input_tokens: 18420, output_tokens: 2640, cache_read_tokens: 14100, cost_usd: 0.068 },
      created_at: minsAgo(4),
      events: [
        {
          id: 'ev-1',
          thread_id: 'thr-ws-reconnect',
          turn_id: 'turn-1',
          seq: 1,
          type: 'thinking_delta',
          timestamp: minsAgo(4),
          text: 'Let me orient via Brain MCP first to verify the osbx-proxy CONNECT contract and check how `osbx-code-proto` frames sequence numbers for replay. Then I will inspect `crates/osbx-code-agent/src/tunnel.rs` and run targeted cargo tests.',
        },
        {
          id: 'ev-2',
          thread_id: 'thr-ws-reconnect',
          turn_id: 'turn-1',
          seq: 2,
          type: 'tool_end',
          timestamp: minsAgo(3),
          tool_call_id: 'tc-brain-orient',
          tool_name: 'brain.find_entity',
          tool_category: 'brain_mcp',
          tool_input: { qs: ['osbx-proxy CONNECT', 'AgentToServer envelope'] },
          tool_output:
            'Matched 2 entities:\n• UsageContract:osbx-proxy-connect (osbx:crates/osbx-proxy/src/connect.rs:42) — raw TCP CONNECT tunnel without TLS MITM\n• Capability:ws-multiplex-tunnel (osbx-code:crates/osbx-code-proto/src/ws.rs:18) — monotonic u64 seq with ring replay',
          tool_status: 'success',
          duration_ms: 84,
        },
        {
          id: 'ev-3',
          thread_id: 'thr-ws-reconnect',
          turn_id: 'turn-1',
          seq: 3,
          type: 'tool_end',
          timestamp: minsAgo(3),
          tool_call_id: 'tc-gortex-impact',
          tool_name: 'gortex.impact',
          tool_category: 'gortex',
          tool_input: { file: 'crates/osbx-code-agent/src/tunnel.rs' },
          tool_output:
            'Blast radius (distance <= 2): 3 callers\n- daemon::run_loop (src/daemon.rs:94)\n- mcp_bridge::forward_frame (src/mcp_bridge.rs:58)\n- pty::stream_stdout (src/pty.rs:141)',
          tool_status: 'success',
          duration_ms: 31,
        },
        {
          id: 'ev-4',
          thread_id: 'thr-ws-reconnect',
          turn_id: 'turn-1',
          seq: 4,
          type: 'tool_end',
          timestamp: minsAgo(2),
          tool_call_id: 'tc-edit-tunnel',
          tool_name: 'EditFile',
          tool_category: 'file',
          tool_input: {
            path: 'crates/osbx-code-agent/src/tunnel.rs',
            summary: 'Add ProxyConnectStream::dial_via_connect + SeqRingBuffer(512)',
          },
          tool_output: 'Updated crates/osbx-code-agent/src/tunnel.rs (+94, -18 lines)',
          tool_status: 'success',
          duration_ms: 145,
        },
        {
          id: 'ev-5',
          thread_id: 'thr-ws-reconnect',
          turn_id: 'turn-1',
          seq: 5,
          type: 'assistant_delta',
          timestamp: minsAgo(1),
          text: `I have implemented the explicit proxy-aware \`CONNECT\` dialer and bounded replay buffer in \`crates/osbx-code-agent/src/tunnel.rs\`:

### Summary of Changes
1. **Explicit HTTP \`CONNECT\` Dialer** (\`dial_ws_via_proxy\`):
   - Connects directly to \`OSBX_CODE_PROXY\` (defaulting to \`127.0.0.1:3128\` when inside an \`osbx\` guest), bypassing \`NO_PROXY\` loopback exclusions.
   - Issues \`CONNECT <server_host>:<server_port> HTTP/1.1\`, validates \`200 Connection Established\`, and hands the upgraded raw stream to \`tokio-tungstenite\`.
2. **Bounded Replay Ring Buffer** (\`ReplayBuffer\`):
   - Retains the last \`512\` outbound \`AgentToServer\` envelopes keyed by monotonic \`seq\`.
   - On reconnect, replays any unacknowledged frames after the server's \`last_acked_seq\`.

\`\`\`rust
let connect_req = format!(
    "CONNECT {host}:{port} HTTP/1.1\\r\\nHost: {host}:{port}\\r\\n\\r\\n"
);
stream.write_all(connect_req.as_bytes()).await?;
\`\`\`

Ready to run the integration test suite against a mock CONNECT proxy — approve the shell command below to execute \`cargo test -p osbx-code-agent\`.`,
        },
        {
          id: 'ev-6',
          thread_id: 'thr-ws-reconnect',
          turn_id: 'turn-1',
          seq: 6,
          type: 'prompt_request',
          timestamp: minsAgo(1),
          prompt: {
            req_id: 'perm-cargo-test-01',
            kind: 'approval',
            title: 'Allow Bash command execution?',
            description: 'Run unit & mock-proxy integration tests in worktree `feat/ws-tunnel-reconnect`.',
            tool_name: 'Bash',
            tool_input: {
              command: 'cargo test -p osbx-code-agent tunnel::tests -- --nocapture',
              cwd: '/home/agent/.osbx-code/worktrees/thr-ws-reconnect',
            },
            options: [
              { id: 'allow_once', label: 'Allow Once', style: 'primary' },
              { id: 'allow_session', label: 'Allow for Thread', style: 'secondary' },
              { id: 'deny', label: 'Deny', style: 'danger' },
            ],
            allow_free_text: true,
          },
        },
      ],
    },
  ],
  'thr-gortex-bridge': [
    {
      id: 'turn-g1',
      thread_id: 'thr-gortex-bridge',
      prompt: 'Summarize how Gortex `/v1/*` structural digests cut Brain indexing token usage.',
      harness: 'agy',
      model: 'gemini-2.5-pro',
      effort: 'medium',
      permission_mode: 'acceptEdits',
      osbx_account_slot: 'gemini:default',
      status: 'completed',
      usage: { input_tokens: 6120, output_tokens: 940, cost_usd: 0.014 },
      created_at: minsAgo(28),
      completed_at: minsAgo(25),
      events: [
        {
          id: 'ev-g1',
          thread_id: 'thr-gortex-bridge',
          turn_id: 'turn-g1',
          seq: 1,
          type: 'assistant_delta',
          timestamp: minsAgo(25),
          text: `When a sandbox has Gortex running on \`127.0.0.1:7411\`, \`osbx-code-server\` issues a \`GortexHttpProxy\` frame before running the Brain LLM indexer:

- **Module & Symbol Digest**: Fetches exported structs, traits, HTTP handlers, and call/import edges directly from Gortex's AST graph.
- **Exact Provenance**: Every architectural node receives verified \`file:line\` anchors without sampling dozens of full source files.
- **Graceful Degradation**: If Gortex isn't installed in a sandbox, the indexer falls back cleanly to git tree + manifest + diff sampling.`,
        },
      ],
    },
  ],
};

export const DEMO_GIT_STATUS: GitStatusResponse = {
  branch: 'feat/ws-tunnel-reconnect',
  ahead: 1,
  behind: 0,
  worktree_path: '/home/agent/.osbx-code/worktrees/thr-ws-reconnect',
  clean: false,
  files: [
    { path: 'crates/osbx-code-agent/src/tunnel.rs', status: 'M', additions: 94, deletions: 18 },
    { path: 'crates/osbx-code-agent/src/replay.rs', status: 'A', additions: 68, deletions: 0 },
    { path: 'crates/osbx-code-agent/src/daemon.rs', status: 'M', additions: 14, deletions: 5 },
  ],
};

export const DEMO_GIT_DIFF: GitDiffResponse = {
  files: [
    {
      path: 'crates/osbx-code-agent/src/tunnel.rs',
      status: 'M',
      additions: 94,
      deletions: 18,
      diff: `@@ -24,14 +24,39 @@ pub struct TunnelConfig {
     pub server_url: Url,
     pub proxy_url: Option<Url>,
     pub bearer_token: String,
+    pub replay_capacity: usize,
 }
 
-pub async fn connect_ws(cfg: &TunnelConfig) -> Result<WsStream> {
-    let (ws, _) = tokio_tungstenite::connect_async(cfg.server_url.as_str()).await?;
+pub async fn connect_ws(cfg: &TunnelConfig) -> Result<WsStream> {
+    if let Some(proxy) = &cfg.proxy_url {
+        let host = cfg.server_url.host_str().context("missing server host")?;
+        let port = cfg.server_url.port_or_known_default().unwrap_or(4100);
+        let stream = dial_http_connect(proxy, host, port).await?;
+        let req = build_ws_request(&cfg.server_url, &cfg.bearer_token)?;
+        let (ws, _) = tokio_tungstenite::client_async(req, stream).await?;
+        return Ok(ws);
+    }
+    let req = build_ws_request(&cfg.server_url, &cfg.bearer_token)?;
+    let (ws, _) = tokio_tungstenite::connect_async(req).await?;
     Ok(ws)
 }
+
+async fn dial_http_connect(proxy: &Url, host: &str, port: u16) -> Result<TcpStream> {
+    let proxy_addr = format!(
+        "{}:{}",
+        proxy.host_str().unwrap_or("127.0.0.1"),
+        proxy.port().unwrap_or(3128)
+    );
+    let mut stream = TcpStream::connect(&proxy_addr).await?;
+    let req = format!("CONNECT {host}:{port} HTTP/1.1\\r\\nHost: {host}:{port}\\r\\n\\r\\n");
+    stream.write_all(req.as_bytes()).await?;
+    verify_connect_200(&mut stream).await?;
+    Ok(stream)
+}`,
    },
    {
      path: 'crates/osbx-code-agent/src/replay.rs',
      status: 'A',
      additions: 68,
      deletions: 0,
      diff: `@@ -0,0 +1,22 @@
+use std::collections::VecDeque;
+use osbx_code_proto::ws::AgentEnvelope;
+
+pub struct ReplayBuffer {
+    cap: usize,
+    frames: VecDeque<AgentEnvelope>,
+}
+
+impl ReplayBuffer {
+    pub fn new(cap: usize) -> Self {
+        Self { cap, frames: VecDeque::with_capacity(cap) }
+    }
+
+    pub fn push(&mut self, frame: AgentEnvelope) {
+        if self.frames.len() >= self.cap {
+            self.frames.pop_front();
+        }
+        self.frames.push_back(frame);
+    }
+
+    pub fn since(&self, last_acked_seq: u64) -> impl Iterator<Item = &AgentEnvelope> {
+        self.frames.iter().filter(move |f| f.seq > last_acked_seq)
+    }
+}`,
    },
    {
      path: 'crates/osbx-code-agent/src/daemon.rs',
      status: 'M',
      additions: 14,
      deletions: 5,
      diff: `@@ -91,9 +91,14 @@ pub async fn run_loop(cfg: DaemonConfig) -> Result<()> {
-    let mut ws = tunnel::connect_ws(&cfg.tunnel).await?;
+    let mut replay = ReplayBuffer::new(cfg.tunnel.replay_capacity);
+    let mut backoff = Duration::from_millis(500);
+    loop {
+        match tunnel::connect_ws(&cfg.tunnel).await {
+            Ok(mut ws) => {
+                backoff = Duration::from_millis(500);
+                run_session(&mut ws, &mut replay).await?;
+            }
+            Err(err) => tracing::warn!(%err, "tunnel disconnected; retrying"),
+        }
+        tokio::time::sleep(backoff).await;
+        backoff = (backoff * 2).min(Duration::from_secs(15));
+    }`,
    },
  ],
};

export const DEMO_GORTEX_SYMBOLS: GortexSymbolMatch[] = [
  {
    id: 'sym-1',
    name: 'connect_ws',
    kind: 'function',
    file: 'crates/osbx-code-agent/src/tunnel.rs',
    line: 29,
    signature: 'pub async fn connect_ws(cfg: &TunnelConfig) -> Result<WsStream>',
    callers: [
      { name: 'daemon::run_loop', file: 'crates/osbx-code-agent/src/daemon.rs', line: 94 },
      { name: 'tunnel::tests::reconnects_via_connect', file: 'crates/osbx-code-agent/src/tunnel.rs', line: 164 },
    ],
    callees: [
      { name: 'dial_http_connect', file: 'crates/osbx-code-agent/src/tunnel.rs', line: 44 },
      { name: 'build_ws_request', file: 'crates/osbx-code-agent/src/tunnel.rs', line: 68 },
    ],
  },
  {
    id: 'sym-2',
    name: 'GortexHttpProxy',
    kind: 'struct',
    file: 'crates/osbx-code-proto/src/ws.rs',
    line: 184,
    signature: 'pub struct GortexHttpProxy { req_id: Uuid, method: String, path: String, body: Option<Value> }',
    callers: [
      { name: 'gortex_routes::proxy_query', file: 'crates/osbx-code-server/src/routes/gortex.rs', line: 62 },
      { name: 'brain_indexer::fetch_ast_digest', file: 'crates/osbx-code-server/src/brain/indexer.rs', line: 118 },
    ],
    callees: [],
  },
  {
    id: 'sym-3',
    name: 'HarnessAdapter',
    kind: 'trait',
    file: 'crates/osbx-code-agent/src/harness/mod.rs',
    line: 14,
    signature: 'pub trait HarnessAdapter: Send + Sync { fn id(&self) -> &\'static str; ... }',
    callers: [
      { name: 'ClaudeAdapter', file: 'crates/osbx-code-agent/src/harness/claude.rs', line: 28 },
      { name: 'AgyAcpAdapter', file: 'crates/osbx-code-agent/src/harness/agy.rs', line: 22 },
    ],
    callees: [],
  },
];

export const DEMO_GORTEX_IMPACT: GortexImpactEntry[] = [
  {
    file: 'crates/osbx-code-agent/src/daemon.rs',
    symbol: 'run_loop',
    distance: 1,
    risk: 'high',
    reason: 'Direct caller of tunnel::connect_ws & ReplayBuffer session handoff',
  },
  {
    file: 'crates/osbx-code-agent/src/mcp_bridge.rs',
    symbol: 'forward_mcp_request',
    distance: 2,
    risk: 'medium',
    reason: 'Queues McpRequest frames through outbound tunnel channel',
  },
  {
    file: 'crates/osbx-code-agent/src/pty.rs',
    symbol: 'stream_pty_output',
    distance: 2,
    risk: 'low',
    reason: 'Streams binary PtyData frames; bypasses replay buffer by design',
  },
];

export const DEMO_BRAINS: Brain[] = [
  {
    id: 'brain-osbx-eco',
    name: 'osbx-ecosystem',
    description: 'Cross-repo architecture graph, contracts & distilled session memory for osbx + osbx-code',
    indexing_status: 'idle',
    llm_config: {
      provider: 'anthropic',
      model: 'claude-sonnet-4-5',
      api_key_env: 'ANTHROPIC_API_KEY',
      api_key_set: true,
    },
    projects: [
      {
        brain_id: 'brain-osbx-eco',
        project_id: 'proj-osbx-code',
        repo_slug: 'osbx-code',
        git_url: 'https://github.com/lazarnerd/osbx-code',
        last_indexed_sha: '9f4a21c',
        last_indexed_at: minsAgo(14),
      },
      {
        brain_id: 'brain-osbx-eco',
        project_id: 'proj-osbx',
        repo_slug: 'osbx',
        git_url: 'https://github.com/lazarnerd/osbx',
        last_indexed_sha: '3c8e7d0',
        last_indexed_at: minsAgo(95),
      },
    ],
    node_count: 10,
    edge_count: 12,
    document_count: 4,
    created_at: minsAgo(1440),
    updated_at: minsAgo(14),
  },
];

export const DEMO_BRAIN_GRAPH: BrainSubgraph = {
  brain_id: 'brain-osbx-eco',
  nodes: [
    {
      id: 'n-repo-code',
      label: 'Repository',
      name: 'osbx-code',
      description: 'Control plane web UI, Axum server, Brain engine, and sandbox agent.',
      repo: 'osbx-code',
      evidence: 'Cargo.toml:1',
      confidence: 1.0,
      indexed_sha: '9f4a21c',
    },
    {
      id: 'n-repo-osbx',
      label: 'Repository',
      name: 'osbx',
      description: 'MicroVM runtime, Kit v3 composer, and blind credential egress proxy.',
      repo: 'osbx',
      evidence: 'Cargo.toml:1',
      confidence: 1.0,
      indexed_sha: '3c8e7d0',
    },
    {
      id: 'n-svc-server',
      label: 'Service',
      name: 'osbx-code-server',
      description: 'Axum REST/WS hub, Brain MCP server, FastEmbed local embeddings, LLM indexer.',
      aliases: ['control-plane'],
      repo: 'osbx-code',
      evidence: 'crates/osbx-code-server/src/main.rs:18',
      confidence: 0.99,
    },
    {
      id: 'n-svc-agent',
      label: 'Service',
      name: 'osbx-code-agent',
      description: 'Static musl guest daemon: outbound WS tunnel, Claude/agy runners, PTY, local Brain MCP bridge.',
      repo: 'osbx-code',
      evidence: 'crates/osbx-code-agent/src/main.rs:12',
      confidence: 0.99,
    },
    {
      id: 'n-svc-proxy',
      label: 'Service',
      name: 'osbx-proxy',
      description: 'Host egress policy proxy over virtio-vsock with Proxy-Authorization blind secret injection.',
      repo: 'osbx',
      evidence: 'crates/osbx-proxy/src/lib.rs:34',
      confidence: 0.98,
    },
    {
      id: 'n-contract-connect',
      label: 'UsageContract',
      name: 'HTTP CONNECT Tunnel',
      description: 'Guest dials 127.0.0.1:3128 with explicit CONNECT host:port, bypassing NO_PROXY loopback rules.',
      repo: 'osbx',
      evidence: 'crates/osbx-proxy/src/connect.rs:42',
      confidence: 0.97,
    },
    {
      id: 'n-api-mcp',
      label: 'APIEndpoint',
      name: '127.0.0.1:7420/mcp',
      description: 'Loopback Brain MCP bridge forwarding JSON-RPC over agent WS tunnel to osbx-code-server.',
      repo: 'osbx-code',
      evidence: 'crates/osbx-code-agent/src/mcp_bridge.rs:21',
      confidence: 0.96,
    },
    {
      id: 'n-cap-gortex',
      label: 'Capability',
      name: 'Gortex Code Intel',
      description: 'In-sandbox AST daemon (127.0.0.1:7411) supplying hook_mode enforcement, callers, and indexer digests.',
      repo: 'osbx-code',
      evidence: 'crates/osbx-code-server/src/routes/gortex.rs:15',
      confidence: 0.95,
    },
    {
      id: 'n-db-pg',
      label: 'Database',
      name: 'Postgres + pgvector',
      description: 'Stores projects, sandboxes, turns, hybrid FTS+vector memories, and cached repo files.',
      repo: 'osbx-code',
      evidence: 'migrations/0001_init.sql:1',
      confidence: 1.0,
    },
    {
      id: 'n-db-falkor',
      label: 'Database',
      name: 'FalkorDB',
      description: 'OpenCypher knowledge graph per Brain (brain_<uuid>).',
      repo: 'osbx-code',
      evidence: 'docker-compose.yml:38',
      confidence: 1.0,
    },
  ],
  edges: [
    { id: 'e-1', source: 'n-repo-code', target: 'n-svc-server', type: 'OWNS' },
    { id: 'e-2', source: 'n-repo-code', target: 'n-svc-agent', type: 'OWNS' },
    { id: 'e-3', source: 'n-repo-osbx', target: 'n-svc-proxy', type: 'OWNS' },
    { id: 'e-4', source: 'n-svc-agent', target: 'n-contract-connect', type: 'CALLS_WITH_CONTRACT' },
    { id: 'e-5', source: 'n-contract-connect', target: 'n-svc-proxy', type: 'USES_CAPABILITY' },
    { id: 'e-6', source: 'n-svc-proxy', target: 'n-svc-server', type: 'CALLS' },
    { id: 'e-7', source: 'n-svc-agent', target: 'n-api-mcp', type: 'PROVIDES_CAPABILITY' },
    { id: 'e-8', source: 'n-svc-agent', target: 'n-cap-gortex', type: 'CALLS' },
    { id: 'e-9', source: 'n-svc-server', target: 'n-cap-gortex', type: 'USES_CAPABILITY' },
    { id: 'e-10', source: 'n-svc-server', target: 'n-db-pg', type: 'WRITES' },
    { id: 'e-11', source: 'n-svc-server', target: 'n-db-falkor', type: 'WRITES' },
    { id: 'e-12', source: 'n-api-mcp', target: 'n-svc-server', type: 'CALLS' },
  ],
};

export const DEMO_BRAIN_DOCUMENTS: BrainDocument[] = [
  {
    id: 'doc-1',
    brain_id: 'brain-osbx-eco',
    project_id: 'proj-osbx-code',
    kind: 'notes',
    title: 'Thread Notes: Explicit CONNECT Dialer & Replay Buffer',
    content: `## Goal
Ensure \`osbx-code-agent\` crosses \`127.0.0.1:3128\` cleanly even for loopback host targets like \`127.0.0.1:4100\`.

## Decisions
- Bypass reqwest/system \`NO_PROXY\` by opening a raw TCP socket to \`OSBX_CODE_PROXY\` and issuing \`CONNECT host:port HTTP/1.1\`.
- Cap \`ReplayBuffer\` at 512 JSON envelopes; skip binary PTY frames so terminal bursts never evict control frames.`,
    repo_slug: 'osbx-code',
    linked_node_ids: ['n-svc-agent', 'n-contract-connect'],
    status: 'active',
    created_at: minsAgo(18),
    updated_at: minsAgo(6),
  },
  {
    id: 'doc-2',
    brain_id: 'brain-osbx-eco',
    project_id: 'proj-osbx',
    kind: 'memory',
    title: 'Blind Credential Multi-Account Routing Rule',
    content:
      'Never store raw provider API keys in osbx-code. Always route harness traffic by setting `HTTPS_PROXY=http://<account_slot>@127.0.0.1:3128` so `osbx-proxy` performs blind credential injection.',
    repo_slug: 'osbx',
    linked_node_ids: ['n-svc-proxy'],
    status: 'active',
    created_at: minsAgo(400),
    updated_at: minsAgo(400),
  },
  {
    id: 'doc-3',
    brain_id: 'brain-osbx-eco',
    project_id: 'proj-osbx-code',
    kind: 'doc',
    title: 'Gortex 3-Way Integration Contract',
    content:
      'Gortex runs on `127.0.0.1:7411` inside the sandbox. Never run `gortex init` (to keep working trees clean); use `gortex track <worktree_path>` for new thread worktrees and `gortex install --yes --hook-mode <mode>` for live posture changes.',
    repo_slug: 'osbx-code',
    linked_node_ids: ['n-cap-gortex'],
    status: 'active',
    created_at: minsAgo(320),
    updated_at: minsAgo(120),
  },
  {
    id: 'doc-4',
    brain_id: 'brain-osbx-eco',
    project_id: 'proj-osbx-code',
    kind: 'skill',
    title: 'rust-musl-static-agent',
    content: `---
name: rust-musl-static-agent
description: Build and verify static musl binaries for osbx-code-agent without glibc deps
---
1. Compile with \`--target x86_64-unknown-linux-musl\`.
2. Avoid OpenSSL system linkage; always use \`rustls\` with \`ring\` or \`aws-lc-rs\`.
3. Verify zero dynamic links via \`ldd\` or \`readelf -d\`.`,
    repo_slug: 'osbx-code',
    linked_node_ids: ['n-svc-agent'],
    status: 'active',
    created_at: minsAgo(600),
    updated_at: minsAgo(600),
  },
];

export const DEMO_BRAIN_FLAGS: BrainGraphFlag[] = [
  {
    id: 'flag-1',
    brain_id: 'brain-osbx-eco',
    node_id: 'n-api-mcp',
    target_name: '127.0.0.1:7420/mcp',
    reason: 'Default MCP bridge port can be overridden by kit arg `mcp_port` — update description.',
    evidence: 'kits/mixins/osbx-code-agent/osbx-code-agent.yaml:18',
    status: 'pending',
    submitted_by: 'claude (thr-ws-reconnect)',
    created_at: minsAgo(12),
  },
  {
    id: 'flag-2',
    brain_id: 'brain-osbx-eco',
    node_id: 'n-db-pg',
    target_name: 'Postgres + pgvector',
    reason: 'Embedding column standardized to vector(384) for local fastembed-rs BGE-small model.',
    evidence: 'migrations/0001_init.sql:112',
    status: 'verified',
    submitted_by: 'agy (thr-gortex-bridge)',
    created_at: minsAgo(75),
  },
];

export const DEMO_AGENT_SETUP: Record<string, AgentSetupProfile> = {
  'proj-osbx-code': {
    project_id: 'proj-osbx-code',
    mcp_servers: [
      {
        id: 'mcp-brain',
        name: 'brain-mcp',
        transport: 'http',
        url: 'http://127.0.0.1:7420/mcp',
        enabled: true,
        auto_managed: true,
        description: 'Auto-wired local Brain MCP bridge (tunneled to osbx-code-server)',
      },
      {
        id: 'mcp-gortex',
        name: 'gortex-mcp',
        transport: 'http',
        url: 'http://127.0.0.1:7411/mcp',
        enabled: true,
        auto_managed: true,
        description: 'Auto-wired in-sandbox Gortex AST & symbol intelligence server',
      },
      {
        id: 'mcp-context7',
        name: 'context7',
        transport: 'http',
        url: 'https://mcp.context7.com/mcp',
        enabled: true,
        auto_managed: false,
        description: 'Up-to-date library documentation lookup',
      },
    ],
    instructions_markdown: `<!-- osbx-code:start -->
- Always orient via Brain MCP (\`orient\` / \`find_entity\`) before making cross-crate changes.
- Keep \`osbx-code-agent\` free of glibc/OpenSSL dynamic dependencies (musl static binary).
- Prefer git worktrees for concurrent tasks; never dirty \`/workspace\` with temporary scripts.
<!-- osbx-code:end -->`,
    instructions_target: 'user_level',
    skills: [
      {
        id: 'sk-1',
        name: 'rust-musl-static-agent',
        description: 'Static musl build and verification checklist for osbx-code-agent',
        content: 'Use rustls, verify static linkage, and run cargo test -p osbx-code-agent.',
        enabled: true,
        source: 'brain',
      },
      {
        id: 'sk-2',
        name: 'kit-v3-validation',
        description: 'Validate osbx Kit v3 manifests and compose plans before committing',
        content: 'Run `osbx kit validate` on modified mixin/workload YAMLs and check network-policy@1.',
        enabled: true,
        source: 'project',
      },
    ],
    presets: {
      default_harness: 'claude',
      default_model: 'claude-sonnet-4-5',
      default_effort: 'high',
      default_permission_mode: 'default',
      default_account_slot: 'anthropic:personal',
      allowed_account_slots: ['anthropic:personal', 'anthropic:work', 'gemini:default'],
    },
    updated_at: minsAgo(20),
  },
};

export const DEMO_ENROLLMENT_TOKENS: EnrollmentToken[] = [
  {
    id: 'tok-1',
    label: 'local-dev-sandboxes',
    token_prefix: 'osbx_enr_7f9a...',
    project_id: 'proj-osbx-code',
    reusable: true,
    used_count: 2,
    expires_at: null,
    created_at: minsAgo(720),
  },
];
