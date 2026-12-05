import type {
  AgentSetupProfile,
  Brain,
  BrainDocument,
  BrainDocumentKind,
  BrainEdgeType,
  BrainGraphEdge,
  BrainGraphFlag,
  BrainGraphNode,
  BrainIndexJob,
  BrainLlmConfig,
  BrainLlmProviderType,
  BrainNodeType,
  BrainSearchHit,
  BrainSubgraph,
  EffortLevel,
  EnrollmentToken,
  GitDiffFile,
  GitDiffResponse,
  GitFileStatus,
  GitStatusResponse,
  GortexHookMode,
  GortexStatus,
  HarnessInfo,
  McpServerConfig,
  PermissionMode,
  PromptOption,
  PromptRequest,
  Sandbox,
  SecretAccountSlot,
  SkillDefinition,
  Thread,
  Turn,
  TurnEvent,
  UsageMetrics,
  WorktreeMode,
} from '../types/api';

type Rec = Record<string, unknown>;

function asRec(v: unknown): Rec {
  return v && typeof v === 'object' ? (v as Rec) : {};
}

function asStr(v: unknown, fallback = ''): string {
  return typeof v === 'string' ? v : fallback;
}

function asOptStr(v: unknown): string | null {
  return typeof v === 'string' ? v : null;
}

function asNum(v: unknown, fallback = 0): number {
  return typeof v === 'number' && !Number.isNaN(v) ? v : fallback;
}

export function inferToolCategory(name?: string): TurnEvent['tool_category'] {
  if (!name) return 'other';
  const lower = name.toLowerCase();
  if (
    lower.includes('brain') ||
    lower.startsWith('mcp__osbx-brain') ||
    ['orient', 'find_entity', 'get_entity', 'read_query', 'search_knowledge', 'remember', 'correct_graph'].some(
      (t) => lower === t || lower.endsWith(`.${t}`) || lower.endsWith(`__${t}`)
    )
  ) {
    return 'brain_mcp';
  }
  if (lower.includes('gortex')) return 'gortex';
  if (
    lower.includes('bash') ||
    lower.includes('shell') ||
    lower.includes('command') ||
    lower.includes('exec') ||
    lower.includes('terminal')
  ) {
    return 'shell';
  }
  if (
    lower.includes('file') ||
    lower.includes('read') ||
    lower.includes('write') ||
    lower.includes('edit') ||
    lower.includes('grep') ||
    lower.includes('glob') ||
    lower.includes('patch')
  ) {
    return 'file';
  }
  if (lower.startsWith('mcp__') || lower.includes('mcp')) return 'mcp';
  return 'other';
}

export function normalizeUsage(raw: unknown): UsageMetrics | undefined {
  if (!raw || typeof raw !== 'object') return undefined;
  const r = asRec(raw);
  return {
    input_tokens: asNum(r.input_tokens, 0),
    output_tokens: asNum(r.output_tokens, 0),
    cache_read_tokens: typeof r.cache_read_tokens === 'number' ? r.cache_read_tokens : undefined,
    cost_usd: typeof r.cost_usd === 'number' ? r.cost_usd : undefined,
  };
}

export function normalizeGortexStatus(raw: unknown): GortexStatus {
  const r = asRec(raw);
  const trackedRaw = Array.isArray(r.tracked_workspaces)
    ? r.tracked_workspaces
    : Array.isArray(r.tracked_paths)
    ? r.tracked_paths
    : [];
  return {
    available: Boolean(r.available),
    running: Boolean(r.running),
    version: asOptStr(r.version),
    endpoint: asStr(r.endpoint, 'http://127.0.0.1:7411'),
    hook_mode: (asStr(r.hook_mode, 'none') as GortexHookMode) || 'none',
    tracked_workspaces: trackedRaw.map((x) => String(x)),
    indexed_files: typeof r.indexed_files === 'number' ? r.indexed_files : undefined,
    indexed_symbols: typeof r.indexed_symbols === 'number' ? r.indexed_symbols : undefined,
    last_error: asOptStr(r.last_error ?? r.error),
  };
}

