import React, { useState } from 'react';
import clsx from 'clsx';
import {
  Box,
  Brain,
  ChevronDown,
  ChevronRight,
  Cpu,
  FolderGit2,
  GitBranch,
  Loader2,
  MessageSquare,
  Moon,
  Plus,
  Search,
  Settings,
  SlidersHorizontal,
  Sun,
  Terminal,
  AlertCircle,
} from 'lucide-react';
import { useApp } from '../../state/AppContext';
import { Badge, Button, Modal } from '../ui/Primitives';

export const Sidebar: React.FC = () => {
  const {
    theme,
    toggleTheme,
    backendMode,
    wsState,
    activeView,
    setActiveView,
    projects,
    sandboxes,
    threads,
    brains,
    selectedThreadId,
    selectThread,
    selectedBrainId,
    setSelectedBrainId,
    setSelectedProjectId,
    setCommandPaletteOpen,
    createProject,
    createThread,
  } = useApp();

  const [collapsedProjects, setCollapsedProjects] = useState<Record<string, boolean>>({});
  const [newProjectOpen, setNewProjectOpen] = useState(false);
  const [projName, setProjName] = useState('');
  const [projRepoUrl, setProjRepoUrl] = useState('');
  const [projDesc, setProjDesc] = useState('');

  const [newThreadTarget, setNewThreadTarget] = useState<{
    projectId: string;
    sandboxId: string;
  } | null>(null);
  const [threadTitle, setThreadTitle] = useState('');
  const [threadWorktree, setThreadWorktree] = useState<'worktree' | 'workspace_root'>('worktree');
  const [threadBranch, setThreadBranch] = useState('');
  const [threadHarness, setThreadHarness] = useState('claude');

  const toggleProject = (id: string) =>
    setCollapsedProjects((prev) => ({ ...prev, [id]: !prev[id] }));

  const handleCreateProject = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!projName.trim()) return;
    await createProject({
      name: projName.trim(),
      repo_url: projRepoUrl.trim() || undefined,
      description: projDesc.trim() || undefined,
    });
    setProjName('');
    setProjRepoUrl('');
    setProjDesc('');
    setNewProjectOpen(false);
  };

  const handleCreateThread = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newThreadTarget) return;
    await createThread({
      project_id: newThreadTarget.projectId,
      sandbox_id: newThreadTarget.sandboxId,
      title: threadTitle.trim() || undefined,
      worktree_mode: threadWorktree,
      branch: threadBranch.trim() || undefined,
      harness: threadHarness,
    });
    setThreadTitle('');
    setThreadBranch('');
    setNewThreadTarget(null);
  };

  const unassignedSandboxes = sandboxes.filter(
    (s) => !s.project_id || !projects.some((p) => p.id === s.project_id)
  );

  return (
    <aside className="flex h-full w-[268px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] select-none">
      {/* Brand + Command Palette trigger */}
      <div className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-3 py-2.5">
        <div className="flex items-center gap-2 min-w-0">
          <div className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-[var(--accent-muted)] border border-[var(--accent-border)] text-[var(--accent)]">
            <Terminal className="h-3.5 w-3.5" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="font-semibold text-[13px] tracking-tight text-[var(--text-primary)] truncate">
                osbx-code
              </span>
              <span
                className={clsx(
                  'h-1.5 w-1.5 rounded-full shrink-0',
                  backendMode === 'live' && wsState === 'open' && 'bg-[var(--emerald)]',
                  backendMode === 'live' && wsState !== 'open' && 'bg-[var(--amber)]',
                  backendMode === 'demo' && 'bg-[var(--violet)]',
                  (backendMode === 'offline' || backendMode === 'connecting') && 'bg-[var(--rose)]'
                )}
                title={`Mode: ${backendMode} | WS: ${wsState}`}
              />
            </div>
          </div>
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-1 text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)] hover:border-[var(--border-strong)] transition cursor-pointer"
            title="Command Palette (Cmd/Ctrl+K)"
          >
            <Search className="h-3 w-3" />
            <span className="font-mono text-[10px]">⌘K</span>
          </button>
          <button
            type="button"
            onClick={toggleTheme}
            className="rounded-md p-1.5 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] transition cursor-pointer"
            title={`Switch to ${theme === 'dark' ? 'light' : 'dark'} theme`}
          >
            {theme === 'dark' ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
          </button>
        </div>
      </div>

      {/* Scrollable Projects -> Sandboxes -> Threads tree */}
      <div className="flex-1 overflow-y-auto px-2 py-2.5 space-y-4">
        <div>
          <div className="flex items-center justify-between px-1.5 mb-1.5">
            <span className="text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
              Projects & Sandboxes
            </span>
            <button
              type="button"
              onClick={() => setNewProjectOpen(true)}
              className="rounded p-0.5 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
              title="New Project"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>

          {projects.length === 0 ? (
            <div className="rounded-lg border border-dashed border-[var(--border-subtle)] px-2.5 py-3 text-[11.5px] text-[var(--text-muted)]">
              No projects yet. Create a project or enroll a sandbox to begin.
            </div>
          ) : (
            <div className="space-y-1.5">
              {projects.map((project) => {
                const collapsed = !!collapsedProjects[project.id];
                const projSandboxes = sandboxes.filter((s) => s.project_id === project.id);
                const projBrain = brains.find(
                  (b) =>
                    b.id === project.brain_id ||
                    b.projects.some((bp) => bp.project_id === project.id)
                );

                return (
                  <div key={project.id} className="space-y-0.5">
                    <div className="group flex items-center justify-between rounded-md px-1.5 py-1 hover:bg-[var(--bg-hover)] transition">
                      <button
                        type="button"
                        onClick={() => {
                          toggleProject(project.id);
                          setSelectedProjectId(project.id);
                        }}
                        className="flex items-center gap-1.5 min-w-0 flex-1 text-left cursor-pointer"
                      >
                        {collapsed ? (
                          <ChevronRight className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                        ) : (
                          <ChevronDown className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                        )}
                        <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" />
                        <span className="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                          {project.name}
                        </span>
                      </button>
                      {projBrain && (
                        <button
                          type="button"
                          onClick={() => {
                            setSelectedBrainId(projBrain.id);
                            setActiveView('brains');
                          }}
                          className="opacity-75 hover:opacity-100 text-[var(--violet)] p-0.5 cursor-pointer"
                          title={`Bound Brain: ${projBrain.name}`}
                        >
                          <Brain className="h-3 w-3" />
                        </button>
                      )}
                    </div>

                    {!collapsed && (
                      <div className="pl-3.5 space-y-1">
                        {projSandboxes.length === 0 ? (
                          <div className="px-2 py-1 text-[11px] text-[var(--text-muted)] italic">
                            No sandboxes paired
                          </div>
                        ) : (
                          projSandboxes.map((sbx) => {
                            const sbxThreads = threads.filter((t) => t.sandbox_id === sbx.id);
                            return (
                              <div key={sbx.id} className="space-y-0.5">
                                {/* Sandbox row */}
                                <div className="group flex items-center justify-between gap-1 rounded-md px-2 py-1 hover:bg-[var(--bg-hover)]">
                                  <div className="flex items-center gap-1.5 min-w-0">
                                    <span
                                      className={clsx(
                                        'h-2 w-2 rounded-full shrink-0',
                                        sbx.status === 'online'
                                          ? 'bg-[var(--emerald)] shadow-[0_0_6px_var(--emerald)]'
                                          : 'bg-[var(--text-muted)]/50'
                                      )}
                                      title={sbx.status}
                                    />
                                    <span className="truncate font-mono text-[11.5px] text-[var(--text-secondary)]">
                                      {sbx.name}
                                    </span>
                                  </div>
                                  <div className="flex items-center gap-1 shrink-0">
                                    {sbx.harnesses.slice(0, 2).map((h) => (
                                      <span
                                        key={h.id}
                                        className="rounded bg-[var(--bg-elevated)] border border-[var(--border-subtle)] px-1 py-0 text-[9.5px] font-mono text-[var(--text-muted)]"
                                        title={`${h.name || h.id} ${h.version ?? ''}`}
                                      >
                                        {h.id}
                                      </span>
                                    ))}
                                    {sbx.gortex?.available && (
                                      <span
                                        className={clsx(
                                          'rounded px-1 py-0 text-[9.5px] font-mono font-medium',
                                          sbx.gortex.running
                                            ? 'bg-[var(--cyan-muted)] text-[var(--cyan)]'
                                            : 'bg-[var(--bg-elevated)] text-[var(--text-muted)]'
                                        )}
                                        title={`Gortex ${sbx.gortex.running ? 'online' : 'stopped'} (${sbx.gortex.hook_mode})`}
                                      >
                                        gx
                                      </span>
                                    )}
                                    <button
                                      type="button"
                                      onClick={() => {
                                        setThreadHarness(sbx.harnesses[0]?.id ?? 'claude');
                                        setNewThreadTarget({
                                          projectId: project.id,
                                          sandboxId: sbx.id,
                                        });
                                      }}
                                      className="opacity-0 group-hover:opacity-100 rounded p-0.5 text-[var(--text-muted)] hover:bg-[var(--bg-active)] hover:text-[var(--text-primary)] transition cursor-pointer"
                                      title={`New thread in ${sbx.name}`}
                                    >
                                      <Plus className="h-3 w-3" />
                                    </button>
                                  </div>
                                </div>

                                {/* Threads inside sandbox */}
                                <div className="pl-3 space-y-0.5">
                                  {sbxThreads.map((thr) => {
                                    const active =
                                      activeView === 'thread' && selectedThreadId === thr.id;
                                    return (
                                      <button
                                        key={thr.id}
                                        type="button"
                                        onClick={() => selectThread(thr.id)}
                                        className={clsx(
                                          'w-full flex flex-col gap-0.5 rounded-md px-2 py-1.5 text-left transition cursor-pointer border',
                                          active
                                            ? 'bg-[var(--bg-active)] border-[var(--accent-border)] text-[var(--text-primary)]'
                                            : 'border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                                        )}
                                      >
                                        <div className="flex items-center gap-1.5 min-w-0">
                                          {thr.status === 'working' ? (
                                            <Loader2 className="h-3 w-3 shrink-0 animate-spin text-[var(--accent)]" />
                                          ) : thr.status === 'waiting_approval' ? (
                                            <AlertCircle className="h-3 w-3 shrink-0 text-[var(--amber)]" />
                                          ) : (
                                            <MessageSquare className="h-3 w-3 shrink-0 text-[var(--text-muted)]" />
                                          )}
                                          <span className="truncate text-[12px] font-medium">
                                            {thr.title}
                                          </span>
                                        </div>
                                        <div className="flex items-center gap-1.5 pl-4.5 min-w-0">
                                          {thr.branch && (
                                            <span className="inline-flex items-center gap-0.5 truncate font-mono text-[10px] text-[var(--text-muted)]">
                                              <GitBranch className="h-2.5 w-2.5 shrink-0" />
                                              <span className="truncate">{thr.branch}</span>
                                            </span>
                                          )}
                                          {thr.worktree_mode === 'worktree' && (
                                            <span className="rounded bg-[var(--emerald-muted)] px-1 text-[9px] font-mono text-[var(--emerald)] shrink-0">
                                              wt
                                            </span>
                                          )}
                                        </div>
                                      </button>
                                    );
                                  })}
                                </div>
                              </div>
                            );
                          })
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}

          {/* Unassigned sandboxes */}
          {unassignedSandboxes.length > 0 && (
            <div className="mt-3 space-y-1">
              <div className="px-1.5 text-[10px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                Unbound Sandboxes
              </div>
              {unassignedSandboxes.map((sbx) => (
                <div
                  key={sbx.id}
                  className="flex items-center justify-between rounded-md px-2 py-1 text-[11.5px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]"
                >
                  <div className="flex items-center gap-1.5 min-w-0">
                    <Box className="h-3 w-3 text-[var(--text-muted)]" />
                    <span className="truncate font-mono">{sbx.name}</span>
                  </div>
                  <Badge tone={sbx.status === 'online' ? 'emerald' : 'neutral'}>
                    {sbx.status}
                  </Badge>
                </div>
              ))}
            </div>
          )}
        </div>

        {/* Brains quick section */}
        <div className="border-t border-[var(--border-subtle)] pt-3">
          <div className="flex items-center justify-between px-1.5 mb-1">
            <span className="text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
              Project Brains
            </span>
            <button
              type="button"
              onClick={() => setActiveView('brains')}
              className="rounded p-0.5 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
              title="Open Brain Hub"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>
          <div className="space-y-0.5">
            {brains.length === 0 ? (
              <button
                type="button"
                onClick={() => setActiveView('brains')}
                className={clsx(
                  'w-full flex items-center gap-2 rounded-md px-2 py-1.5 text-[12px] cursor-pointer transition',
                  activeView === 'brains'
                    ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                )}
              >
                <Brain className="h-3.5 w-3.5 text-[var(--violet)]" />
                <span>Open Brain Hub</span>
              </button>
            ) : (
              brains.map((brain) => {
                const active = activeView === 'brains' && selectedBrainId === brain.id;
                return (
                  <button
                    key={brain.id}
                    type="button"
                    onClick={() => {
                      setSelectedBrainId(brain.id);
                      setActiveView('brains');
                    }}
                    className={clsx(
                      'w-full flex items-center justify-between gap-2 rounded-md px-2 py-1.5 text-[12px] transition cursor-pointer',
                      active
                        ? 'bg-[var(--bg-active)] text-[var(--text-primary)] font-medium'
                        : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    )}
                  >
                    <span className="flex items-center gap-1.5 min-w-0">
                      <Brain className="h-3.5 w-3.5 shrink-0 text-[var(--violet)]" />
                      <span className="truncate">{brain.name}</span>
                    </span>
                    <span className="font-mono text-[10px] text-[var(--text-muted)] shrink-0">
                      {brain.projects.length}r
                    </span>
                  </button>
                );
              })
            )}
          </div>
        </div>
      </div>

      {/* Bottom primary navigation */}
      <div className="border-t border-[var(--border-subtle)] p-2 space-y-0.5">
        <button
          type="button"
          onClick={() => setActiveView('brains')}
          className={clsx(
            'w-full flex items-center gap-2 rounded-md px-2.5 py-1.5 text-[12.5px] transition cursor-pointer',
            activeView === 'brains'
              ? 'bg-[var(--bg-active)] text-[var(--text-primary)] font-medium'
              : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
          )}
        >
          <Brain className="h-3.5 w-3.5 text-[var(--violet)]" />
          <span>Brains & Graph</span>
        </button>
        <button
          type="button"
          onClick={() => setActiveView('setup')}
          className={clsx(
            'w-full flex items-center gap-2 rounded-md px-2.5 py-1.5 text-[12.5px] transition cursor-pointer',
            activeView === 'setup'
              ? 'bg-[var(--bg-active)] text-[var(--text-primary)] font-medium'
              : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
          )}
        >
          <SlidersHorizontal className="h-3.5 w-3.5 text-[var(--cyan)]" />
          <span>Agent Setup</span>
        </button>
        <button
          type="button"
          onClick={() => setActiveView('settings')}
          className={clsx(
            'w-full flex items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-[12.5px] transition cursor-pointer',
            activeView === 'settings'
              ? 'bg-[var(--bg-active)] text-[var(--text-primary)] font-medium'
              : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
          )}
        >
          <span className="flex items-center gap-2">
            <Settings className="h-3.5 w-3.5 text-[var(--text-muted)]" />
            <span>Settings & Pairing</span>
          </span>
          {backendMode === 'demo' && <Badge tone="violet">demo</Badge>}
        </button>
      </div>

      {/* New Project Modal */}
      <Modal
        open={newProjectOpen}
        title="Create Project"
        subtitle="Group sandboxes, threads, Agent Setup, and Brain bindings for a repository."
        onClose={() => setNewProjectOpen(false)}
      >
        <form onSubmit={handleCreateProject} className="space-y-3">
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Project Name
            </label>
            <input
              type="text"
              required
              autoFocus
              value={projName}
              onChange={(e) => setProjName(e.target.value)}
              placeholder="e.g., osbx-code"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[13px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          </div>
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Git Repository URL (optional)
            </label>
            <input
              type="text"
              value={projRepoUrl}
              onChange={(e) => setProjRepoUrl(e.target.value)}
              placeholder="https://github.com/org/repo"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          </div>
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Description
            </label>
            <textarea
              rows={2}
              value={projDesc}
              onChange={(e) => setProjDesc(e.target.value)}
              placeholder="Short summary of this codebase"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          </div>
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" onClick={() => setNewProjectOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary">
              Create Project
            </Button>
          </div>
        </form>
      </Modal>

      {/* New Thread Modal */}
      <Modal
        open={!!newThreadTarget}
        title="Start New Thread"
        subtitle="Launch an isolated git worktree or workspace thread inside this sandbox."
        onClose={() => setNewThreadTarget(null)}
      >
        <form onSubmit={handleCreateThread} className="space-y-3">
          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Thread Title
            </label>
            <input
              type="text"
              autoFocus
              value={threadTitle}
              onChange={(e) => setThreadTitle(e.target.value)}
              placeholder="e.g., Add pgvector HNSW recall benchmark"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[13px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Worktree Mode
              </label>
              <select
                value={threadWorktree}
                onChange={(e) =>
                  setThreadWorktree(e.target.value as 'worktree' | 'workspace_root')
                }
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
              >
                <option value="worktree">Isolated Git Worktree</option>
                <option value="workspace_root">Workspace Root (/workspace)</option>
              </select>
            </div>
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Harness
              </label>
              <div className="relative">
                <Cpu className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-[var(--text-muted)]" />
                <select
                  value={threadHarness}
                  onChange={(e) => setThreadHarness(e.target.value)}
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] pl-7 pr-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
                >
                  <option value="claude">Claude Code (stream-json)</option>
                  <option value="agy">Antigravity agy (ACP)</option>
                </select>
              </div>
            </div>
          </div>
          {threadWorktree === 'worktree' && (
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Branch Name (auto-generated if blank)
              </label>
              <input
                type="text"
                value={threadBranch}
                onChange={(e) => setThreadBranch(e.target.value)}
                placeholder="feat/my-task"
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </div>
          )}
          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" onClick={() => setNewThreadTarget(null)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary">
              Create Thread
            </Button>
          </div>
        </form>
      </Modal>
    </aside>
  );
};
