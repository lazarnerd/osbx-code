// Canonical API & Realtime types aligned with docs/DESIGN.md Section 5, 6, 7, 8

export type WorktreeMode = 'workspace_root' | 'worktree';
export type HarnessId = 'claude' | 'agy' | string;
export type PermissionMode = 'default' | 'acceptEdits' | 'plan' | 'bypassPermissions';
export type EffortLevel = 'low' | 'medium' | 'high' | 'max';
export type TurnMode = 'send' | 'queue' | 'steer';

export type GortexHookMode = 'enrich' | 'nudge' | 'consult-unlock' | 'deny' | 'none';

export type BrainDocumentKind = 'notes' | 'doc' | 'skill' | 'memory';

export type BrainNodeType =
  | 'Repository'
  | 'Service'
  | 'APIEndpoint'
  | 'Capability'
  | 'UsageContract'
  | 'Workflow'
  | 'Database'
  | 'DatabaseTable'
  | 'ExternalService'
  | 'Concept';

export type BrainEdgeType =
  | 'OWNS'
  | 'CALLS'
  | 'CALLS_WITH_CONTRACT'
  | 'PROVIDES_CAPABILITY'
  | 'USES_CAPABILITY'
  | 'READS'
  | 'WRITES'
  | 'TOUCHES'
  | 'CALLER'
  | 'CALLEE'
  | 'RELATES_TO';

export interface Project {
  id: string;
  name: string;
  slug: string;
  description?: string | null;
  repo_url?: string | null;
  default_branch?: string | null;
  brain_id?: string | null;
  created_at: string;
  updated_at: string;
}

export interface HarnessInfo {
  id: HarnessId;
  name?: string;
  binary_path?: string;
  version?: string;
  protocol?: 'stream-json' | 'acp' | 'pty' | string;
  available: boolean;
  models?: string[];
}

export interface SecretAccountSlot {
  slot: string; // e.g., "anthropic:personal", "anthropic:work", "gemini"
  provider: string;
  label?: string;
  is_default?: boolean;
}

export interface GortexStatus {
  available: boolean;
  running: boolean;
  version?: string | null;
  endpoint?: string;
  hook_mode: GortexHookMode;
  tracked_workspaces: string[];
  indexed_files?: number;
  indexed_symbols?: number;
  last_error?: string | null;
}

export interface Sandbox {
  id: string;
  project_id?: string | null;
  name: string;
  status: 'online' | 'offline' | 'connecting';
  workspace_path: string;
  git_remote?: string | null;
  git_branch?: string | null;
  harnesses: HarnessInfo[];
  secret_slots: SecretAccountSlot[];
  gortex?: GortexStatus | null;
  mcp_synced?: boolean;
  mcp_endpoints?: Array<{
    name: string;
    url: string;
    managed: boolean;
    status: 'connected' | 'synced' | 'offline';
  }>;
  last_seen_at?: string | null;
  created_at: string;
}

export interface EnrollmentToken {
  id: string;
  label: string;
  token?: string; // returned on creation
  token_prefix?: string;
  project_id?: string | null;
  reusable: boolean;
  used_count: number;
  expires_at?: string | null;
  revoked_at?: string | null;
  created_at: string;
}

export interface McpServerConfig {
  id: string;
  name: string;
  transport: 'http' | 'stdio';
  url?: string;
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  enabled: boolean;
  auto_managed?: boolean;
  description?: string;
}

export interface SkillDefinition {
  id: string;
  name: string;
  description: string;
  content: string;
  enabled: boolean;
  source?: 'project' | 'brain';
}

export interface HarnessPresets {
  default_harness: HarnessId;
  default_model: string;
  default_effort: EffortLevel;
  default_permission_mode: PermissionMode;
  default_account_slot?: string | null;
  allowed_account_slots: string[];
}

export interface AgentSetupProfile {
  project_id: string;
  mcp_servers: McpServerConfig[];
  instructions_markdown: string;
  instructions_target: 'user_level' | 'repo_file';
  skills: SkillDefinition[];
  presets: HarnessPresets;
  updated_at?: string;
}