export function normalizeSandbox(raw: unknown): Sandbox {
  const r = asRec(raw);
  const git = asRec(r.git);
  const rawStatus = asStr(r.status, 'offline');
  const status: Sandbox['status'] =
    rawStatus === 'online'
      ? 'online'
      : rawStatus === 'connecting'
      ? 'connecting'
      : 'offline';

  const harnesses: HarnessInfo[] = Array.isArray(r.harnesses)
    ? r.harnesses.map((item) => {
        const h = asRec(item);
        const caps = asRec(h.capabilities);
        const modelsRaw = Array.isArray(h.models)
          ? h.models
          : Array.isArray(caps.models)
          ? caps.models
          : [];
        return {
          id: asStr(h.id, 'claude'),
          name: asStr(h.name) || undefined,
          binary_path: asStr(h.binary_path) || undefined,
          version: asStr(h.version) || undefined,
          protocol: asStr(h.protocol) || undefined,
          available: typeof h.available === 'boolean' ? h.available : true,
          models: modelsRaw.map((m) => String(m)),
        };
      })
    : [];

  const secret_slots: SecretAccountSlot[] = Array.isArray(r.secret_slots)
    ? r.secret_slots.map((item) => {
        const s = asRec(item);
        return {
          slot: asStr(s.slot),
          provider: asStr(s.provider, 'osbx'),
          label: asStr(s.label ?? s.account_name) || undefined,
          is_default: Boolean(s.is_default),
        };
      })
    : [];

  return {
    id: asStr(r.id),
    project_id: asOptStr(r.project_id),
    name: asStr(r.name, 'sandbox'),
    status,
    workspace_path: asStr(r.workspace_path, '/workspace'),
    git_remote: asOptStr(r.git_remote ?? git.remote_url),
    git_branch: asOptStr(r.git_branch ?? git.branch),
    harnesses,
    secret_slots,
    gortex: r.gortex ? normalizeGortexStatus(r.gortex) : null,
    mcp_synced: typeof r.mcp_synced === 'boolean' ? r.mcp_synced : Boolean(r.mcp_bridge_url),
    mcp_endpoints: Array.isArray(r.mcp_endpoints)
      ? (r.mcp_endpoints as Sandbox['mcp_endpoints'])
      : undefined,
    last_seen_at: asOptStr(r.last_seen_at),
    created_at: asStr(r.created_at, new Date().toISOString()),
  };
}

export function normalizeEnrollmentToken(raw: unknown, plaintext?: string): EnrollmentToken {
  const r = asRec(raw);
  return {
    id: asStr(r.id),
    label: asStr(r.label, 'token'),
    token: plaintext ?? (typeof r.token === 'string' ? r.token : undefined),
    token_prefix: asStr(r.token_prefix) || undefined,
    project_id: asOptStr(r.project_id),
    reusable: Boolean(r.reusable),
    used_count: asNum(r.used_count ?? r.use_count, 0),
    expires_at: asOptStr(r.expires_at),
    revoked_at: asOptStr(r.revoked_at),
    created_at: asStr(r.created_at, new Date().toISOString()),
  };
}

export function normalizeThread(raw: unknown): Thread {
  const r = asRec(raw);
  const rawStatus = asStr(r.status, 'idle');
  const status: Thread['status'] =
    rawStatus === 'working' || rawStatus === 'running'
      ? 'working'
      : rawStatus === 'waiting_approval' || rawStatus === 'waiting_for_input'
      ? 'waiting_approval'
      : rawStatus === 'error'
      ? 'error'
      : 'idle';

  return {
    id: asStr(r.id),
    project_id: asStr(r.project_id),
    sandbox_id: asStr(r.sandbox_id),
    title: asStr(r.title, 'Untitled Thread'),
    status,
    worktree_mode: (asStr(r.worktree_mode, 'workspace_root') as WorktreeMode) || 'workspace_root',
    worktree_path: asOptStr(r.worktree_path),
    branch: asOptStr(r.branch),
    harness: asStr(r.harness ?? r.harness_id, 'claude'),
    model: asOptStr(r.model),
    effort: (asOptStr(r.effort) as EffortLevel | null) ?? null,
    permission_mode: (asOptStr(r.permission_mode) as PermissionMode | null) ?? null,
    osbx_account_slot: asOptStr(r.osbx_account_slot),
    native_session_id: asOptStr(r.native_session_id),
    created_at: asStr(r.created_at, new Date().toISOString()),
    updated_at: asStr(r.updated_at, new Date().toISOString()),
  };
}

