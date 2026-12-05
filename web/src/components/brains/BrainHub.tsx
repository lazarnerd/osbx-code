import React, { useEffect, useState } from 'react';
import clsx from 'clsx';
import {
  BookOpen,
  Brain as BrainIcon,
  Cpu,
  FolderGit2,
  GitCommit,
  Loader2,
  Network,
  Play,
  Plus,
  RefreshCw,
  Save,
  Settings2,
  Shield,
} from 'lucide-react';
import { api } from '../../lib/api';
import { useApp } from '../../state/AppContext';
import type { Brain, BrainLlmProviderType } from '../../types/api';
import { Badge, Button, formatRelativeTime, Modal } from '../ui/Primitives';
import { BrainGraphCanvas } from './BrainGraphCanvas';
import { BrainKnowledgeExplorer } from './BrainKnowledgeExplorer';

type BrainTab = 'graph' | 'knowledge' | 'config';

export const BrainHub: React.FC = () => {
  const {
    backendMode,
    brains,
    setBrains,
    projects,
    selectedBrainId,
    setSelectedBrainId,
    pushToast,
  } = useApp();

  const [tab, setTab] = useState<BrainTab>('graph');
  const [createOpen, setCreateOpen] = useState(false);
  const [newName, setNewName] = useState('');
  const [newDesc, setNewDesc] = useState('');
  const [newProvider, setNewProvider] = useState<BrainLlmProviderType>('anthropic');
  const [newModel, setNewModel] = useState('claude-sonnet-4-5');
  const [newBaseUrl, setNewBaseUrl] = useState('');

  const activeBrain =
    brains.find((b) => b.id === selectedBrainId) ?? brains[0] ?? null;

  // Editable LLM config for active brain
  const [llmProvider, setLlmProvider] = useState<BrainLlmProviderType>(
    activeBrain?.llm_config?.provider ?? 'openai_compatible'
  );
  const [llmModel, setLlmModel] = useState(activeBrain?.llm_config?.model ?? '');
  const [llmBaseUrl, setLlmBaseUrl] = useState(activeBrain?.llm_config?.base_url ?? '');
  const [llmApiKeyEnv, setLlmApiKeyEnv] = useState(activeBrain?.llm_config?.api_key_env ?? '');
  const [llmApiKey, setLlmApiKey] = useState('');
  const [savingLlm, setSavingLlm] = useState(false);

  useEffect(() => {
    if (!activeBrain) return;
    setLlmProvider(activeBrain.llm_config?.provider ?? 'openai_compatible');
    setLlmModel(activeBrain.llm_config?.model ?? '');
    setLlmBaseUrl(activeBrain.llm_config?.base_url ?? '');
    setLlmApiKeyEnv(activeBrain.llm_config?.api_key_env ?? '');
    setLlmApiKey('');
  }, [activeBrain]);

  const handleCreateBrain = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim()) return;
    const llm_config = {
      provider: newProvider,
      model: newModel.trim() || 'gpt-4o-mini',
      base_url: newBaseUrl.trim() || undefined,
    };
    if (backendMode === 'demo') {
      const created: Brain = {
        id: `brain-${Date.now()}`,
        name: newName.trim(),
        description: newDesc.trim() || null,
        indexing_status: 'idle',
        llm_config,
        projects: [],
        node_count: 0,
        edge_count: 0,
        document_count: 0,
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString(),
      };
      setBrains((prev) => [...prev, created]);
      setSelectedBrainId(created.id);
      setCreateOpen(false);
      setNewName('');
      setNewDesc('');
      pushToast({ title: `Brain "${created.name}" created`, tone: 'success' });
      return;
    }

    try {
      const created = await api.createBrain({
        name: newName.trim(),
        description: newDesc.trim() || undefined,
        llm_config,
      });
      setBrains((prev) => [...prev, created]);
      setSelectedBrainId(created.id);
      setCreateOpen(false);
      setNewName('');
      setNewDesc('');
      pushToast({ title: `Brain "${created.name}" created`, tone: 'success' });
    } catch (err) {
      pushToast({
        title: 'Failed to create Brain',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    }
  };

  const handleToggleBinding = async (projectId: string, currentlyBound: boolean) => {
    if (!activeBrain) return;
    const project = projects.find((p) => p.id === projectId);
    if (backendMode === 'demo') {
      setBrains((prev) =>
        prev.map((b) => {
          if (b.id !== activeBrain.id) return b;
          const nextProjects = currentlyBound
            ? b.projects.filter((bp) => bp.project_id !== projectId)
            : [
                ...b.projects,
                {
                  brain_id: b.id,
                  project_id: projectId,
                  repo_slug: project?.slug ?? projectId,
                  git_url: project?.repo_url ?? null,
                },
              ];
          return { ...b, projects: nextProjects };
        })
      );
      pushToast({
        title: currentlyBound ? 'Project unbound from Brain' : 'Project bound to Brain',
        tone: 'success',
      });
      return;
    }
    try {
      await api.bindProjectToBrain(
        activeBrain.id,
        projectId,
        currentlyBound ? 'unbind' : 'bind'
      );
      setBrains((prev) =>
        prev.map((b) => {
          if (b.id !== activeBrain.id) return b;
          const nextProjects = currentlyBound
            ? b.projects.filter((bp) => bp.project_id !== projectId)
            : [
                ...b.projects,
                {
                  brain_id: b.id,
                  project_id: projectId,
                  repo_slug: project?.slug ?? projectId,
                  git_url: project?.repo_url ?? null,
                },
              ];
          return { ...b, projects: nextProjects };
        })
      );
      pushToast({
        title: currentlyBound ? 'Project unbound' : 'Project bound (live MCP updated)',
        tone: 'success',
      });
    } catch (err) {
      pushToast({
        title: 'Binding update failed',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    }
  };

  const handleTriggerIndex = async (mode: 'incremental' | 'full') => {
    if (!activeBrain) return;
    if (backendMode === 'demo') {
      const jobId = `job-${Date.now()}`;
      setBrains((prev) =>
        prev.map((b) =>
          b.id === activeBrain.id
            ? {
                ...b,
                indexing_status: 'indexing',
                active_job: {
                  id: jobId,
                  brain_id: b.id,
                  mode,
                  status: 'running',
                  progress_pct: 42,
                  stage: 'Fetching Gortex AST digest & upserting FalkorDB graph...',
                  used_gortex: true,
                  started_at: new Date().toISOString(),
                },
              }
            : b
        )
      );
      window.setTimeout(() => {
        setBrains((prev) =>
          prev.map((b) =>
            b.id === activeBrain.id
              ? {
                  ...b,
                  indexing_status: 'idle',
                  active_job: {
                    id: jobId,
                    brain_id: b.id,
                    mode,
                    status: 'completed',
                    progress_pct: 100,
                    stage: 'Completed (Gortex-accelerated)',
                    nodes_upserted: 10,
                    edges_upserted: 12,
                    used_gortex: true,
                    started_at: new Date().toISOString(),
                    finished_at: new Date().toISOString(),
                  },
                }
              : b
          )
        );
        pushToast({ title: `Brain ${mode} index completed`, tone: 'success' });
      }, 1200);
      return;
    }

    try {
      const job = await api.triggerBrainIndex(activeBrain.id, { mode });
      setBrains((prev) =>
        prev.map((b) =>
          b.id === activeBrain.id
            ? { ...b, indexing_status: 'indexing', active_job: job }
            : b
        )
      );
      pushToast({ title: `Started ${mode} repo indexing job`, tone: 'info' });
    } catch (err) {
      pushToast({
        title: 'Failed to trigger indexing',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    }
  };

  const handleSaveLlm = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!activeBrain) return;
    setSavingLlm(true);
    const llm_config = {
      provider: llmProvider,
      model: llmModel.trim(),
      base_url: llmBaseUrl.trim() || undefined,
      api_key_env: llmApiKeyEnv.trim() || undefined,
      api_key: llmApiKey.trim() || undefined,
      api_key_set: Boolean(llmApiKey.trim() || activeBrain.llm_config.api_key_set),
    };
    if (backendMode === 'demo') {
      setBrains((prev) =>
        prev.map((b) => (b.id === activeBrain.id ? { ...b, llm_config } : b))
      );
      setSavingLlm(false);
      pushToast({ title: 'Brain LLM provider updated', tone: 'success' });
      return;
    }
    try {
      const updated = await api.updateBrain(activeBrain.id, { llm_config });
      setBrains((prev) => prev.map((b) => (b.id === updated.id ? updated : b)));
      pushToast({ title: 'Brain LLM provider saved', tone: 'success' });
    } catch (err) {
      pushToast({
        title: 'Failed to save LLM config',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    } finally {
      setSavingLlm(false);
    }
  };

  return (
    <div className="flex flex-1 min-w-0 flex-col bg-[var(--bg-canvas)] overflow-hidden">
      {/* Brain Hub Header */}
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-2.5">
        <div className="flex items-center gap-2.5 min-w-0">
          <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-[var(--violet-muted)] text-[var(--violet)]">
            <BrainIcon className="h-4 w-4" />
          </div>
          <div className="flex items-center gap-2 min-w-0">
            <select
              value={activeBrain?.id ?? ''}
              onChange={(e) => setSelectedBrainId(e.target.value)}
              className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1 text-[13px] font-semibold text-[var(--text-primary)] focus:outline-none"
            >
              {brains.length === 0 ? (
                <option value="">No Brains yet</option>
              ) : (
                brains.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.name}
                  </option>
                ))
              )}
            </select>
            <Button size="xs" variant="secondary" onClick={() => setCreateOpen(true)}>
              <Plus className="h-3.5 w-3.5" />
              New Brain
            </Button>
          </div>
          {activeBrain && (
            <div className="hidden lg:flex items-center gap-1.5">
              <Badge tone="neutral">{activeBrain.projects.length} repos</Badge>
              {activeBrain.node_count !== undefined && (
                <Badge tone="violet">{activeBrain.node_count} nodes</Badge>
              )}
              {activeBrain.indexing_status === 'indexing' && (
                <Badge tone="accent">
                  <Loader2 className="h-3 w-3 animate-spin" />
                  Indexing...
                </Badge>
              )}
            </div>
          )}
        </div>

        {/* Sub-view tabs */}
        <div className="flex items-center gap-1">
          {(
            [
              { id: 'graph', label: 'Knowledge Graph', icon: <Network className="h-3.5 w-3.5" /> },
              { id: 'knowledge', label: 'Memory & Docs', icon: <BookOpen className="h-3.5 w-3.5" /> },
              { id: 'config', label: 'Repos, Index & LLM', icon: <Settings2 className="h-3.5 w-3.5" /> },
            ] as const
          ).map((item) => (
            <button
              key={item.id}
              type="button"
              onClick={() => setTab(item.id)}
              className={clsx(
                'inline-flex items-center gap-1.5 rounded-md px-2.5 py-1.5 text-[12px] font-medium transition cursor-pointer',
                tab === item.id
                  ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                  : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
              )}
            >
              {item.icon}
              <span>{item.label}</span>
            </button>
          ))}
        </div>
      </header>

      {/* Body */}
      {!activeBrain ? (
        <div className="flex flex-1 items-center justify-center p-6">
          <div className="max-w-md text-center space-y-3">
            <BrainIcon className="mx-auto h-10 w-10 text-[var(--violet)] opacity-80" />
            <h2 className="text-[15px] font-semibold text-[var(--text-primary)]">
              Create your first Project Brain
            </h2>
            <p className="text-[12.5px] text-[var(--text-secondary)]">
              Bind one or more repositories into a shared FalkorDB knowledge graph + pgvector hybrid memory exposed automatically via local Brain MCP (<code className="font-mono">127.0.0.1:7420/mcp</code>).
            </p>
            <Button variant="primary" onClick={() => setCreateOpen(true)}>
              <Plus className="h-3.5 w-3.5" />
              Create Brain
            </Button>
          </div>
        </div>
      ) : tab === 'graph' ? (
        <BrainGraphCanvas brainId={activeBrain.id} />
      ) : tab === 'knowledge' ? (
        <BrainKnowledgeExplorer brainId={activeBrain.id} />
      ) : (
        <div className="flex-1 overflow-y-auto p-5">
          <div className="mx-auto max-w-4xl space-y-5">
            {/* Indexing Controls & Active Job */}
            <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h2 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                    Repo Graph Indexer
                  </h2>
                  <p className="text-[12px] text-[var(--text-muted)]">
                    Incrementally updates FalkorDB nodes/edges, Postgres <code className="font-mono">pgvector</code> embeddings (local <code className="font-mono">fastembed-rs</code>), and cached repo snapshots. Uses Gortex AST digests automatically when online.
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={activeBrain.indexing_status === 'indexing'}
                    onClick={() => void handleTriggerIndex('incremental')}
                  >
                    <Play className="h-3.5 w-3.5" />
                    Incremental Index
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={activeBrain.indexing_status === 'indexing'}
                    onClick={() => void handleTriggerIndex('full')}
                  >
                    <RefreshCw
                      className={clsx(
                        'h-3.5 w-3.5',
                        activeBrain.indexing_status === 'indexing' && 'animate-spin'
                      )}
                    />
                    Full Re-Index
                  </Button>
                </div>
              </div>

              {activeBrain.active_job && (
                <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 space-y-2">
                  <div className="flex items-center justify-between gap-2 text-[12px]">
                    <div className="flex items-center gap-2">
                      <Badge
                        tone={
                          activeBrain.active_job.status === 'completed'
                            ? 'emerald'
                            : activeBrain.active_job.status === 'failed'
                            ? 'rose'
                            : 'accent'
                        }
                      >
                        {activeBrain.active_job.status}
                      </Badge>
                      <span className="text-[var(--text-primary)]">
                        {activeBrain.active_job.stage || `${activeBrain.active_job.mode} indexing`}
                      </span>
                    </div>
                    <div className="flex items-center gap-2 font-mono text-[11px] text-[var(--text-muted)]">
                      {activeBrain.active_job.used_gortex && (
                        <Badge tone="cyan">
                          <Shield className="h-3 w-3" />
                          Gortex AST Synergy
                        </Badge>
                      )}
                      <span>{activeBrain.active_job.progress_pct}%</span>
                    </div>
                  </div>
                  <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--bg-elevated)]">
                    <div
                      className="h-full bg-[var(--accent)] transition-all duration-300"
                      style={{ width: `${activeBrain.active_job.progress_pct}%` }}
                    />
                  </div>
                </div>
              )}
            </section>

            {/* Multi-repo Project Binding */}
            <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
              <div>
                <h2 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                  Bound Projects (Many-to-One Multi-Repo)
                </h2>
                <p className="text-[12px] text-[var(--text-muted)]">
                  Rebinding takes effect immediately for all live harnesses talking to <code className="font-mono">http://127.0.0.1:7420/mcp</code>.
                </p>
              </div>
              <div className="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
                {projects.length === 0 ? (
                  <div className="p-3 text-[12px] text-[var(--text-muted)]">
                    No projects created yet.
                  </div>
                ) : (
                  projects.map((p) => {
                    const binding = activeBrain.projects.find((bp) => bp.project_id === p.id);
                    const bound = !!binding;
                    return (
                      <div
                        key={p.id}
                        className="flex items-center justify-between gap-3 px-3.5 py-2.5"
                      >
                        <div className="flex items-center gap-2.5 min-w-0">
                          <FolderGit2 className="h-4 w-4 text-[var(--accent)] shrink-0" />
                          <div className="min-w-0">
                            <div className="text-[12.5px] font-medium text-[var(--text-primary)]">
                              {p.name}
                            </div>
                            <div className="flex items-center gap-2 font-mono text-[11px] text-[var(--text-muted)]">
                              <span>{p.slug}</span>
                              {binding?.last_indexed_sha && (
                                <span className="inline-flex items-center gap-1">
                                  <GitCommit className="h-3 w-3" />
                                  {binding.last_indexed_sha.slice(0, 7)} •{' '}
                                  {formatRelativeTime(binding.last_indexed_at)}
                                </span>
                              )}
                            </div>
                          </div>
                        </div>
                        <Button
                          size="xs"
                          variant={bound ? 'primary' : 'secondary'}
                          onClick={() => void handleToggleBinding(p.id, bound)}
                        >
                          {bound ? 'Bound ✓' : 'Bind Project'}
                        </Button>
                      </div>
                    );
                  })
                )}
              </div>
            </section>

            {/* LLM Provider Configuration */}
            <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
              <div className="flex items-center gap-2">
                <Cpu className="h-4 w-4 text-[var(--violet)]" />
                <div>
                  <h2 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                    Brain LLM Provider (Indexing & Session Distillation)
                  </h2>
                  <p className="text-[12px] text-[var(--text-muted)]">
                    Embeddings run locally via <code className="font-mono">fastembed-rs</code>. Configure the LLM used for graph upserts, session distillation, and memory curation.
                  </p>
                </div>
              </div>

              <form onSubmit={handleSaveLlm} className="grid grid-cols-1 md:grid-cols-2 gap-3 pt-1">
                <div>
                  <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                    Provider
                  </label>
                  <select
                    value={llmProvider}
                    onChange={(e) => setLlmProvider(e.target.value as BrainLlmProviderType)}
                    className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
                  >
                    <option value="openai_compatible">OpenAI-Compatible (OpenAI / OpenRouter / LiteLLM / vLLM)</option>
                    <option value="anthropic">Anthropic</option>
                    <option value="ollama">Ollama (Local)</option>
                  </select>
                </div>
                <div>
                  <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                    Model ID
                  </label>
                  <input
                    type="text"
                    required
                    value={llmModel}
                    onChange={(e) => setLlmModel(e.target.value)}
                    placeholder="claude-sonnet-4-5 / gpt-4o-mini / qwen2.5-coder:32b"
                    className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                  />
                </div>
                <div>
                  <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                    Base URL (optional / required for Ollama & custom endpoints)
                  </label>
                  <input
                    type="text"
                    value={llmBaseUrl}
                    onChange={(e) => setLlmBaseUrl(e.target.value)}
                    placeholder={
                      llmProvider === 'ollama'
                        ? 'http://host.docker.internal:11434'
                        : 'https://api.openai.com/v1'
                    }
                    className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                  />
                </div>
                <div>
                  <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                    Server Env Var Reference (or inline API Key)
                  </label>
                  <div className="grid grid-cols-2 gap-2">
                    <input
                      type="text"
                      value={llmApiKeyEnv}
                      onChange={(e) => setLlmApiKeyEnv(e.target.value)}
                      placeholder="ANTHROPIC_API_KEY"
                      className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[11.5px] text-[var(--text-primary)] focus:outline-none"
                    />
                    <input
                      type="password"
                      value={llmApiKey}
                      onChange={(e) => setLlmApiKey(e.target.value)}
                      placeholder={activeBrain.llm_config.api_key_set ? '•••••••• (set)' : 'Optional key'}
                      className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[11.5px] text-[var(--text-primary)] focus:outline-none"
                    />
                  </div>
                </div>
                <div className="md:col-span-2 flex justify-end pt-1">
                  <Button type="submit" variant="primary" disabled={savingLlm}>
                    <Save className="h-3.5 w-3.5" />
                    {savingLlm ? 'Saving...' : 'Save LLM Configuration'}
                  </Button>
                </div>
              </form>
            </section>
          </div>
        </div>
      )}

      {/* Create Brain Modal */}
      <Modal
        open={createOpen}
        title="Create Project Brain"
        subtitle="A shared FalkorDB knowledge graph + pgvector hybrid memory across one or more projects."
        onClose={() => setCreateOpen(false)}
      >
        <form onSubmit={handleCreateBrain} className="space-y-3">
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Brain Name
            </label>
            <input
              type="text"
              required
              autoFocus
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder="e.g., osbx-ecosystem"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[13px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Description
            </label>
            <textarea
              rows={2}
              value={newDesc}
              onChange={(e) => setNewDesc(e.target.value)}
              placeholder="Cross-repo architecture contracts and session notes"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                LLM Provider
              </label>
              <select
                value={newProvider}
                onChange={(e) => setNewProvider(e.target.value as BrainLlmProviderType)}
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
              >
                <option value="anthropic">Anthropic</option>
                <option value="openai_compatible">OpenAI-Compatible</option>
                <option value="ollama">Ollama (Local)</option>
              </select>
            </div>
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Model
              </label>
              <input
                type="text"
                value={newModel}
                onChange={(e) => setNewModel(e.target.value)}
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
              />
            </div>
          </div>
          {newProvider !== 'anthropic' && (
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Base URL
              </label>
              <input
                type="text"
                value={newBaseUrl}
                onChange={(e) => setNewBaseUrl(e.target.value)}
                placeholder={
                  newProvider === 'ollama'
                    ? 'http://host.docker.internal:11434'
                    : 'https://openrouter.ai/api/v1'
                }
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
              />
            </div>
          )}
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" onClick={() => setCreateOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary">
              Create Brain
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
};