export interface Thread {
  id: string;
  project_id: string;
  sandbox_id: string;
  title: string;
  status: 'idle' | 'working' | 'waiting_approval' | 'error';
  worktree_mode: WorktreeMode;
  worktree_path?: string | null;
  branch?: string | null;
  harness: HarnessId;
  model?: string | null;
  effort?: EffortLevel | null;
  permission_mode?: PermissionMode | null;
  osbx_account_slot?: string | null;
  native_session_id?: string | null;
  created_at: string;
  updated_at: string;
}

export interface PromptOption {
  id: string;
  label: string;
  description?: string;
  style?: 'primary' | 'danger' | 'secondary';
}

export interface PromptRequest {
  req_id: string;
  kind: 'approval' | 'question';
  title: string;
  description?: string;
  tool_name?: string;
  tool_input?: unknown;
  options: PromptOption[];
  allow_free_text?: boolean;
  resolved?: boolean;
  resolution?: string;
}

export interface UsageMetrics {
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens?: number;
  cost_usd?: number;
}

export type TurnEventType =
  | 'user_message'
  | 'assistant_delta'
  | 'thinking_delta'
  | 'tool_start'
  | 'tool_output'
  | 'tool_end'
  | 'prompt_request'
  | 'prompt_resolved'
  | 'turn_complete'
  | 'turn_error'
  | 'usage';

export interface TurnEvent {
  id: string;
  thread_id: string;
  turn_id: string;
  seq: number;
  type: TurnEventType;
  timestamp: string;
  text?: string;
  tool_call_id?: string;
  tool_name?: string;
  tool_category?: 'file' | 'shell' | 'brain_mcp' | 'gortex' | 'mcp' | 'other';
  tool_input?: unknown;
  tool_output?: string;
  tool_status?: 'running' | 'success' | 'error';
  duration_ms?: number;
  prompt?: PromptRequest;
  usage?: UsageMetrics;
  error?: string;
}

export interface Turn {
  id: string;
  thread_id: string;
  prompt: string;
  harness: HarnessId;
  model?: string | null;
  effort?: EffortLevel | null;
  permission_mode?: PermissionMode | null;
  osbx_account_slot?: string | null;
  status: 'queued' | 'running' | 'completed' | 'interrupted' | 'error';
  usage?: UsageMetrics | null;
  created_at: string;
  completed_at?: string | null;
  events: TurnEvent[];
}

export interface GitFileStatus {
  path: string;
  status: 'M' | 'A' | 'D' | 'R' | '?' | 'U';
  staged?: boolean;
  additions: number;
  deletions: number;
}

export interface GitStatusResponse {
  branch: string;
  ahead?: number;
  behind?: number;
  worktree_path?: string;
  clean: boolean;
  files: GitFileStatus[];
}

export interface GitDiffFile {
  path: string;
  old_path?: string;
  status: 'M' | 'A' | 'D' | 'R' | '?';
  additions: number;
  deletions: number;
  diff: string;
}

export interface GitDiffResponse {
  files: GitDiffFile[];
  raw_diff?: string;
}

export interface GortexSymbolMatch {
  id: string;
  name: string;
  kind: string; // function, struct, method, trait, component, module
  file: string;
  line: number;
  signature?: string;
  callers?: Array<{ name: string; file: string; line: number }>;
  callees?: Array<{ name: string; file: string; line: number }>;
}

export interface GortexImpactEntry {
  file: string;
  symbol: string;
  distance: number;
  risk: 'high' | 'medium' | 'low';
  reason: string;
}

export interface GortexQueryResponse {
  query_type: string;
  symbols?: GortexSymbolMatch[];
  impact?: GortexImpactEntry[];
  raw?: unknown;
}

export type BrainLlmProviderType = 'openai_compatible' | 'anthropic' | 'ollama';

export interface BrainLlmConfig {
  provider: BrainLlmProviderType;
  base_url?: string;
  model: string;
  api_key_env?: string;
  api_key_set?: boolean;
  api_key?: string;
}