export function normalizeTurn(raw: unknown, events: TurnEvent[] = []): Turn {
  const r = asRec(raw);
  const rawStatus = asStr(r.status, 'running');
  const status: Turn['status'] =
    rawStatus === 'queued'
      ? 'queued'
      : rawStatus === 'completed'
      ? 'completed'
      : rawStatus === 'interrupted'
      ? 'interrupted'
      : rawStatus === 'error' || rawStatus === 'failed'
      ? 'error'
      : 'running';

  const existingEvents = Array.isArray(r.events)
    ? r.events.map((ev, idx) =>
        normalizeTurnEvent(ev, {
          thread_id: asStr(r.thread_id),
          turn_id: asStr(r.id),
          seq: idx + 1,
        })
      )
    : [];

  return {
    id: asStr(r.id),
    thread_id: asStr(r.thread_id),
    prompt: asStr(r.prompt),
    harness: asStr(r.harness ?? r.harness_id, 'claude'),
    model: asOptStr(r.model),
    effort: (asOptStr(r.effort) as EffortLevel | null) ?? null,
    permission_mode: (asOptStr(r.permission_mode) as PermissionMode | null) ?? null,
    osbx_account_slot: asOptStr(r.osbx_account_slot),
    status,
    usage: normalizeUsage(r.usage) ?? null,
    created_at: asStr(r.created_at, new Date().toISOString()),
    completed_at: asOptStr(r.completed_at),
    events: events.length > 0 ? events : existingEvents,
  };
}

export function normalizeTurnEvent(
  raw: unknown,
  meta?: { id?: string; thread_id?: string; turn_id?: string; seq?: number; timestamp?: string }
): TurnEvent {
  const r = asRec(raw);
  // Handle TurnEventRecord wrapper ({ id, thread_id, turn_id, seq, event_type, payload, created_at })
  const inner = r.payload && typeof r.payload === 'object' ? asRec(r.payload) : r;

  const type = asStr(inner.type ?? r.event_type, 'assistant_delta') as TurnEvent['type'];
  const thread_id = asStr(meta?.thread_id ?? r.thread_id ?? inner.thread_id);
  const turn_id = asStr(meta?.turn_id ?? r.turn_id ?? inner.turn_id);
  const seq = asNum(meta?.seq ?? r.seq ?? inner.seq, 0);
  const timestamp = asStr(
    meta?.timestamp ?? r.created_at ?? r.timestamp ?? inner.timestamp,
    new Date().toISOString()
  );
  const id = asStr(
    meta?.id ?? r.id ?? inner.id,
    `ev-${turn_id || 't'}-${seq}-${Math.random().toString(36).slice(2, 6)}`
  );

  const toolName = asStr(inner.tool_name ?? inner.name) || undefined;
  const toolCategory =
    (inner.tool_category as TurnEvent['tool_category']) ?? inferToolCategory(toolName);

  // Format tool_output (server sends Option<serde_json::Value> on ToolEnd)
  let toolOutput: string | undefined;
  const rawOut = inner.tool_output ?? inner.output;
  if (typeof rawOut === 'string') {
    toolOutput = rawOut;
  } else if (rawOut !== undefined && rawOut !== null) {
    try {
      toolOutput = JSON.stringify(rawOut, null, 2);
    } catch {
      toolOutput = String(rawOut);
    }
  }

  let toolStatus = inner.tool_status as TurnEvent['tool_status'];
  if (!toolStatus) {
    if (type === 'tool_start' || type === 'tool_output') {
      toolStatus = 'running';
    } else if (type === 'tool_end') {
      toolStatus = inner.is_error ? 'error' : 'success';
    }
  }

  // Construct PromptRequest from either nested `inner.prompt` or flat proto `PromptRequest` fields
  let prompt: PromptRequest | undefined;
  if (inner.prompt && typeof inner.prompt === 'object') {
    prompt = inner.prompt as PromptRequest;
  } else if (type === 'prompt_request') {
    const rawOpts = Array.isArray(inner.options) ? inner.options : [];
    const options: PromptOption[] = rawOpts.length
      ? rawOpts.map((o, idx) => {
          const opt = asRec(o);
          const optId = asStr(opt.id ?? opt.value, `opt-${idx}`);
          return {
            id: optId,
            label: asStr(opt.label, optId),
            description: asStr(opt.description) || undefined,
            style:
              opt.style === 'primary' || opt.style === 'danger' || opt.style === 'secondary'
                ? opt.style
                : optId.toLowerCase().includes('deny') || optId.toLowerCase().includes('reject')
                ? 'danger'
                : idx === 0
                ? 'primary'
                : 'secondary',
          };
        })
      : [
          { id: 'allow_once', label: 'Allow Once', style: 'primary' },
          { id: 'deny', label: 'Deny', style: 'danger' },
        ];
    const rawKind = asStr(inner.kind, 'approval').toLowerCase();
    prompt = {
      req_id: asStr(inner.request_id ?? inner.req_id, id),
      kind: rawKind === 'question' ? 'question' : 'approval',
      title: asStr(inner.title, 'Agent requires input'),
      description: asStr(inner.message ?? inner.description) || undefined,
      tool_name: toolName,
      tool_input: inner.tool_input ?? inner.input,
      options,
      allow_free_text: true,
    };
  }

  const text =
    typeof inner.text === 'string'
      ? inner.text
      : typeof inner.delta === 'string'
      ? inner.delta
      : type === 'turn_complete' && typeof inner.final_text === 'string'
      ? inner.final_text
      : undefined;

  return {
    id,
    thread_id,
    turn_id,
    seq,
    type,
    timestamp,
    text,
    tool_call_id: asStr(inner.tool_call_id) || undefined,
    tool_name: toolName,
    tool_category: toolCategory,
    tool_input: inner.tool_input ?? inner.input,
    tool_output: toolOutput,
    tool_status: toolStatus,
    duration_ms: typeof inner.duration_ms === 'number' ? inner.duration_ms : undefined,
    prompt,
    usage: normalizeUsage(inner.usage),
    error:
      type === 'turn_error'
        ? asStr(inner.error ?? inner.message, 'Turn error')
        : asStr(inner.error) || undefined,
  };
}

