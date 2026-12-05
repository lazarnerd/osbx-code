import type {
  AgentSetupProfile,
  Brain,
  BrainCypherResult,
  BrainDocument,
  BrainDocumentKind,
  BrainGraphFlag,
  BrainIndexJob,
  BrainLlmConfig,
  BrainSearchHit,
  BrainSubgraph,
  EffortLevel,
  EnrollmentToken,
  GitDiffResponse,
  GitStatusResponse,
  GortexHookMode,
  GortexQueryResponse,
  GortexStatus,
  HarnessId,
  PermissionMode,
  Project,
  Sandbox,
  Thread,
  Turn,
  TurnEvent,
  TurnMode,
  WorktreeMode,
} from '../types/api';
import {
  normalizeAgentSetup,
  normalizeBrain,
  normalizeBrainDocument,
  normalizeBrainGraphFlag,
  normalizeBrainIndexJob,
  normalizeBrainSearchHit,
  normalizeBrainSubgraph,
  normalizeEnrollmentToken,
  normalizeGitDiff,
  normalizeGitStatus,
  normalizeGortexStatus,
  normalizeSandbox,
  normalizeThread,
  normalizeTurn,
  normalizeTurnEvent,
  serializeAgentSetupUpdate,
} from './normalize';

const AUTH_TOKEN_KEY = 'osbx_code_auth_token';

export class ApiError extends Error {
  status: number;
  isNetwork: boolean;
  body?: unknown;

  constructor(message: string, status = 0, isNetwork = false, body?: unknown) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.isNetwork = isNetwork;
    this.body = body;
  }
}

export function getStoredAuthToken(): string {
  try {
    return localStorage.getItem(AUTH_TOKEN_KEY) ?? '';
  } catch {
    return '';
  }
}

export function setStoredAuthToken(token: string): void {
  try {
    if (token.trim()) {
      localStorage.setItem(AUTH_TOKEN_KEY, token.trim());
    } else {
      localStorage.removeItem(AUTH_TOKEN_KEY);
    }
  } catch {
    // ignore storage errors
  }
}

function unwrapList<T>(data: unknown): T[] {
  if (Array.isArray(data)) return data as T[];
  if (data && typeof data === 'object') {
    const record = data as Record<string, unknown>;
    for (const key of [
      'items',
      'data',
      'projects',
      'sandboxes',
      'threads',
      'brains',
      'documents',
      'tokens',
      'hits',
      'flags',
      'turns',
    ]) {
      if (Array.isArray(record[key])) return record[key] as T[];
    }
  }
  return [];
}

function extractErrorMessage(payload: unknown, status: number): string {
  if (payload && typeof payload === 'object') {
    const rec = payload as Record<string, unknown>;
    if (typeof rec.error === 'string' && rec.error) return rec.error;
    if (rec.error && typeof rec.error === 'object') {
      const errObj = rec.error as Record<string, unknown>;
      if (typeof errObj.message === 'string' && errObj.message) return errObj.message;
      if (typeof errObj.code === 'string' && errObj.code) return errObj.code;
    }
    if (typeof rec.message === 'string' && rec.message) return rec.message;
  } else if (typeof payload === 'string' && payload.trim()) {
    return payload.trim();
  }
  return `HTTP ${status}`;
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);
  if (!headers.has('Content-Type') && init.body !== undefined) {
    headers.set('Content-Type', 'application/json');
  }
  const token = getStoredAuthToken();
  if (token && !headers.has('Authorization')) {
    headers.set('Authorization', `Bearer ${token}`);
  }

  let res: Response;
  try {
    res = await fetch(path, { ...init, headers });
  } catch (err) {
    throw new ApiError(
      err instanceof Error ? err.message : 'Unable to reach osbx-code-server',
      0,
      true
    );
  }

  if (res.status === 204) {
    return undefined as T;
  }

  const contentType = res.headers.get('content-type') ?? '';
  const isJson = contentType.includes('application/json');
  const payload = isJson ? await res.json().catch(() => null) : await res.text().catch(() => '');

  if (!res.ok) {
    throw new ApiError(extractErrorMessage(payload, res.status), res.status, false, payload);
  }

  return payload as T;
}