export interface BrainProjectBinding {
  brain_id: string;
  project_id: string;
  repo_slug: string;
  git_url?: string | null;
  last_indexed_sha?: string | null;
  last_indexed_at?: string | null;
}

export interface BrainIndexJob {
  id: string;
  brain_id: string;
  project_id?: string | null;
  mode: 'incremental' | 'full';
  status: 'queued' | 'running' | 'completed' | 'failed';
  progress_pct: number;
  stage?: string;
  nodes_upserted?: number;
  edges_upserted?: number;
  used_gortex?: boolean;
  started_at: string;
  finished_at?: string | null;
  error?: string | null;
}

export interface Brain {
  id: string;
  name: string;
  description?: string | null;
  indexing_status: 'idle' | 'indexing' | 'error';
  llm_config: BrainLlmConfig;
  projects: BrainProjectBinding[];
  node_count?: number;
  edge_count?: number;
  document_count?: number;
  active_job?: BrainIndexJob | null;
  created_at: string;
  updated_at: string;
}

export interface BrainGraphNode {
  id: string;
  label: BrainNodeType;
  name: string;
  description: string;
  aliases?: string[];
  repo: string;
  evidence?: string; // file:line
  confidence?: number;
  indexed_sha?: string;
  updated_at?: string;
  created_by?: string;
}

export interface BrainGraphEdge {
  id: string;
  source: string;
  target: string;
  type: BrainEdgeType;
  description?: string;
  evidence?: string;
  confidence?: number;
}

export interface BrainSubgraph {
  brain_id: string;
  nodes: BrainGraphNode[];
  edges: BrainGraphEdge[];
}

export interface BrainCypherResult {
  columns: string[];
  rows: unknown[][];
  execution_ms?: number;
}

export interface BrainDocument {
  id: string;
  brain_id: string;
  project_id?: string | null;
  kind: BrainDocumentKind;
  title: string;
  content: string;
  repo_slug?: string | null;
  linked_node_ids?: string[];
  status?: 'active' | 'archived';
  created_at: string;
  updated_at: string;
}

export interface BrainSearchHit {
  document: BrainDocument;
  rrf_score: number;
  lexical_rank?: number;
  vector_rank?: number;
  snippet?: string;
}

export interface BrainGraphFlag {
  id: string;
  brain_id: string;
  node_id?: string;
  edge_id?: string;
  target_name: string;
  reason: string;
  evidence: string; // file:line
  status: 'pending' | 'verified' | 'applied' | 'rejected' | 'dismissed';
  submitted_by: string;
  created_at: string;
}

// Browser WebSocket protocol (/api/v1/events/ws)
export type BrowserClientMessage =
  | { type: 'Subscribe'; channels: string[] }
  | { type: 'Unsubscribe'; channels: string[] }
  | {
      type: 'PtyOpen';
      pty_id: string;
      sandbox_id: string;
      thread_id?: string;
      cwd?: string;
      cols: number;
      rows: number;
    }
  | { type: 'PtyResize'; pty_id: string; cols: number; rows: number }
  | { type: 'PtyData'; pty_id: string; data: string }
  | { type: 'PtyClose'; pty_id: string };

export type BrowserServerEvent =
  | { type: 'TurnEvent'; thread_id: string; event: TurnEvent }
  | { type: 'ThreadUpdated'; thread: Thread }
  | { type: 'TurnUpdated'; turn: Turn }
  | { type: 'SandboxUpdated'; sandbox: Sandbox }
  | {
      type: 'SandboxStatusChanged';
      sandbox_id: string;
      status: 'online' | 'offline' | 'connecting';
      last_seen_at?: string | null;
    }
  | { type: 'GortexStatusUpdated'; sandbox_id: string; status: GortexStatus }
  | { type: 'BrainIndexProgress'; job: BrainIndexJob }
  | { type: 'PtyData'; pty_id: string; data: string }
  | { type: 'PtyExit'; pty_id: string; code?: number }
  | { type: 'Error'; message: string };