export function normalizeAgentSetup(raw: unknown, fallbackProjectId: string): AgentSetupProfile {
  const r = asRec(raw);
  const project_id = asStr(r.project_id, fallbackProjectId);

  // If already in UI shape (demo mode), preserve cleanly while ensuring presets exist
  const hasProtoInstructions = Array.isArray(r.instructions);
  const hasProtoPresets = Array.isArray(r.harness_presets);

  const autoWireBrain =
    typeof r.auto_wire_brain_mcp === 'boolean' ? r.auto_wire_brain_mcp : true;
  const autoWireGortex =
    typeof r.auto_wire_gortex_mcp === 'boolean' ? r.auto_wire_gortex_mcp : true;

  const rawServers = Array.isArray(r.mcp_servers) ? r.mcp_servers : [];
  const mappedServers: McpServerConfig[] = rawServers.map((item, idx) => {
    const s = asRec(item);
    const transportRaw = asStr(s.transport, 'http').toLowerCase();
    return {
      id: asStr(s.id, `mcp-${asStr(s.name, String(idx))}`),
      name: asStr(s.name, `server-${idx}`),
      transport: transportRaw === 'stdio' ? 'stdio' : 'http',
      url: asStr(s.url) || undefined,
      command: asStr(s.command) || undefined,
      args: Array.isArray(s.args) ? s.args.map((a) => String(a)) : undefined,
      env: s.env && typeof s.env === 'object' ? (s.env as Record<string, string>) : undefined,
      enabled: typeof s.enabled === 'boolean' ? s.enabled : true,
      auto_managed: Boolean(s.auto_managed ?? s.managed),
      description: asStr(s.description) || undefined,
    };
  });

  // Ensure auto-wired Brain MCP & Gortex MCP appear visibly in the MCP table
  const hasBrain = mappedServers.some((m) => m.name === 'brain-mcp' || m.name === 'osbx-brain');
  const hasGortex = mappedServers.some((m) => m.name === 'gortex-mcp' || m.name === 'gortex');
  const mcp_servers: McpServerConfig[] = [
    ...(!hasBrain
      ? [
          {
            id: 'mcp-brain',
            name: 'brain-mcp',
            transport: 'http' as const,
            url: 'http://127.0.0.1:7420/mcp',
            enabled: autoWireBrain,
            auto_managed: true,
            description: 'Auto-wired local Brain MCP bridge tunneled to osbx-code-server',
          },
        ]
      : []),
    ...(!hasGortex
      ? [
          {
            id: 'mcp-gortex',
            name: 'gortex-mcp',
            transport: 'http' as const,
            url: 'http://127.0.0.1:7411/mcp',
            enabled: autoWireGortex,
            auto_managed: true,
            description: 'Auto-wired in-sandbox Gortex AST & symbol intelligence MCP',
          },
        ]
      : []),
    ...mappedServers,
  ];

  // Instructions
  let instructions_markdown = asStr(r.instructions_markdown);
  let instructions_target: 'user_level' | 'repo_file' =
    r.instructions_target === 'repo_file' ? 'repo_file' : 'user_level';
  if (hasProtoInstructions) {
    const blocks = (r.instructions as unknown[]).map(asRec);
    instructions_markdown = blocks
      .filter((b) => b.enabled !== false)
      .map((b) => asStr(b.content))
      .filter(Boolean)
      .join('\n\n');
    const firstTarget = asStr(blocks[0]?.target);
    if (firstTarget === 'repo_file') {
      instructions_target = 'repo_file';
    }
  }

  // Skills
  const skills: SkillDefinition[] = Array.isArray(r.skills)
    ? r.skills.map((item, idx) => {
        const sk = asRec(item);
        return {
          id: asStr(sk.id, `sk-${asStr(sk.name, String(idx))}`),
          name: asStr(sk.name, `skill-${idx}`),
          description: asStr(sk.description),
          content: asStr(sk.content),
          enabled: typeof sk.enabled === 'boolean' ? sk.enabled : true,
          source: sk.source === 'brain' ? 'brain' : 'project',
        };
      })
    : [];

  // Presets
  const rawPresetsObj = r.presets && typeof r.presets === 'object' ? asRec(r.presets) : null;
  const firstProtoPreset =
    hasProtoPresets && (r.harness_presets as unknown[]).length > 0
      ? asRec((r.harness_presets as unknown[])[0])
      : null;

  const presets = {
    default_harness: asStr(
      rawPresetsObj?.default_harness ?? r.default_harness ?? firstProtoPreset?.harness_id,
      'claude'
    ),
    default_model: asStr(
      rawPresetsObj?.default_model ?? firstProtoPreset?.model,
      'claude-sonnet-4-5'
    ),
    default_effort: (asStr(
      rawPresetsObj?.default_effort ?? firstProtoPreset?.effort,
      'high'
    ) as EffortLevel) || 'high',
    default_permission_mode: (asStr(
      rawPresetsObj?.default_permission_mode ?? firstProtoPreset?.permission_mode,
      'default'
    ) as PermissionMode) || 'default',
    default_account_slot: asOptStr(
      rawPresetsObj?.default_account_slot ?? firstProtoPreset?.default_account_slot
    ),
    allowed_account_slots: Array.isArray(rawPresetsObj?.allowed_account_slots)
      ? (rawPresetsObj.allowed_account_slots as string[])
      : Array.isArray(firstProtoPreset?.allowed_account_slots)
      ? (firstProtoPreset.allowed_account_slots as string[])
      : [],
  };

  return {
    project_id,
    mcp_servers,
    instructions_markdown,
    instructions_target,
    skills,
    presets,
    updated_at: asStr(r.updated_at) || undefined,
  };
}