function serializeLlmConfig(cfg?: BrainLlmConfig): Record<string, unknown> | undefined {
  if (!cfg) return undefined;
  return {
    provider: cfg.provider,
    base_url: cfg.base_url || null,
    model: cfg.model,
    api_key_ref: cfg.api_key_env || null,
    api_key: cfg.api_key || null,
  };
}

export const api = {
  // Projects
  async listProjects(): Promise<Project[]> {
    return unwrapList<Project>(await request('/api/v1/projects'));
  },
  async createProject(body: {
    name: string;
    slug?: string;
    description?: string;
    repo_url?: string;
    default_branch?: string;
    brain_id?: string | null;
  }): Promise<Project> {
    return request<Project>('/api/v1/projects', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  },
  async updateProject(id: string, body: Partial<Project>): Promise<Project> {
    return request<Project>(`/api/v1/projects/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    });
  },
  async deleteProject(id: string): Promise<void> {
    return request<void>(`/api/v1/projects/${encodeURIComponent(id)}`, { method: 'DELETE' });
  },

  // Sandboxes & Enrollment
  async listSandboxes(): Promise<Sandbox[]> {
    return unwrapList<unknown>(await request('/api/v1/sandboxes')).map(normalizeSandbox);
  },
  async deleteSandbox(id: string): Promise<void> {
    return request<void>(`/api/v1/sandboxes/${encodeURIComponent(id)}`, { method: 'DELETE' });
  },
  async listEnrollmentTokens(): Promise<EnrollmentToken[]> {
    return unwrapList<unknown>(await request('/api/v1/sandboxes/enrollment-tokens')).map((t) =>
      normalizeEnrollmentToken(t)
    );
  },
  async createEnrollmentToken(body: {
    label: string;
    project_id?: string | null;
    reusable?: boolean;
    expires_in_hours?: number | null;
  }): Promise<EnrollmentToken> {
    const raw = await request<Record<string, unknown>>('/api/v1/sandboxes/enrollment-tokens', {
      method: 'POST',
      body: JSON.stringify({
        label: body.label,
        project_id: body.project_id ?? null,
        reusable: Boolean(body.reusable),
        expires_in_secs: body.expires_in_hours ? body.expires_in_hours * 3600 : null,
      }),
    });
    // Server returns { token: EnrollmentToken, plaintext_token: string }
    if (raw && typeof raw === 'object' && raw.token && typeof raw.token === 'object') {
      const plaintext = typeof raw.plaintext_token === 'string' ? raw.plaintext_token : undefined;
      return normalizeEnrollmentToken(raw.token, plaintext);
    }
    return normalizeEnrollmentToken(raw);
  },
  async revokeEnrollmentToken(tokenId: string): Promise<void> {
    return request<void>(
      `/api/v1/sandboxes/enrollment-tokens/${encodeURIComponent(tokenId)}`,
      { method: 'DELETE' }
    );
  },

  // Project Agent Setup (bidirectional translation with proto AgentSetupProfile)
  async getProjectSetup(projectId: string): Promise<AgentSetupProfile> {
    const raw = await request<unknown>(`/api/v1/projects/${encodeURIComponent(projectId)}/setup`);
    return normalizeAgentSetup(raw, projectId);
  },
  async putProjectSetup(
    projectId: string,
    profile: AgentSetupProfile
  ): Promise<AgentSetupProfile> {
    const payload = serializeAgentSetupUpdate(profile);
    const raw = await request<unknown>(`/api/v1/projects/${encodeURIComponent(projectId)}/setup`, {
      method: 'PUT',
      body: JSON.stringify(payload),
    });
    return normalizeAgentSetup(raw, projectId);
  },

  // Threads & Turns
  async listThreads(projectId?: string): Promise<Thread[]> {
    const qs = projectId ? `?project_id=${encodeURIComponent(projectId)}` : '';
    return unwrapList<unknown>(await request(`/api/v1/threads${qs}`)).map(normalizeThread);
  },
  async createThread(body: {
    project_id: string;
    sandbox_id: string;
    title?: string;
    worktree_mode: WorktreeMode;
    branch?: string;
    harness: HarnessId;
    model?: string;
    effort?: EffortLevel;
    permission_mode?: PermissionMode;
    osbx_account_slot?: string;
  }): Promise<Thread> {
    const raw = await request<unknown>('/api/v1/threads', {
      method: 'POST',
      body: JSON.stringify({
        project_id: body.project_id,
        sandbox_id: body.sandbox_id,
        title: body.title,
        worktree_mode: body.worktree_mode,
        branch: body.branch,
        harness_id: body.harness,
        model: body.model,
        effort: body.effort,
        permission_mode: body.permission_mode,
        osbx_account_slot: body.osbx_account_slot,
      }),
    });
    return normalizeThread(raw);
  },
  async updateThread(id: string, body: Partial<Thread>): Promise<Thread> {
    const payload: Record<string, unknown> = { ...body };
    if (body.harness !== undefined) {
      payload.harness_id = body.harness;
    }
    const raw = await request<unknown>(`/api/v1/threads/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(payload),
    });
    return normalizeThread(raw);
  },
  async deleteThread(id: string): Promise<void> {
    return request<void>(`/api/v1/threads/${encodeURIComponent(id)}`, { method: 'DELETE' });
  },
  async listThreadTurns(threadId: string): Promise<Turn[]> {
    // Primary endpoint: GET /api/v1/threads/:id/events returns { thread_id, turns, events }
    try {
      const res = await request<Record<string, unknown>>(
        `/api/v1/threads/${encodeURIComponent(threadId)}/events`
      );
      const rawTurns = Array.isArray(res?.turns) ? res.turns : [];
      const rawEvents = Array.isArray(res?.events) ? res.events : [];
      const eventsByTurn = new Map<string, TurnEvent[]>();
      for (const rec of rawEvents) {
        const ev = normalizeTurnEvent(rec, { thread_id: threadId });
        if (!ev.turn_id) continue;
        const list = eventsByTurn.get(ev.turn_id) ?? [];
        list.push(ev);
        eventsByTurn.set(ev.turn_id, list);
      }
      return rawTurns.map((t) => {
        const id = t && typeof t === 'object' ? String((t as Record<string, unknown>).id ?? '') : '';
        return normalizeTurn(t, eventsByTurn.get(id) ?? []);
      });
    } catch {
      // Fallback to GET /api/v1/threads/:id/turns
      const list = unwrapList<unknown>(
        await request(`/api/v1/threads/${encodeURIComponent(threadId)}/turns`)
      );
      return list.map((t) => normalizeTurn(t, []));
    }
  },
  async startTurn(
    threadId: string,
    body: {
      prompt: string;
      harness?: HarnessId;
      model?: string;
      effort?: EffortLevel;
      permission_mode?: PermissionMode;
      osbx_account_slot?: string;
      mode?: TurnMode;
    }
  ): Promise<Turn> {
    const raw = await request<unknown>(`/api/v1/threads/${encodeURIComponent(threadId)}/turns`, {
      method: 'POST',
      body: JSON.stringify({
        prompt: body.prompt,
        harness_id: body.harness,
        model: body.model,
        effort: body.effort,
        permission_mode: body.permission_mode,
        osbx_account_slot: body.osbx_account_slot,
        steer: body.mode === 'steer',
      }),
    });
    return normalizeTurn(raw, []);
  },
  async interruptThread(threadId: string): Promise<void> {
    return request<void>(`/api/v1/threads/${encodeURIComponent(threadId)}/interrupt`, {
      method: 'POST',
    });
  },
  async respondToPrompt(
    threadId: string,
    reqId: string,
    body: { decision: string; message?: string; approved?: boolean }
  ): Promise<void> {
    return request<void>(
      `/api/v1/threads/${encodeURIComponent(threadId)}/prompts/${encodeURIComponent(reqId)}/respond`,
      {
        method: 'POST',
        body: JSON.stringify({
          approved: body.approved,
          answer: body.message ?? body.decision,
          selected_options: [body.decision],
        }),
      }
    );
  },

  // Thread Git Status & Diff
  async getThreadGitStatus(threadId: string): Promise<GitStatusResponse> {
    const raw = await request<unknown>(
      `/api/v1/threads/${encodeURIComponent(threadId)}/git/status`
    );
    return normalizeGitStatus(raw);
  },
  async getThreadGitDiff(threadId: string, file?: string): Promise<GitDiffResponse> {
    const qs = file ? `?path=${encodeURIComponent(file)}` : '';
    const raw = await request<unknown>(
      `/api/v1/threads/${encodeURIComponent(threadId)}/git/diff${qs}`
    );
    return normalizeGitDiff(raw);
  },

  // Gortex Code Intelligence Proxy
  async getGortexStatus(sandboxId: string): Promise<GortexStatus> {
    const raw = await request<unknown>(
      `/api/v1/sandboxes/${encodeURIComponent(sandboxId)}/gortex/status`
    );
    return normalizeGortexStatus(raw);
  },
  async setGortexHookMode(sandboxId: string, hook_mode: GortexHookMode): Promise<GortexStatus> {
    const raw = await request<unknown>(
      `/api/v1/sandboxes/${encodeURIComponent(sandboxId)}/gortex/hook-mode`,
      {
        method: 'PUT',
        body: JSON.stringify({ mode: hook_mode, hook_mode }),
      }
    );
    return normalizeGortexStatus(raw);
  },
  async queryGortex(
    sandboxId: string,
    body: {
      endpoint?: string;
      query?: string;
      symbol?: string;
      files?: string[];
      kind?: 'search' | 'callers' | 'callees' | 'impact';
    }
  ): Promise<GortexQueryResponse> {
    const raw = await request<unknown>(
      `/api/v1/sandboxes/${encodeURIComponent(sandboxId)}/gortex/query`,
      {
        method: 'POST',
        body: JSON.stringify(body),
      }
    );
    const rec = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
    return {
      query_type: body.kind ?? 'search',
      symbols: Array.isArray(rec.symbols)
        ? (rec.symbols as GortexQueryResponse['symbols'])
        : Array.isArray(rec.results)
        ? (rec.results as GortexQueryResponse['symbols'])
        : undefined,
      impact: Array.isArray(rec.impact)
        ? (rec.impact as GortexQueryResponse['impact'])
        : Array.isArray(rec.affected)
        ? (rec.affected as GortexQueryResponse['impact'])
        : undefined,
      raw,
    };
  },

  // Brains
  async listBrains(): Promise<Brain[]> {
    return unwrapList<unknown>(await request('/api/v1/brains')).map(normalizeBrain);
  },
  async createBrain(body: {
    name: string;
    description?: string;
    llm_config: BrainLlmConfig;
  }): Promise<Brain> {
    const raw = await request<unknown>('/api/v1/brains', {
      method: 'POST',
      body: JSON.stringify({
        name: body.name,
        description: body.description,
        llm_config: serializeLlmConfig(body.llm_config),
      }),
    });
    return normalizeBrain(raw);
  },
  async updateBrain(id: string, body: Partial<Brain>): Promise<Brain> {
    const payload: Record<string, unknown> = {};
    if (body.name !== undefined) payload.name = body.name;
    if (body.description !== undefined) payload.description = body.description;
    if (body.llm_config !== undefined) payload.llm_config = serializeLlmConfig(body.llm_config);
    const raw = await request<unknown>(`/api/v1/brains/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(payload),
    });
    return normalizeBrain(raw);
  },
  async deleteBrain(id: string): Promise<void> {
    return request<void>(`/api/v1/brains/${encodeURIComponent(id)}`, { method: 'DELETE' });
  },
  async bindProjectToBrain(
    brainId: string,
    projectId: string,
    action: 'bind' | 'unbind' = 'bind'
  ): Promise<void> {
    return request<void>(
      `/api/v1/brains/${encodeURIComponent(brainId)}/projects/${encodeURIComponent(projectId)}`,
      {
        method: action === 'bind' ? 'POST' : 'DELETE',
        body: action === 'bind' ? JSON.stringify({}) : undefined,
      }
    );
  },
  async triggerBrainIndex(
    brainId: string,
    body: { mode: 'incremental' | 'full'; project_id?: string }
  ): Promise<BrainIndexJob> {
    const raw = await request<unknown>(`/api/v1/brains/${encodeURIComponent(brainId)}/index`, {
      method: 'POST',
      body: JSON.stringify(body),
    });
    return normalizeBrainIndexJob(raw);
  },
  async getBrainGraph(
    brainId: string,
    params?: { repo?: string; node_type?: string; limit?: number }
  ): Promise<BrainSubgraph> {
    const search = new URLSearchParams();
    if (params?.repo) search.set('repo', params.repo);
    if (params?.node_type) search.set('node_type', params.node_type);
    if (params?.limit) search.set('limit', String(params.limit));
    const qs = search.toString() ? `?${search.toString()}` : '';
    const raw = await request<unknown>(`/api/v1/brains/${encodeURIComponent(brainId)}/graph${qs}`);
    return normalizeBrainSubgraph(raw, brainId);
  },
  async queryBrainCypher(brainId: string, query: string): Promise<BrainCypherResult> {
    return request<BrainCypherResult>(`/api/v1/brains/${encodeURIComponent(brainId)}/query`, {
      method: 'POST',
      body: JSON.stringify({ cypher: query }),
    });
  },
  async listBrainDocuments(
    brainId: string,
    kind?: BrainDocumentKind
  ): Promise<BrainDocument[]> {
    const qs = kind ? `?kind=${encodeURIComponent(kind)}` : '';
    return unwrapList<unknown>(
      await request(`/api/v1/brains/${encodeURIComponent(brainId)}/documents${qs}`)
    ).map(normalizeBrainDocument);
  },
  async createBrainDocument(
    brainId: string,
    body: {
      kind: BrainDocumentKind;
      title: string;
      content: string;
      project_id?: string | null;
      repo_slug?: string | null;
    }
  ): Promise<BrainDocument> {
    const raw = await request<unknown>(
      `/api/v1/brains/${encodeURIComponent(brainId)}/documents`,
      {
        method: 'POST',
        body: JSON.stringify({
          kind: body.kind,
          title: body.title,
          content: body.content,
          project_id: body.project_id ?? null,
          metadata: body.repo_slug ? { repo_slug: body.repo_slug } : {},
        }),
      }
    );
    return normalizeBrainDocument(raw);
  },
  async updateBrainDocument(
    brainId: string,
    docId: string,
    body: Partial<BrainDocument>
  ): Promise<BrainDocument> {
    const raw = await request<unknown>(
      `/api/v1/brains/${encodeURIComponent(brainId)}/documents/${encodeURIComponent(docId)}`,
      {
        method: 'PATCH',
        body: JSON.stringify({
          title: body.title,
          content: body.content,
          status: body.status,
        }),
      }
    );
    return normalizeBrainDocument(raw);
  },
  async deleteBrainDocument(brainId: string, docId: string): Promise<void> {
    return request<void>(
      `/api/v1/brains/${encodeURIComponent(brainId)}/documents/${encodeURIComponent(docId)}`,
      { method: 'DELETE' }
    );
  },
  async searchBrainKnowledge(
    brainId: string,
    query: string,
    kind?: BrainDocumentKind | 'all'
  ): Promise<BrainSearchHit[]> {
    const params = new URLSearchParams({ q: query });
    if (kind && kind !== 'all') params.set('kind', kind);
    return unwrapList<unknown>(
      await request(`/api/v1/brains/${encodeURIComponent(brainId)}/search?${params.toString()}`)
    ).map((h) => normalizeBrainSearchHit(h, brainId));
  },
  async listBrainGraphFlags(brainId: string): Promise<BrainGraphFlag[]> {
    return unwrapList<unknown>(
      await request(`/api/v1/brains/${encodeURIComponent(brainId)}/flags`).catch(() => [])
    ).map(normalizeBrainGraphFlag);
  },
  async updateBrainGraphFlag(
    brainId: string,
    flagId: string,
    status: 'verified' | 'applied' | 'rejected'
  ): Promise<BrainGraphFlag> {
    const raw = await request<unknown>(
      `/api/v1/brains/${encodeURIComponent(brainId)}/flags/${encodeURIComponent(flagId)}`,
      {
        method: 'PATCH',
        body: JSON.stringify({ status }),
      }
    );
    return normalizeBrainGraphFlag(raw);
  },
};
