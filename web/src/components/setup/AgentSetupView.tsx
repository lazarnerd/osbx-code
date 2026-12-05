import React, { useEffect, useState } from 'react';
import {
  Brain,
  CheckCircle2,
  Cpu,
  FileText,
  KeyRound,
  Plug,
  Plus,
  Save,
  Shield,
  SlidersHorizontal,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { api } from '../../lib/api';
import { useApp } from '../../state/AppContext';
import type {
  AgentSetupProfile,
  EffortLevel,
  McpServerConfig,
  PermissionMode,
  SkillDefinition,
} from '../../types/api';
import { Badge, Button, Modal } from '../ui/Primitives';

function createDefaultProfile(projectId: string): AgentSetupProfile {
  return {
    project_id: projectId,
    mcp_servers: [
      {
        id: 'mcp-brain',
        name: 'brain-mcp',
        transport: 'http',
        url: 'http://127.0.0.1:7420/mcp',
        enabled: true,
        auto_managed: true,
        description: 'Auto-wired local Brain MCP bridge tunneled to osbx-code-server',
      },
      {
        id: 'mcp-gortex',
        name: 'gortex-mcp',
        transport: 'http',
        url: 'http://127.0.0.1:7411/mcp',
        enabled: true,
        auto_managed: true,
        description: 'Auto-wired in-sandbox Gortex AST & symbol intelligence MCP',
      },
    ],
    instructions_markdown: `<!-- osbx-code:start -->
- Orient with Brain MCP before making architectural changes.
- Keep worktrees clean and avoid committing temporary artifacts.
<!-- osbx-code:end -->`,
    instructions_target: 'user_level',
    skills: [],
    presets: {
      default_harness: 'claude',
      default_model: 'claude-sonnet-4-5',
      default_effort: 'high',
      default_permission_mode: 'default',
      default_account_slot: '',
      allowed_account_slots: [],
    },
  };
}

export const AgentSetupView: React.FC = () => {
  const {
    backendMode,
    projects,
    sandboxes,
    selectedProjectId,
    setSelectedProjectId,
    demoSetupByProject,
    setDemoSetupByProject,
    pushToast,
  } = useApp();

  const projectId = selectedProjectId ?? projects[0]?.id ?? '';
  const projectSandboxes = sandboxes.filter((s) => s.project_id === projectId);
  const discoveredSlots = Array.from(
    new Set(projectSandboxes.flatMap((s) => s.secret_slots.map((slot) => slot.slot)))
  );

  const [profile, setProfile] = useState<AgentSetupProfile>(() =>
    projectId
      ? demoSetupByProject[projectId] ?? createDefaultProfile(projectId)
      : createDefaultProfile('')
  );
  const [saving, setSaving] = useState(false);

  const [mcpModalOpen, setMcpModalOpen] = useState(false);
  const [mcpName, setMcpName] = useState('');
  const [mcpTransport, setMcpTransport] = useState<'http' | 'stdio'>('http');
  const [mcpUrl, setMcpUrl] = useState('');
  const [mcpCommand, setMcpCommand] = useState('');
  const [mcpArgs, setMcpArgs] = useState('');
  const [mcpDesc, setMcpDesc] = useState('');

  const [skillModalOpen, setSkillModalOpen] = useState(false);
  const [skillName, setSkillName] = useState('');
  const [skillDesc, setSkillDesc] = useState('');
  const [skillContent, setSkillContent] = useState('');

  useEffect(() => {
    if (!projectId) return;
    if (backendMode === 'demo') {
      setProfile(demoSetupByProject[projectId] ?? createDefaultProfile(projectId));
      return;
    }
    void (async () => {
      try {
        const fetched = await api.getProjectSetup(projectId);
        setProfile(fetched);
      } catch {
        setProfile(createDefaultProfile(projectId));
      }
    })();
  }, [backendMode, demoSetupByProject, projectId]);

  const handleSave = async () => {
    if (!projectId) return;
    setSaving(true);
    if (backendMode === 'demo') {
      const updated = { ...profile, updated_at: new Date().toISOString() };
      setDemoSetupByProject((prev) => ({ ...prev, [projectId]: updated }));
      setSaving(false);
      pushToast({
        title: 'Agent Setup synced to sandboxes',
        detail: `Pushed SyncSetup to ${projectSandboxes.filter((s) => s.status === 'online').length} online sandbox(es).`,
        tone: 'success',
      });
      return;
    }
    try {
      const saved = await api.putProjectSetup(projectId, profile);
      setProfile(saved);
      pushToast({
        title: 'Agent Setup saved & pushed',
        detail: 'SyncSetup dispatched to all connected sandboxes for this project.',
        tone: 'success',
      });
    } catch (err) {
      pushToast({
        title: 'Failed to save Agent Setup',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    } finally {
      setSaving(false);
    }
  };

  const handleAddMcp = (e: React.FormEvent) => {
    e.preventDefault();
    if (!mcpName.trim()) return;
    const entry: McpServerConfig = {
      id: `mcp-${Date.now()}`,
      name: mcpName.trim(),
      transport: mcpTransport,
      url: mcpTransport === 'http' ? mcpUrl.trim() : undefined,
      command: mcpTransport === 'stdio' ? mcpCommand.trim() : undefined,
      args:
        mcpTransport === 'stdio' && mcpArgs.trim()
          ? mcpArgs.trim().split(/\s+/)
          : undefined,
      enabled: true,
      auto_managed: false,
      description: mcpDesc.trim() || undefined,
    };
    setProfile((prev) => ({ ...prev, mcp_servers: [...prev.mcp_servers, entry] }));
    setMcpName('');
    setMcpUrl('');
    setMcpCommand('');
    setMcpArgs('');
    setMcpDesc('');
    setMcpModalOpen(false);
  };

  const handleAddSkill = (e: React.FormEvent) => {
    e.preventDefault();
    if (!skillName.trim()) return;
    const skill: SkillDefinition = {
      id: `sk-${Date.now()}`,
      name: skillName.trim(),
      description: skillDesc.trim(),
      content: skillContent,
      enabled: true,
      source: 'project',
    };
    setProfile((prev) => ({ ...prev, skills: [...prev.skills, skill] }));
    setSkillName('');
    setSkillDesc('');
    setSkillContent('');
    setSkillModalOpen(false);
  };

  return (
    <div className="flex flex-1 min-w-0 flex-col bg-[var(--bg-canvas)] overflow-hidden">
      {/* Header */}
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-2.5">
        <div className="flex items-center gap-2.5">
          <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-[var(--cyan-muted)] text-[var(--cyan)]">
            <SlidersHorizontal className="h-4 w-4" />
          </div>
          <div>
            <h1 className="text-[14px] font-semibold text-[var(--text-primary)]">
              Agent Setup & Sync
            </h1>
            <p className="text-[11.5px] text-[var(--text-muted)]">
              Declarative MCP servers, managed instruction blocks, skills & harness presets pushed via <code className="font-mono">SyncSetup</code>.
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <select
            value={projectId}
            onChange={(e) => setSelectedProjectId(e.target.value)}
            className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] font-medium text-[var(--text-primary)] focus:outline-none"
          >
            {projects.length === 0 ? (
              <option value="">No projects</option>
            ) : (
              projects.map((p) => (
                <option key={p.id} value={p.id}>
                  Project: {p.name}
                </option>
              ))
            )}
          </select>
          <Button variant="primary" size="sm" disabled={!projectId || saving} onClick={() => void handleSave()}>
            <Save className="h-3.5 w-3.5" />
            {saving ? 'Syncing...' : 'Save & Push SyncSetup'}
          </Button>
        </div>
      </header>

      {/* Main Content */}
      <div className="flex-1 overflow-y-auto p-5">
        <div className="mx-auto max-w-4xl space-y-5">
          {/* Sync status strip */}
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-2.5 text-[12px]">
            <div className="flex items-center gap-2">
              <CheckCircle2 className="h-4 w-4 text-[var(--emerald)]" />
              <span className="text-[var(--text-secondary)]">
                Connected sandboxes for this project:{' '}
                <strong className="text-[var(--text-primary)]">
                  {projectSandboxes.filter((s) => s.status === 'online').length} online
                </strong>{' '}
                / {projectSandboxes.length} total
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              {projectSandboxes.map((s) => (
                <Badge key={s.id} tone={s.status === 'online' ? 'emerald' : 'neutral'}>
                  {s.name}
                </Badge>
              ))}
            </div>
          </div>

          {/* 1. MCP Servers Table */}
          <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] overflow-hidden">
            <div className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-4 py-3">
              <div className="flex items-center gap-2">
                <Plug className="h-4 w-4 text-[var(--violet)]" />
                <div>
                  <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                    MCP Servers
                  </h2>
                  <p className="text-[11.5px] text-[var(--text-muted)]">
                    Merged non-invasively into Claude Code (<code className="font-mono">~/.claude.json</code>) and Antigravity (<code className="font-mono">agy</code>) configs.
                  </p>
                </div>
              </div>
              <Button size="xs" variant="secondary" onClick={() => setMcpModalOpen(true)}>
                <Plus className="h-3.5 w-3.5" />
                Add MCP Server
              </Button>
            </div>

            <div className="divide-y divide-[var(--border-subtle)]">
              {profile.mcp_servers.map((srv) => (
                <div
                  key={srv.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 hover:bg-[var(--bg-hover)]/40 transition"
                >
                  <div className="flex items-start gap-2.5 min-w-0">
                    {srv.name.includes('brain') ? (
                      <Brain className="mt-0.5 h-4 w-4 text-[var(--violet)] shrink-0" />
                    ) : srv.name.includes('gortex') ? (
                      <Shield className="mt-0.5 h-4 w-4 text-[var(--cyan)] shrink-0" />
                    ) : (
                      <Plug className="mt-0.5 h-4 w-4 text-[var(--accent)] shrink-0" />
                    )}
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="font-mono text-[12.5px] font-semibold text-[var(--text-primary)]">
                          {srv.name}
                        </span>
                        <Badge tone="neutral">{srv.transport}</Badge>
                        {srv.auto_managed && (
                          <Badge tone={srv.name.includes('brain') ? 'violet' : 'cyan'}>
                            auto-wired
                          </Badge>
                        )}
                      </div>
                      <div className="mt-0.5 font-mono text-[11px] text-[var(--text-muted)] truncate">
                        {srv.transport === 'http'
                          ? srv.url
                          : `${srv.command ?? ''} ${(srv.args ?? []).join(' ')}`}
                      </div>
                      {srv.description && (
                        <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5">
                          {srv.description}
                        </div>
                      )}
                    </div>
                  </div>

                  <div className="flex items-center gap-2 shrink-0">
                    <label className="inline-flex items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)] cursor-pointer">
                      <input
                        type="checkbox"
                        checked={srv.enabled}
                        onChange={(e) =>
                          setProfile((prev) => ({
                            ...prev,
                            mcp_servers: prev.mcp_servers.map((m) =>
                              m.id === srv.id ? { ...m, enabled: e.target.checked } : m
                            ),
                          }))
                        }
                        className="accent-[var(--accent)]"
                      />
                      Enabled
                    </label>
                    {!srv.auto_managed && (
                      <Button
                        size="xs"
                        variant="ghost"
                        onClick={() =>
                          setProfile((prev) => ({
                            ...prev,
                            mcp_servers: prev.mcp_servers.filter((m) => m.id !== srv.id),
                          }))
                        }
                      >
                        <Trash2 className="h-3.5 w-3.5 text-[var(--rose)]" />
                      </Button>
                    )}
                  </div>
                </div>
              ))}
            </div>
          </section>

          {/* 2. Managed Instructions Block */}
          <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <FileText className="h-4 w-4 text-[var(--accent)]" />
                <div>
                  <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                    Managed Project Instructions (<code className="font-mono">CLAUDE.md</code> / <code className="font-mono">AGENTS.md</code>)
                  </h2>
                  <p className="text-[11.5px] text-[var(--text-muted)]">
                    Written inside marker-bounded blocks without dirtying tracked git files by default.
                  </p>
                </div>
              </div>
              <select
                value={profile.instructions_target}
                onChange={(e) =>
                  setProfile((prev) => ({
                    ...prev,
                    instructions_target: e.target.value as 'user_level' | 'repo_file',
                  }))
                }
                className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1 text-[11.5px] text-[var(--text-primary)] focus:outline-none"
              >
                <option value="user_level">User-level harness config (clean git tree)</option>
                <option value="repo_file">Repo CLAUDE.md / AGENTS.md (explicit)</option>
              </select>
            </div>
            <textarea
              rows={6}
              value={profile.instructions_markdown}
              onChange={(e) =>
                setProfile((prev) => ({ ...prev, instructions_markdown: e.target.value }))
              }
              className="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-3 font-mono text-[12px] leading-relaxed text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          </section>

          {/* 3. Skills Manager */}
          <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] overflow-hidden">
            <div className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-4 py-3">
              <div className="flex items-center gap-2">
                <Sparkles className="h-4 w-4 text-[var(--amber)]" />
                <div>
                  <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                    Synced Skills (<code className="font-mono">SKILL.md</code>)
                  </h2>
                  <p className="text-[11.5px] text-[var(--text-muted)]">
                    Synced into harness skill discovery directories inside each sandbox.
                  </p>
                </div>
              </div>
              <Button size="xs" variant="secondary" onClick={() => setSkillModalOpen(true)}>
                <Plus className="h-3.5 w-3.5" />
                Add Skill
              </Button>
            </div>
            <div className="divide-y divide-[var(--border-subtle)]">
              {profile.skills.length === 0 ? (
                <div className="p-4 text-[12px] text-[var(--text-muted)]">
                  No skills configured yet. Add a skill or create one in your Project Brain.
                </div>
              ) : (
                profile.skills.map((sk) => (
                  <div
                    key={sk.id}
                    className="flex items-start justify-between gap-3 px-4 py-3"
                  >
                    <div className="space-y-0.5 min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="font-mono text-[12.5px] font-semibold text-[var(--text-primary)]">
                          {sk.name}
                        </span>
                        <Badge tone={sk.source === 'brain' ? 'violet' : 'neutral'}>
                          {sk.source || 'project'}
                        </Badge>
                      </div>
                      <p className="text-[12px] text-[var(--text-secondary)]">
                        {sk.description}
                      </p>
                    </div>
                    <div className="flex items-center gap-2 shrink-0">
                      <label className="inline-flex items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)] cursor-pointer">
                        <input
                          type="checkbox"
                          checked={sk.enabled}
                          onChange={(e) =>
                            setProfile((prev) => ({
                              ...prev,
                              skills: prev.skills.map((s) =>
                                s.id === sk.id ? { ...s, enabled: e.target.checked } : s
                              ),
                            }))
                          }
                          className="accent-[var(--accent)]"
                        />
                        Sync
                      </label>
                      <Button
                        size="xs"
                        variant="ghost"
                        onClick={() =>
                          setProfile((prev) => ({
                            ...prev,
                            skills: prev.skills.filter((s) => s.id !== sk.id),
                          }))
                        }
                      >
                        <Trash2 className="h-3.5 w-3.5 text-[var(--rose)]" />
                      </Button>
                    </div>
                  </div>
                ))
              )}
            </div>
          </section>

          {/* 4. Default Harness, Permission & Account Slot Presets */}
          <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
            <div className="flex items-center gap-2">
              <Cpu className="h-4 w-4 text-[var(--emerald)]" />
              <div>
                <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                  Default Harness & Blind Secret Account Presets
                </h2>
                <p className="text-[11.5px] text-[var(--text-muted)]">
                  Defaults applied to new threads in this project. Raw API keys are never stored — only <code className="font-mono">osbx</code> secret slot names.
                </p>
              </div>
            </div>

            <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-4 gap-3 pt-1">
              <div>
                <label className="block text-[11px] font-medium text-[var(--text-secondary)] mb-1">
                  Default Harness
                </label>
                <select
                  value={profile.presets.default_harness}
                  onChange={(e) =>
                    setProfile((prev) => ({
                      ...prev,
                      presets: { ...prev.presets, default_harness: e.target.value },
                    }))
                  }
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                >
                  <option value="claude">claude</option>
                  <option value="agy">agy</option>
                </select>
              </div>
              <div>
                <label className="block text-[11px] font-medium text-[var(--text-secondary)] mb-1">
                  Default Model
                </label>
                <input
                  type="text"
                  value={profile.presets.default_model}
                  onChange={(e) =>
                    setProfile((prev) => ({
                      ...prev,
                      presets: { ...prev.presets, default_model: e.target.value },
                    }))
                  }
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                />
              </div>
              <div>
                <label className="block text-[11px] font-medium text-[var(--text-secondary)] mb-1">
                  Effort Level
                </label>
                <select
                  value={profile.presets.default_effort}
                  onChange={(e) =>
                    setProfile((prev) => ({
                      ...prev,
                      presets: {
                        ...prev.presets,
                        default_effort: e.target.value as EffortLevel,
                      },
                    }))
                  }
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                >
                  <option value="low">low</option>
                  <option value="medium">medium</option>
                  <option value="high">high</option>
                  <option value="max">max</option>
                </select>
              </div>
              <div>
                <label className="block text-[11px] font-medium text-[var(--text-secondary)] mb-1">
                  Permission Mode
                </label>
                <select
                  value={profile.presets.default_permission_mode}
                  onChange={(e) =>
                    setProfile((prev) => ({
                      ...prev,
                      presets: {
                        ...prev.presets,
                        default_permission_mode: e.target.value as PermissionMode,
                      },
                    }))
                  }
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                >
                  <option value="default">default</option>
                  <option value="acceptEdits">acceptEdits</option>
                  <option value="plan">plan</option>
                  <option value="bypassPermissions">bypassPermissions</option>
                </select>
              </div>
            </div>

            <div className="pt-2 border-t border-[var(--border-subtle)] space-y-1.5">
              <div className="flex items-center gap-1.5 text-[11.5px] font-medium text-[var(--text-secondary)]">
                <KeyRound className="h-3.5 w-3.5 text-[var(--emerald)]" />
                Discovered <code className="font-mono">osbx</code> Secret Account Slots
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {discoveredSlots.length === 0 ? (
                  <span className="text-[11.5px] text-[var(--text-muted)]">
                    Pair a sandbox to enumerate granted osbx secret slots.
                  </span>
                ) : (
                  discoveredSlots.map((slot) => {
                    const isDefault = profile.presets.default_account_slot === slot;
                    return (
                      <Badge
                        key={slot}
                        tone={isDefault ? 'emerald' : 'neutral'}
                        onClick={() =>
                          setProfile((prev) => ({
                            ...prev,
                            presets: { ...prev.presets, default_account_slot: slot },
                          }))
                        }
                        title="Click to set as default account slot"
                      >
                        <span className="font-mono">{slot}</span>
                        {isDefault && <span>(default)</span>}
                      </Badge>
                    );
                  })
                )}
              </div>
            </div>
          </section>
        </div>
      </div>

      {/* Add MCP Modal */}
      <Modal
        open={mcpModalOpen}
        title="Add Custom MCP Server"
        subtitle="Synced to harnesses on the next SyncSetup push."
        onClose={() => setMcpModalOpen(false)}
      >
        <form onSubmit={handleAddMcp} className="space-y-3">
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Server Name
              </label>
              <input
                type="text"
                required
                value={mcpName}
                onChange={(e) => setMcpName(e.target.value)}
                placeholder="e.g., linear-mcp"
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
              />
            </div>
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Transport
              </label>
              <select
                value={mcpTransport}
                onChange={(e) => setMcpTransport(e.target.value as 'http' | 'stdio')}
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
              >
                <option value="http">Streamable HTTP</option>
                <option value="stdio">stdio subprocess</option>
              </select>
            </div>
          </div>

          {mcpTransport === 'http' ? (
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Endpoint URL
              </label>
              <input
                type="text"
                required
                value={mcpUrl}
                onChange={(e) => setMcpUrl(e.target.value)}
                placeholder="https://mcp.example.com/mcp"
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
              />
            </div>
          ) : (
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                  Command
                </label>
                <input
                  type="text"
                  required
                  value={mcpCommand}
                  onChange={(e) => setMcpCommand(e.target.value)}
                  placeholder="npx"
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                />
              </div>
              <div>
                <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                  Args (space-separated)
                </label>
                <input
                  type="text"
                  value={mcpArgs}
                  onChange={(e) => setMcpArgs(e.target.value)}
                  placeholder="-y @org/mcp-server"
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                />
              </div>
            </div>
          )}

          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Description (optional)
            </label>
            <input
              type="text"
              value={mcpDesc}
              onChange={(e) => setMcpDesc(e.target.value)}
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" onClick={() => setMcpModalOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary">
              Add Server
            </Button>
          </div>
        </form>
      </Modal>

      {/* Add Skill Modal */}
      <Modal
        open={skillModalOpen}
        title="Add SKILL.md Bundle"
        subtitle="Synced into harness skill directories for this project."
        onClose={() => setSkillModalOpen(false)}
      >
        <form onSubmit={handleAddSkill} className="space-y-3">
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Skill Name (slug)
            </label>
            <input
              type="text"
              required
              value={skillName}
              onChange={(e) => setSkillName(e.target.value)}
              placeholder="e.g., pgvector-migration-check"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Description
            </label>
            <input
              type="text"
              value={skillDesc}
              onChange={(e) => setSkillDesc(e.target.value)}
              placeholder="Short description of when agents should activate this skill"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              SKILL.md Body
            </label>
            <textarea
              rows={6}
              required
              value={skillContent}
              onChange={(e) => setSkillContent(e.target.value)}
              placeholder="Step-by-step instructions..."
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" onClick={() => setSkillModalOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary">
              Add Skill
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
};