export function serializeAgentSetupUpdate(profile: AgentSetupProfile): Record<string, unknown> {
  const brainEntry = profile.mcp_servers.find(
    (m) => m.auto_managed && (m.name === 'brain-mcp' || m.name === 'osbx-brain')
  );
  const gortexEntry = profile.mcp_servers.find(
    (m) => m.auto_managed && (m.name === 'gortex-mcp' || m.name === 'gortex')
  );

  // Exclude auto-wired brain/gortex entries from custom mcp_servers so they aren't duplicated
  const customMcpServers = profile.mcp_servers
    .filter((m) => !m.auto_managed)
    .map((m) => ({
      name: m.name,
      transport: m.transport,
      url: m.url ?? null,
      command: m.command ?? null,
      args: m.args ?? [],
      env: m.env ?? {},
      headers: {},
      enabled: m.enabled,
      managed: false,
    }));

  const instructions = profile.instructions_markdown.trim()
    ? [
        {
          id: 'managed-default',
          title: 'Project Instructions',
          target: profile.instructions_target === 'repo_file' ? 'repo_file' : 'all',
          content: profile.instructions_markdown,
          enabled: true,
        },
      ]
    : [];

  const skills = profile.skills.map((s) => ({
    name: s.name,
    description: s.description,
    content: s.content,
    enabled: s.enabled,
  }));

  return {
    mcp_servers: customMcpServers,
    instructions,
    skills,
    default_harness: profile.presets.default_harness,
    harness_presets: [
      {
        harness_id: profile.presets.default_harness,
        model: profile.presets.default_model || null,
        effort: profile.presets.default_effort,
        permission_mode: profile.presets.default_permission_mode,
        default_account_slot: profile.presets.default_account_slot || null,
        allowed_account_slots: profile.presets.allowed_account_slots ?? [],
        extra_args: [],
      },
    ],
    auto_wire_brain_mcp: brainEntry ? brainEntry.enabled : true,
    auto_wire_gortex_mcp: gortexEntry ? gortexEntry.enabled : true,
  };
}

