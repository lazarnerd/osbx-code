import React, { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { api, ApiError, getStoredAuthToken, setStoredAuthToken } from '../lib/api';
import {
  DEMO_AGENT_SETUP,
  DEMO_BRAIN_DOCUMENTS,
  DEMO_BRAIN_FLAGS,
  DEMO_BRAIN_GRAPH,
  DEMO_BRAINS,
  DEMO_ENROLLMENT_TOKENS,
  DEMO_PROJECTS,
  DEMO_SANDBOXES,
  DEMO_THREADS,
  DEMO_TURNS,
} from '../lib/demoData';
import { realtimeClient, type WsConnectionState } from '../lib/ws';
import type {
  AgentSetupProfile,
  Brain,
  BrainDocument,
  BrainGraphFlag,
  BrainSubgraph,
  BrowserServerEvent,
  EnrollmentToken,
  GortexHookMode,
  Project,
  Sandbox,
  Thread,
  Turn,
  TurnEvent,
} from '../types/api';

export type MainView = 'thread' | 'brains' | 'setup' | 'settings';
export type InspectorTab = 'diff' | 'gortex' | 'sandbox';
export type ThemeMode = 'dark' | 'light';
export type BackendMode = 'connecting' | 'live' | 'offline' | 'demo';

export interface ToastItem {
  id: string;
  title: string;
  detail?: string;
  tone?: 'info' | 'success' | 'warning' | 'error';
}

interface AppContextValue {
  theme: ThemeMode;
  toggleTheme: () => void;
  authToken: string;
  saveAuthToken: (token: string) => void;
  backendMode: BackendMode;
  wsState: WsConnectionState;
  backendError: string | null;
  enableDemoMode: () => void;
  retryLiveConnection: () => Promise<void>;

  // Navigation & layout
  activeView: MainView;
  setActiveView: (v: MainView) => void;
  sidebarOpen: boolean;
  setSidebarOpen: React.Dispatch<React.SetStateAction<boolean>>;
  inspectorOpen: boolean;
  setInspectorOpen: React.Dispatch<React.SetStateAction<boolean>>;
  inspectorTab: InspectorTab;
  setInspectorTab: (t: InspectorTab) => void;
  terminalOpen: boolean;
  setTerminalOpen: React.Dispatch<React.SetStateAction<boolean>>;
  commandPaletteOpen: boolean;
  setCommandPaletteOpen: React.Dispatch<React.SetStateAction<boolean>>;

  // Core collections
  projects: Project[];
  sandboxes: Sandbox[];
  threads: Thread[];
  brains: Brain[];
  enrollmentTokens: EnrollmentToken[];
  turnsByThread: Record<string, Turn[]>;

  // Selections
  selectedProjectId: string | null;
  setSelectedProjectId: (id: string | null) => void;
  selectedThreadId: string | null;
  selectThread: (threadId: string) => void;
  selectedBrainId: string | null;
  setSelectedBrainId: (id: string | null) => void;

  activeThread: Thread | null;
  activeSandbox: Sandbox | null;
  activeProject: Project | null;
  activeBrainForProject: Brain | null;

  // Mutations & actions
  refreshAll: () => Promise<void>;
  refreshThreadTurns: (threadId: string) => Promise<void>;
  createProject: (input: {
    name: string;
    slug?: string;
    description?: string;
    repo_url?: string;
    default_branch?: string;
  }) => Promise<Project | null>;
  createThread: (input: {
    project_id: string;
    sandbox_id: string;
    title?: string;
    worktree_mode: 'workspace_root' | 'worktree';
    branch?: string;
    harness: string;
    model?: string;
    effort?: 'low' | 'medium' | 'high' | 'max';
    permission_mode?: 'default' | 'acceptEdits' | 'plan' | 'bypassPermissions';
    osbx_account_slot?: string;
  }) => Promise<Thread | null>;
  sendTurn: (
    threadId: string,
    payload: {
      prompt: string;
      harness?: string;
      model?: string;
      effort?: 'low' | 'medium' | 'high' | 'max';
      permission_mode?: 'default' | 'acceptEdits' | 'plan' | 'bypassPermissions';
      osbx_account_slot?: string;
      mode?: 'send' | 'queue' | 'steer';
    }
  ) => Promise<void>;
  interruptThread: (threadId: string) => Promise<void>;
  respondToPrompt: (
    threadId: string,
    reqId: string,
    decision: string,
    message?: string
  ) => Promise<void>;
  updateGortexHookMode: (sandboxId: string, mode: GortexHookMode) => Promise<void>;
  createEnrollmentToken: (input: {
    label: string;
    project_id?: string | null;
    reusable: boolean;
  }) => Promise<EnrollmentToken | null>;
  revokeEnrollmentToken: (tokenId: string) => Promise<void>;
  revokeSandbox: (sandboxId: string) => Promise<void>;

  // Brains mutations
  setBrains: React.Dispatch<React.SetStateAction<Brain[]>>;
  demoGraph: BrainSubgraph;
  demoDocuments: BrainDocument[];
  setDemoDocuments: React.Dispatch<React.SetStateAction<BrainDocument[]>>;
  demoFlags: BrainGraphFlag[];
  setDemoFlags: React.Dispatch<React.SetStateAction<BrainGraphFlag[]>>;
  demoSetupByProject: Record<string, AgentSetupProfile>;
  setDemoSetupByProject: React.Dispatch<React.SetStateAction<Record<string, AgentSetupProfile>>>;

  // Toasts
  toasts: ToastItem[];
  pushToast: (toast: Omit<ToastItem, 'id'>) => void;
  dismissToast: (id: string) => void;
}

const AppContext = createContext<AppContextValue | null>(null);

const THEME_KEY = 'osbx_code_theme';

export const AppProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const [theme, setTheme] = useState<ThemeMode>(() => {
    try {
      const saved = localStorage.getItem(THEME_KEY);
      if (saved === 'light' || saved === 'dark') return saved;
    } catch {
      // ignore
    }
    return 'dark';
  });

  const [authToken, setAuthTokenState] = useState<string>(() => getStoredAuthToken());
  const [backendMode, setBackendMode] = useState<BackendMode>('connecting');
  const [backendError, setBackendError] = useState<string | null>(null);
  const [wsState, setWsState] = useState<WsConnectionState>('closed');

  const [activeView, setActiveView] = useState<MainView>('thread');
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>('diff');
  const [terminalOpen, setTerminalOpen] = useState(false);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);

  const [projects, setProjects] = useState<Project[]>([]);
  const [sandboxes, setSandboxes] = useState<Sandbox[]>([]);
  const [threads, setThreads] = useState<Thread[]>([]);
  const [brains, setBrains] = useState<Brain[]>([]);
  const [enrollmentTokens, setEnrollmentTokens] = useState<EnrollmentToken[]>([]);
  const [turnsByThread, setTurnsByThread] = useState<Record<string, Turn[]>>({});

  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [selectedThreadId, setSelectedThreadId] = useState<string | null>(null);
  const [selectedBrainId, setSelectedBrainId] = useState<string | null>(null);

  const [demoDocuments, setDemoDocuments] = useState<BrainDocument[]>(DEMO_BRAIN_DOCUMENTS);
  const [demoFlags, setDemoFlags] = useState<BrainGraphFlag[]>(DEMO_BRAIN_FLAGS);
  const [demoSetupByProject, setDemoSetupByProject] =
    useState<Record<string, AgentSetupProfile>>(DEMO_AGENT_SETUP);

  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const backendModeRef = useRef<BackendMode>(backendMode);
  backendModeRef.current = backendMode;

  const pushToast = useCallback((toast: Omit<ToastItem, 'id'>) => {
    const id = `toast-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setToasts((prev) => [...prev.slice(-3), { ...toast, id }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 4200);
  }, []);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  // Theme sync
  useEffect(() => {
    const root = document.documentElement;
    if (theme === 'dark') {
      root.classList.add('dark');
    } else {
      root.classList.remove('dark');
    }
    try {
      localStorage.setItem(THEME_KEY, theme);
    } catch {
      // ignore
    }
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === 'dark' ? 'light' : 'dark'));
  }, []);

  const saveAuthToken = useCallback(
    (token: string) => {
      setStoredAuthToken(token);
      setAuthTokenState(token);
      pushToast({ title: token ? 'Auth token updated' : 'Auth token cleared', tone: 'info' });
    },
    [pushToast]
  );

  // Global keyboard shortcuts (Cmd/Ctrl+K, Cmd/Ctrl+J terminal, Cmd/Ctrl+I inspector)
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setCommandPaletteOpen((open) => !open);
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'j') {
        e.preventDefault();
        setTerminalOpen((open) => !open);
      } else if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'i') {
        e.preventDefault();
        setInspectorOpen((open) => !open);
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, []);

  const applyDemoData = useCallback(() => {
    setProjects(DEMO_PROJECTS);
    setSandboxes(DEMO_SANDBOXES);
    setThreads(DEMO_THREADS);
    setBrains(DEMO_BRAINS);
    setEnrollmentTokens(DEMO_ENROLLMENT_TOKENS);
    setTurnsByThread(DEMO_TURNS);
    setSelectedProjectId((prev) => prev ?? DEMO_PROJECTS[0]?.id ?? null);
    setSelectedThreadId((prev) => prev ?? DEMO_THREADS[0]?.id ?? null);
    setSelectedBrainId((prev) => prev ?? DEMO_BRAINS[0]?.id ?? null);
  }, []);

  const enableDemoMode = useCallback(() => {
    setBackendMode('demo');
    setBackendError(null);
    applyDemoData();
    pushToast({
      title: 'Demo Workspace Active',
      detail: 'Exploring interactive sample sandboxes, threads, Gortex & Brain graph.',
      tone: 'info',
    });
  }, [applyDemoData, pushToast]);

  const refreshThreadTurns = useCallback(async (threadId: string) => {
    if (backendModeRef.current === 'demo') return;
    try {
      const turns = await api.listThreadTurns(threadId);
      setTurnsByThread((prev) => ({ ...prev, [threadId]: turns }));
    } catch {
      // ignore if endpoint not populated yet
    }
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [projs, sbxs, thrs, brns, toks] = await Promise.all([
        api.listProjects(),
        api.listSandboxes(),
        api.listThreads(),
        api.listBrains().catch(() => [] as Brain[]),
        api.listEnrollmentTokens().catch(() => [] as EnrollmentToken[]),
      ]);
      setProjects(projs);
      setSandboxes(sbxs);
      setThreads(thrs);
      setBrains(brns);
      setEnrollmentTokens(toks);
      setBackendMode('live');
      setBackendError(null);

      setSelectedProjectId((prev) =>
        prev && projs.some((p) => p.id === prev) ? prev : projs[0]?.id ?? null
      );
      setSelectedThreadId((prev) =>
        prev && thrs.some((t) => t.id === prev) ? prev : thrs[0]?.id ?? null
      );
      setSelectedBrainId((prev) =>
        prev && brns.some((b) => b.id === prev) ? prev : brns[0]?.id ?? null
      );
    } catch (err) {
      const msg =
        err instanceof ApiError
          ? err.isNetwork
            ? 'osbx-code-server is unreachable at /api/v1 (expected on 127.0.0.1:4100)'
            : err.message
          : 'Failed to connect to backend';
      setBackendError(msg);
      if (backendModeRef.current !== 'demo') {
        setBackendMode('offline');
      }
    }
  }, []);

  const retryLiveConnection = useCallback(async () => {
    setBackendMode('connecting');
    realtimeClient.connect();
    await refreshAll();
  }, [refreshAll]);

  // Initial load + WS subscription
  useEffect(() => {
    refreshAll();
    realtimeClient.connect();
    const unsubState = realtimeClient.onState(setWsState);
    const unsubEvent = realtimeClient.onEvent((ev: BrowserServerEvent) => {
      if (ev.type === 'SandboxUpdated') {
        setSandboxes((prev) => {
          const exists = prev.some((s) => s.id === ev.sandbox.id);
          return exists
            ? prev.map((s) => (s.id === ev.sandbox.id ? ev.sandbox : s))
            : [...prev, ev.sandbox];
        });
      } else if (ev.type === 'SandboxStatusChanged') {
        setSandboxes((prev) =>
          prev.map((s) =>
            s.id === ev.sandbox_id
              ? {
                  ...s,
                  status: ev.status,
                  last_seen_at: ev.last_seen_at ?? s.last_seen_at,
                }
              : s
          )
        );
      } else if (ev.type === 'ThreadUpdated') {
        setThreads((prev) => {
          const exists = prev.some((t) => t.id === ev.thread.id);
          return exists
            ? prev.map((t) => (t.id === ev.thread.id ? ev.thread : t))
            : [ev.thread, ...prev];
        });
      } else if (ev.type === 'TurnUpdated') {
        setTurnsByThread((prev) => {
          const list = prev[ev.turn.thread_id] ?? [];
          const idx = list.findIndex((t) => t.id === ev.turn.id);
          if (idx === -1) {
            return {
              ...prev,
              [ev.turn.thread_id]: [...list, { ...ev.turn, events: ev.turn.events ?? [] }],
            };
          }
          const updated = [...list];
          updated[idx] = {
            ...updated[idx],
            ...ev.turn,
            events: updated[idx].events ?? [],
          };
          return { ...prev, [ev.turn.thread_id]: updated };
        });
      } else if (ev.type === 'GortexStatusUpdated') {
        setSandboxes((prev) =>
          prev.map((s) => (s.id === ev.sandbox_id ? { ...s, gortex: ev.status } : s))
        );
      } else if (ev.type === 'BrainIndexProgress') {
        setBrains((prev) =>
          prev.map((b) =>
            b.id === ev.job.brain_id
              ? {
                  ...b,
                  indexing_status:
                    ev.job.status === 'running' || ev.job.status === 'queued'
                      ? 'indexing'
                      : ev.job.status === 'failed'
                      ? 'error'
                      : 'idle',
                  active_job: ev.job,
                }
              : b
          )
        );
      } else if (ev.type === 'TurnEvent') {
        const turnEvent: TurnEvent = ev.event;
        setTurnsByThread((prev) => {
          const existing = prev[ev.thread_id] ?? [];
          const idx = existing.findIndex((t) => t.id === turnEvent.turn_id);
          if (idx === -1) {
            const syntheticTurn: Turn = {
              id: turnEvent.turn_id,
              thread_id: ev.thread_id,
              prompt: turnEvent.type === 'user_message' ? turnEvent.text ?? '' : '',
              harness: 'claude',
              status: turnEvent.type === 'turn_complete' ? 'completed' : 'running',
              created_at: turnEvent.timestamp,
              events: [turnEvent],
            };
            return { ...prev, [ev.thread_id]: [...existing, syntheticTurn] };
          }
          const updated = [...existing];
          const target = { ...updated[idx], events: [...(updated[idx].events ?? []), turnEvent] };
          if (turnEvent.type === 'turn_complete') {
            target.status = 'completed';
            target.completed_at = turnEvent.timestamp;
            if (turnEvent.usage) {
              target.usage = turnEvent.usage;
            }
          } else if (turnEvent.type === 'turn_error') {
            target.status = 'error';
          } else if (turnEvent.type === 'usage' && turnEvent.usage) {
            target.usage = turnEvent.usage;
          }
          updated[idx] = target;
          return { ...prev, [ev.thread_id]: updated };
        });
      }
    });

    return () => {
      unsubState();
      unsubEvent();
    };
  }, [refreshAll]);

  // Subscribe to active thread channel & fetch turns when switching threads
  useEffect(() => {
    if (!selectedThreadId) return;
    if (backendMode === 'live') {
      realtimeClient.subscribe([`thread:${selectedThreadId}`]);
      refreshThreadTurns(selectedThreadId);
    }
    return () => {
      if (selectedThreadId) {
        realtimeClient.unsubscribe([`thread:${selectedThreadId}`]);
      }
    };
  }, [selectedThreadId, backendMode, refreshThreadTurns]);

  const selectThread = useCallback((threadId: string) => {
    setSelectedThreadId(threadId);
    setActiveView('thread');
  }, []);

  const activeThread = useMemo(
    () => threads.find((t) => t.id === selectedThreadId) ?? null,
    [threads, selectedThreadId]
  );

  const activeSandbox = useMemo(() => {
    if (activeThread) {
      return sandboxes.find((s) => s.id === activeThread.sandbox_id) ?? null;
    }
    if (selectedProjectId) {
      return sandboxes.find((s) => s.project_id === selectedProjectId) ?? null;
    }
    return sandboxes[0] ?? null;
  }, [activeThread, sandboxes, selectedProjectId]);

  const activeProject = useMemo(() => {
    const pid = activeThread?.project_id ?? selectedProjectId;
    return projects.find((p) => p.id === pid) ?? projects[0] ?? null;
  }, [activeThread, projects, selectedProjectId]);

  const activeBrainForProject = useMemo(() => {
    if (!activeProject) return null;
    if (activeProject.brain_id) {
      return brains.find((b) => b.id === activeProject.brain_id) ?? null;
    }
    return brains.find((b) => b.projects.some((bp) => bp.project_id === activeProject.id)) ?? null;
  }, [activeProject, brains]);

  const createProject = useCallback(
    async (input: {
      name: string;
      slug?: string;
      description?: string;
      repo_url?: string;
      default_branch?: string;
    }) => {
      if (backendMode === 'demo') {
        const slug =
          input.slug?.trim() ||
          input.name
            .toLowerCase()
            .replace(/[^a-z0-9]+/g, '-')
            .replace(/^-|-$/g, '');
        const created: Project = {
          id: `proj-${Date.now()}`,
          name: input.name,
          slug,
          description: input.description ?? null,
          repo_url: input.repo_url ?? null,
          default_branch: input.default_branch || 'main',
          created_at: new Date().toISOString(),
          updated_at: new Date().toISOString(),
        };
        setProjects((prev) => [...prev, created]);
        setSelectedProjectId(created.id);
        pushToast({ title: `Project "${created.name}" created`, tone: 'success' });
        return created;
      }
      try {
        const created = await api.createProject(input);
        setProjects((prev) => [...prev, created]);
        setSelectedProjectId(created.id);
        pushToast({ title: `Project "${created.name}" created`, tone: 'success' });
        return created;
      } catch (err) {
        pushToast({
          title: 'Failed to create project',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
        return null;
      }
    },
    [backendMode, pushToast]
  );

  const createThread = useCallback(
    async (input: {
      project_id: string;
      sandbox_id: string;
      title?: string;
      worktree_mode: 'workspace_root' | 'worktree';
      branch?: string;
      harness: string;
      model?: string;
      effort?: 'low' | 'medium' | 'high' | 'max';
      permission_mode?: 'default' | 'acceptEdits' | 'plan' | 'bypassPermissions';
      osbx_account_slot?: string;
    }) => {
      if (backendMode === 'demo') {
        const id = `thr-${Date.now().toString(36)}`;
        const branch =
          input.branch?.trim() ||
          (input.worktree_mode === 'worktree' ? `feat/${id.slice(-5)}` : 'main');
        const created: Thread = {
          id,
          project_id: input.project_id,
          sandbox_id: input.sandbox_id,
          title: input.title?.trim() || 'New Thread',
          status: 'idle',
          worktree_mode: input.worktree_mode,
          worktree_path:
            input.worktree_mode === 'worktree'
              ? `/home/agent/.osbx-code/worktrees/${id}`
              : '/workspace',
          branch,
          harness: input.harness,
          model: input.model ?? 'claude-sonnet-4-5',
          effort: input.effort ?? 'high',
          permission_mode: input.permission_mode ?? 'default',
          osbx_account_slot: input.osbx_account_slot ?? null,
          created_at: new Date().toISOString(),
          updated_at: new Date().toISOString(),
        };
        setThreads((prev) => [created, ...prev]);
        setTurnsByThread((prev) => ({ ...prev, [created.id]: [] }));
        setSelectedThreadId(created.id);
        setActiveView('thread');
        pushToast({ title: `Thread created (${created.worktree_mode})`, tone: 'success' });
        return created;
      }
      try {
        const created = await api.createThread(input);
        setThreads((prev) => [created, ...prev]);
        setSelectedThreadId(created.id);
        setActiveView('thread');
        return created;
      } catch (err) {
        pushToast({
          title: 'Failed to create thread',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
        return null;
      }
    },
    [backendMode, pushToast]
  );

  const sendTurn = useCallback(
    async (
      threadId: string,
      payload: {
        prompt: string;
        harness?: string;
        model?: string;
        effort?: 'low' | 'medium' | 'high' | 'max';
        permission_mode?: 'default' | 'acceptEdits' | 'plan' | 'bypassPermissions';
        osbx_account_slot?: string;
        mode?: 'send' | 'queue' | 'steer';
      }
    ) => {
      if (backendMode === 'demo') {
        const turnId = `turn-${Date.now()}`;
        const ts = new Date().toISOString();
        const newTurn: Turn = {
          id: turnId,
          thread_id: threadId,
          prompt: payload.prompt,
          harness: payload.harness ?? 'claude',
          model: payload.model,
          effort: payload.effort,
          permission_mode: payload.permission_mode,
          osbx_account_slot: payload.osbx_account_slot,
          status: 'running',
          created_at: ts,
          events: [
            {
              id: `ev-t-${Date.now()}`,
              thread_id: threadId,
              turn_id: turnId,
              seq: 1,
              type: 'thinking_delta',
              timestamp: ts,
              text: `Analyzing request with ${payload.harness ?? 'claude'} (${payload.model ?? 'default'}) using osbx secret slot ${payload.osbx_account_slot ?? 'default'}...`,
            },
          ],
        };
        setTurnsByThread((prev) => ({
          ...prev,
          [threadId]: [...(prev[threadId] ?? []), newTurn],
        }));
        setThreads((prev) =>
          prev.map((t) =>
            t.id === threadId
              ? {
                  ...t,
                  status: 'working',
                  harness: payload.harness ?? t.harness,
                  model: payload.model ?? t.model,
                  effort: payload.effort ?? t.effort,
                  permission_mode: payload.permission_mode ?? t.permission_mode,
                  osbx_account_slot: payload.osbx_account_slot ?? t.osbx_account_slot,
                  updated_at: ts,
                }
              : t
          )
        );

        // Simulate realistic streaming completion in demo mode
        window.setTimeout(() => {
          const replyEvent: TurnEvent = {
            id: `ev-a-${Date.now()}`,
            thread_id: threadId,
            turn_id: turnId,
            seq: 2,
            type: 'assistant_delta',
            timestamp: new Date().toISOString(),
            text: `*(Demo Mode response)* Received your prompt:\n\n> ${payload.prompt}\n\nWhen connected to \`osbx-code-server\`, this dispatches \`POST /api/v1/threads/${threadId}/turns\` over the sandbox agent's outbound WebSocket tunnel with \`HTTPS_PROXY=http://${payload.osbx_account_slot || 'default'}@127.0.0.1:3128\`.`,
          };
          setTurnsByThread((prev) => ({
            ...prev,
            [threadId]: (prev[threadId] ?? []).map((turn) =>
              turn.id === turnId
                ? {
                    ...turn,
                    status: 'completed',
                    completed_at: new Date().toISOString(),
                    usage: { input_tokens: 1240, output_tokens: 185, cost_usd: 0.004 },
                    events: [...turn.events, replyEvent],
                  }
                : turn
            ),
          }));
          setThreads((prev) =>
            prev.map((t) => (t.id === threadId ? { ...t, status: 'idle' } : t))
          );
        }, 700);
        return;
      }

      try {
        const turn = await api.startTurn(threadId, payload);
        setTurnsByThread((prev) => ({
          ...prev,
          [threadId]: [...(prev[threadId] ?? []), turn],
        }));
        setThreads((prev) =>
          prev.map((t) => (t.id === threadId ? { ...t, status: 'working' } : t))
        );
      } catch (err) {
        pushToast({
          title: 'Failed to start turn',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
      }
    },
    [backendMode, pushToast]
  );

  const interruptThread = useCallback(
    async (threadId: string) => {
      if (backendMode === 'demo') {
        setThreads((prev) =>
          prev.map((t) => (t.id === threadId ? { ...t, status: 'idle' } : t))
        );
        pushToast({ title: 'Turn interrupted', tone: 'warning' });
        return;
      }
      try {
        await api.interruptThread(threadId);
        pushToast({ title: 'Interrupt sent to sandbox agent', tone: 'warning' });
      } catch (err) {
        pushToast({
          title: 'Interrupt failed',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
      }
    },
    [backendMode, pushToast]
  );

  const respondToPrompt = useCallback(
    async (threadId: string, reqId: string, decision: string, message?: string) => {
      if (backendMode === 'demo') {
        setTurnsByThread((prev) => ({
          ...prev,
          [threadId]: (prev[threadId] ?? []).map((turn) => ({
            ...turn,
            status: decision === 'deny' ? 'completed' : 'completed',
            events: turn.events.map((ev) =>
              ev.prompt?.req_id === reqId
                ? {
                    ...ev,
                    prompt: {
                      ...ev.prompt,
                      resolved: true,
                      resolution: message ? `${decision}: ${message}` : decision,
                    },
                  }
                : ev
            ),
          })),
        }));
        setThreads((prev) =>
          prev.map((t) => (t.id === threadId ? { ...t, status: 'idle' } : t))
        );
        pushToast({ title: `Prompt responded: ${decision}`, tone: 'success' });
        return;
      }
      try {
        await api.respondToPrompt(threadId, reqId, {
          decision,
          message,
          approved: decision !== 'deny',
        });
        setTurnsByThread((prev) => ({
          ...prev,
          [threadId]: (prev[threadId] ?? []).map((turn) => ({
            ...turn,
            events: turn.events.map((ev) =>
              ev.prompt?.req_id === reqId
                ? {
                    ...ev,
                    prompt: {
                      ...ev.prompt,
                      resolved: true,
                      resolution: message ? `${decision}: ${message}` : decision,
                    },
                  }
                : ev
            ),
          })),
        }));
        pushToast({ title: `Sent response (${decision})`, tone: 'success' });
      } catch (err) {
        pushToast({
          title: 'Failed to respond to prompt',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
      }
    },
    [backendMode, pushToast]
  );

  const updateGortexHookMode = useCallback(
    async (sandboxId: string, mode: GortexHookMode) => {
      if (backendMode === 'demo') {
        setSandboxes((prev) =>
          prev.map((s) =>
            s.id === sandboxId && s.gortex
              ? { ...s, gortex: { ...s.gortex, hook_mode: mode } }
              : s
          )
        );
        pushToast({ title: `Gortex hook_mode → ${mode}`, tone: 'success' });
        return;
      }
      try {
        const updated = await api.setGortexHookMode(sandboxId, mode);
        setSandboxes((prev) =>
          prev.map((s) => (s.id === sandboxId ? { ...s, gortex: updated } : s))
        );
        pushToast({ title: `Gortex hook_mode updated to ${mode}`, tone: 'success' });
      } catch (err) {
        pushToast({
          title: 'Failed to update Gortex hook_mode',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
      }
    },
    [backendMode, pushToast]
  );

  const createEnrollmentToken = useCallback(
    async (input: { label: string; project_id?: string | null; reusable: boolean }) => {
      if (backendMode === 'demo') {
        const raw = `osbx_enr_${Math.random().toString(36).slice(2, 10)}${Math.random()
          .toString(36)
          .slice(2, 10)}`;
        const tok: EnrollmentToken = {
          id: `tok-${Date.now()}`,
          label: input.label || 'sandbox-token',
          token: raw,
          token_prefix: `${raw.slice(0, 14)}...`,
          project_id: input.project_id ?? null,
          reusable: input.reusable,
          used_count: 0,
          created_at: new Date().toISOString(),
        };
        setEnrollmentTokens((prev) => [tok, ...prev]);
        pushToast({ title: 'Enrollment token created', tone: 'success' });
        return tok;
      }
      try {
        const tok = await api.createEnrollmentToken(input);
        setEnrollmentTokens((prev) => [tok, ...prev]);
        pushToast({ title: 'Enrollment token created', tone: 'success' });
        return tok;
      } catch (err) {
        pushToast({
          title: 'Failed to create token',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
        return null;
      }
    },
    [backendMode, pushToast]
  );

  const revokeEnrollmentToken = useCallback(
    async (tokenId: string) => {
      if (backendMode === 'demo') {
        setEnrollmentTokens((prev) => prev.filter((t) => t.id !== tokenId));
        pushToast({ title: 'Enrollment token revoked', tone: 'warning' });
        return;
      }
      try {
        await api.revokeEnrollmentToken(tokenId);
        setEnrollmentTokens((prev) => prev.filter((t) => t.id !== tokenId));
        pushToast({ title: 'Enrollment token revoked', tone: 'warning' });
      } catch (err) {
        pushToast({
          title: 'Failed to revoke token',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
      }
    },
    [backendMode, pushToast]
  );

  const revokeSandbox = useCallback(
    async (sandboxId: string) => {
      if (backendMode === 'demo') {
        setSandboxes((prev) => prev.filter((s) => s.id !== sandboxId));
        pushToast({ title: 'Sandbox credential revoked', tone: 'warning' });
        return;
      }
      try {
        await api.deleteSandbox(sandboxId);
        setSandboxes((prev) => prev.filter((s) => s.id !== sandboxId));
        pushToast({ title: 'Sandbox credential revoked', tone: 'warning' });
      } catch (err) {
        pushToast({
          title: 'Failed to revoke sandbox',
          detail: err instanceof Error ? err.message : String(err),
          tone: 'error',
        });
      }
    },
    [backendMode, pushToast]
  );

  const value: AppContextValue = {
    theme,
    toggleTheme,
    authToken,
    saveAuthToken,
    backendMode,
    wsState,
    backendError,
    enableDemoMode,
    retryLiveConnection,
    activeView,
    setActiveView,
    sidebarOpen,
    setSidebarOpen,
    inspectorOpen,
    setInspectorOpen,
    inspectorTab,
    setInspectorTab,
    terminalOpen,
    setTerminalOpen,
    commandPaletteOpen,
    setCommandPaletteOpen,
    projects,
    sandboxes,
    threads,
    brains,
    enrollmentTokens,
    turnsByThread,
    selectedProjectId,
    setSelectedProjectId,
    selectedThreadId,
    selectThread,
    selectedBrainId,
    setSelectedBrainId,
    activeThread,
    activeSandbox,
    activeProject,
    activeBrainForProject,
    refreshAll,
    refreshThreadTurns,
    createProject,
    createThread,
    sendTurn,
    interruptThread,
    respondToPrompt,
    updateGortexHookMode,
    createEnrollmentToken,
    revokeEnrollmentToken,
    revokeSandbox,
    setBrains,
    demoGraph: DEMO_BRAIN_GRAPH,
    demoDocuments,
    setDemoDocuments,
    demoFlags,
    setDemoFlags,
    demoSetupByProject,
    setDemoSetupByProject,
    toasts,
    pushToast,
    dismissToast,
  };

  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
};

export function useApp(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error('useApp must be used inside AppProvider');
  return ctx;
}