function deriveGitFileStatusChar(f: Rec): GitFileStatus['status'] {
  if (typeof f.status === 'string' && ['M', 'A', 'D', 'R', '?', 'U'].includes(f.status)) {
    return f.status as GitFileStatus['status'];
  }
  if (f.untracked) return '?';
  const wt = asStr(f.worktree_status).trim();
  const idx = asStr(f.index_status).trim();
  const code = (wt && wt !== '.' ? wt : idx).charAt(0).toUpperCase();
  if (code === 'A' || code === 'D' || code === 'R' || code === 'U' || code === '?') {
    return code;
  }
  return 'M';
}

export function normalizeGitStatus(raw: unknown): GitStatusResponse {
  const r = asRec(raw);
  const files: GitFileStatus[] = Array.isArray(r.files)
    ? r.files.map((item) => {
        const f = asRec(item);
        return {
          path: asStr(f.path),
          status: deriveGitFileStatusChar(f),
          staged: Boolean(f.staged),
          additions: asNum(f.additions, 0),
          deletions: asNum(f.deletions, 0),
        };
      })
    : [];
  const clean =
    typeof r.clean === 'boolean'
      ? r.clean
      : typeof r.dirty === 'boolean'
      ? !r.dirty
      : files.length === 0;
  return {
    branch: asStr(r.branch, 'HEAD'),
    ahead: asNum(r.ahead, 0),
    behind: asNum(r.behind, 0),
    worktree_path: asStr(r.worktree_path) || undefined,
    clean,
    files,
  };
}

export function normalizeGitDiff(raw: unknown): GitDiffResponse {
  const r = asRec(raw);
  const files: GitDiffFile[] = Array.isArray(r.files)
    ? r.files.map((item) => {
        const f = asRec(item);
        const diffText = asStr(f.diff ?? f.patch);
        let status: GitDiffFile['status'] = 'M';
        if (typeof f.status === 'string' && ['M', 'A', 'D', 'R', '?'].includes(f.status)) {
          status = f.status as GitDiffFile['status'];
        } else if (f.old_path && f.old_path !== f.path) {
          status = 'R';
        } else if (diffText.includes('--- /dev/null') || (asNum(f.additions, 0) > 0 && asNum(f.deletions, 0) === 0 && diffText.includes('new file mode'))) {
          status = 'A';
        } else if (diffText.includes('+++ /dev/null') || diffText.includes('deleted file mode')) {
          status = 'D';
        }
        return {
          path: asStr(f.path),
          old_path: asStr(f.old_path) || undefined,
          status,
          additions: asNum(f.additions, 0),
          deletions: asNum(f.deletions, 0),
          diff: diffText,
        };
      })
    : [];

  return {
    files,
    raw_diff: asStr(r.raw_diff ?? r.unified_diff) || undefined,
  };
}

export function normalizeBrainLlmConfig(raw: unknown): BrainLlmConfig {
  const r = asRec(raw);
  const providerRaw = asStr(r.provider, 'openai_compatible');
  const provider: BrainLlmProviderType =
    providerRaw === 'anthropic'
      ? 'anthropic'
      : providerRaw === 'ollama'
      ? 'ollama'
      : 'openai_compatible';
  return {
    provider,
    base_url: asStr(r.base_url) || undefined,
    model: asStr(r.model),
    api_key_env: asStr(r.api_key_env ?? r.api_key_ref) || undefined,
    api_key_set: Boolean(r.api_key_set || r.api_key || r.api_key_ref || r.api_key_env),
  };
}

export function normalizeBrainIndexJob(raw: unknown): BrainIndexJob {
  const r = asRec(raw);
  const rawState = asStr(r.status ?? r.state, 'queued');
  const status: BrainIndexJob['status'] =
    rawState === 'running'
      ? 'running'
      : rawState === 'completed'
      ? 'completed'
      : rawState === 'failed'
      ? 'failed'
      : 'queued';

  const filesTotal = asNum(r.files_total, 0);
  const filesScanned = asNum(r.files_scanned, 0);
  const progress_pct =
    typeof r.progress_pct === 'number'
      ? r.progress_pct
      : status === 'completed'
      ? 100
      : filesTotal > 0
      ? Math.round((filesScanned / filesTotal) * 100)
      : status === 'running'
      ? 25
      : 0;

  return {
    id: asStr(r.id ?? r.job_id, `job-${Date.now()}`),
    brain_id: asStr(r.brain_id),
    project_id: asOptStr(r.project_id),
    mode: r.mode === 'full' ? 'full' : 'incremental',
    status,
    progress_pct,
    stage: asStr(r.stage ?? r.message) || undefined,
    nodes_upserted: typeof r.nodes_upserted === 'number' ? r.nodes_upserted : undefined,
    edges_upserted: typeof r.edges_upserted === 'number' ? r.edges_upserted : undefined,
    used_gortex: Boolean(r.used_gortex),
    started_at: asStr(r.started_at, new Date().toISOString()),
    finished_at: asOptStr(r.finished_at),
    error: asOptStr(r.error),
  };
}

export function normalizeBrain(raw: unknown): Brain {
  const r = asRec(raw);
  const rawIdx = asStr(r.indexing_status, 'idle');
  const indexing_status: Brain['indexing_status'] =
    rawIdx === 'indexing' || rawIdx === 'running' || rawIdx === 'queued'
      ? 'indexing'
      : rawIdx === 'error' || rawIdx === 'failed'
      ? 'error'
      : 'idle';

  return {
    id: asStr(r.id),
    name: asStr(r.name, 'Brain'),
    description: asOptStr(r.description),
    indexing_status,
    llm_config: normalizeBrainLlmConfig(r.llm_config),
    projects: Array.isArray(r.projects) ? (r.projects as Brain['projects']) : [],
    node_count: typeof r.node_count === 'number' ? r.node_count : undefined,
    edge_count: typeof r.edge_count === 'number' ? r.edge_count : undefined,
    document_count: typeof r.document_count === 'number' ? r.document_count : undefined,
    active_job: r.active_job ? normalizeBrainIndexJob(r.active_job) : null,
    created_at: asStr(r.created_at, new Date().toISOString()),
    updated_at: asStr(r.updated_at, new Date().toISOString()),
  };
}

export function normalizeBrainSubgraph(raw: unknown, fallbackBrainId: string): BrainSubgraph {
  const r = asRec(raw);
  const nodes: BrainGraphNode[] = Array.isArray(r.nodes)
    ? r.nodes.map((item) => {
        const n = asRec(item);
        const evidence = Array.isArray(n.evidence)
          ? n.evidence.map((e) => String(e)).filter(Boolean).join(', ') || undefined
          : asStr(n.evidence) || undefined;
        return {
          id: asStr(n.id),
          label: (asStr(n.label, 'Concept') as BrainNodeType) || 'Concept',
          name: asStr(n.name, asStr(n.id)),
          description: asStr(n.description),
          aliases: Array.isArray(n.aliases) ? n.aliases.map((a) => String(a)) : undefined,
          repo: asStr(n.repo),
          evidence,
          confidence: typeof n.confidence === 'number' ? n.confidence : undefined,
          indexed_sha: asStr(n.indexed_sha) || undefined,
          updated_at: asStr(n.updated_at) || undefined,
          created_by: asStr(n.created_by) || undefined,
        };
      })
    : [];

  const edges: BrainGraphEdge[] = Array.isArray(r.edges)
    ? r.edges.map((item, idx) => {
        const e = asRec(item);
        const evidence = Array.isArray(e.evidence)
          ? e.evidence.map((x) => String(x)).filter(Boolean).join(', ') || undefined
          : asStr(e.evidence) || undefined;
        return {
          id: asStr(e.id, `e-${idx}`),
          source: asStr(e.source),
          target: asStr(e.target),
          type: (asStr(e.type ?? e.edge_type, 'RELATES_TO') as BrainEdgeType) || 'RELATES_TO',
          description: asStr(e.description) || undefined,
          evidence,
          confidence: typeof e.confidence === 'number' ? e.confidence : undefined,
        };
      })
    : [];

  return {
    brain_id: asStr(r.brain_id, fallbackBrainId),
    nodes,
    edges,
  };
}

export function normalizeBrainDocument(raw: unknown): BrainDocument {
  const r = asRec(raw);
  const meta = asRec(r.metadata);
  return {
    id: asStr(r.id),
    brain_id: asStr(r.brain_id),
    project_id: asOptStr(r.project_id),
    kind: (asStr(r.kind, 'doc') as BrainDocumentKind) || 'doc',
    title: asStr(r.title, 'Untitled'),
    content: asStr(r.content),
    repo_slug: asOptStr(r.repo_slug ?? meta.repo_slug ?? meta.repo),
    linked_node_ids: Array.isArray(r.linked_node_ids)
      ? r.linked_node_ids.map(String)
      : undefined,
    status: r.status === 'archived' ? 'archived' : 'active',
    created_at: asStr(r.created_at, new Date().toISOString()),
    updated_at: asStr(r.updated_at, new Date().toISOString()),
  };
}

export function normalizeBrainSearchHit(raw: unknown, brainId: string): BrainSearchHit {
  const r = asRec(raw);
  if (r.document && typeof r.document === 'object') {
    return {
      document: normalizeBrainDocument(r.document),
      rrf_score: Number(asNum(r.rrf_score ?? r.score, 0).toFixed(3)),
      lexical_rank: typeof r.lexical_rank === 'number' ? r.lexical_rank : undefined,
      vector_rank: typeof r.vector_rank === 'number' ? r.vector_rank : undefined,
      snippet: asStr(r.snippet) || undefined,
    };
  }

  // Flat server BrainSearchHit: { id, kind, doc_kind, title, snippet, repo, score, ... }
  const rawId = asStr(r.id);
  const cleanId = rawId.replace(/^(notes|doc|skill|memory|node|file):/, '');
  const docKind = (asStr(r.doc_kind, 'doc') as BrainDocumentKind) || 'doc';
  const doc: BrainDocument = {
    id: cleanId || rawId,
    brain_id: brainId,
    kind: docKind,
    title: asStr(r.title, cleanId || 'Result'),
    content: asStr(r.snippet),
    repo_slug: asOptStr(r.repo),
    status: 'active',
    created_at: new Date().toISOString(),
    updated_at: new Date().toISOString(),
  };

  return {
    document: doc,
    rrf_score: Number(asNum(r.score ?? r.rrf_score, 0).toFixed(3)),
    snippet: asStr(r.snippet) || undefined,
  };
}

export function normalizeBrainGraphFlag(raw: unknown): BrainGraphFlag {
  const r = asRec(raw);
  const evidence = Array.isArray(r.evidence)
    ? r.evidence.map((e) => String(e)).filter(Boolean).join(', ')
    : asStr(r.evidence);
  const rawStatus = asStr(r.status, 'pending');
  const status: BrainGraphFlag['status'] =
    rawStatus === 'verified'
      ? 'verified'
      : rawStatus === 'applied'
      ? 'applied'
      : rawStatus === 'rejected'
      ? 'rejected'
      : rawStatus === 'dismissed'
      ? 'dismissed'
      : 'pending';

  return {
    id: asStr(r.id),
    brain_id: asStr(r.brain_id),
    node_id: asStr(r.node_id) || undefined,
    edge_id: asStr(r.edge_id) || undefined,
    target_name: asStr(r.target_name ?? r.node_id ?? r.edge_id, 'Graph Entity'),
    reason: asStr(r.reason ?? r.issue),
    evidence: evidence || '—',
    status,
    submitted_by: asStr(r.submitted_by, 'agent'),
    created_at: asStr(r.created_at, new Date().toISOString()),
  };
}
