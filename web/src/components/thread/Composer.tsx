import React, { useEffect, useState } from 'react';
import clsx from 'clsx';
import {
  CornerDownLeft,
  Cpu,
  GitBranch,
  KeyRound,
  Layers,
  ListPlus,
  Navigation,
  ShieldCheck,
  Square,
} from 'lucide-react';
import { useApp } from '../../state/AppContext';
import type { EffortLevel, HarnessId, PermissionMode, TurnMode } from '../../types/api';
import { Button } from '../ui/Primitives';

const DEFAULT_MODELS: Record<string, string[]> = {
  claude: ['claude-sonnet-4-5', 'claude-opus-4-1', 'claude-haiku-3-5'],
  agy: ['gemini-2.5-pro', 'gemini-2.5-flash', 'claude-sonnet-4-5'],
};

export const Composer: React.FC = () => {
  const { activeThread, activeSandbox, sendTurn, interruptThread, createThread, activeProject } =
    useApp();

  const [prompt, setPrompt] = useState('');
  const [harness, setHarness] = useState<HarnessId>(activeThread?.harness || 'claude');
  const [model, setModel] = useState<string>(activeThread?.model || 'claude-sonnet-4-5');
  const [effort, setEffort] = useState<EffortLevel>(activeThread?.effort || 'high');
  const [permissionMode, setPermissionMode] = useState<PermissionMode>(
    activeThread?.permission_mode || 'default'
  );
  const [accountSlot, setAccountSlot] = useState<string>(
    activeThread?.osbx_account_slot || activeSandbox?.secret_slots[0]?.slot || ''
  );
  const [worktreeEnabled, setWorktreeEnabled] = useState<boolean>(
    activeThread?.worktree_mode === 'worktree'
  );
  const [branchInput, setBranchInput] = useState<string>(activeThread?.branch || '');

  useEffect(() => {
    if (!activeThread) return;
    setHarness(activeThread.harness || 'claude');
    setModel(activeThread.model || DEFAULT_MODELS[activeThread.harness]?.[0] || 'claude-sonnet-4-5');
    setEffort(activeThread.effort || 'high');
    setPermissionMode(activeThread.permission_mode || 'default');
    setAccountSlot(
      activeThread.osbx_account_slot || activeSandbox?.secret_slots[0]?.slot || ''
    );
    setWorktreeEnabled(activeThread.worktree_mode === 'worktree');
    setBranchInput(activeThread.branch || '');
  }, [activeThread, activeSandbox]);

  const detectedHarnesses = activeSandbox?.harnesses.length
    ? activeSandbox.harnesses
    : [
        { id: 'claude', name: 'Claude Code', available: true, models: DEFAULT_MODELS.claude },
        { id: 'agy', name: 'Antigravity (agy)', available: true, models: DEFAULT_MODELS.agy },
      ];

  const activeHarnessInfo = detectedHarnesses.find((h) => h.id === harness);
  const modelOptions = activeHarnessInfo?.models?.length
    ? activeHarnessInfo.models
    : DEFAULT_MODELS[harness] ?? ['claude-sonnet-4-5'];

  const isRunning =
    activeThread?.status === 'working' || activeThread?.status === 'waiting_approval';

  const handleHarnessChange = (next: string) => {
    setHarness(next);
    const info = detectedHarnesses.find((h) => h.id === next);
    const models = info?.models?.length ? info.models : DEFAULT_MODELS[next] ?? [];
    if (models.length && !models.includes(model)) {
      setModel(models[0]);
    }
  };

  const dispatch = async (mode: TurnMode) => {
    const trimmed = prompt.trim();
    if (!trimmed) return;

    let targetThreadId = activeThread?.id;
    if (!targetThreadId && activeProject && activeSandbox) {
      const created = await createThread({
        project_id: activeProject.id,
        sandbox_id: activeSandbox.id,
        title: trimmed.slice(0, 60),
        worktree_mode: worktreeEnabled ? 'worktree' : 'workspace_root',
        branch: branchInput.trim() || undefined,
        harness,
        model,
        effort,
        permission_mode: permissionMode,
        osbx_account_slot: accountSlot || undefined,
      });
      targetThreadId = created?.id;
    }

    if (!targetThreadId) return;
    setPrompt('');
    await sendTurn(targetThreadId, {
      prompt: trimmed,
      harness,
      model,
      effort,
      permission_mode: permissionMode,
      osbx_account_slot: accountSlot || undefined,
      mode,
    });
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      e.preventDefault();
      void dispatch(isRunning ? 'queue' : 'send');
    }
  };

  return (
    <div className="border-t border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3">
      <div className="mx-auto max-w-4xl rounded-xl border border-[var(--border-strong)] bg-[var(--bg-canvas)] shadow-[var(--shadow-sm)] focus-within:border-[var(--accent)] transition">
        {/* Top metadata bar inside composer */}
        <div className="flex flex-wrap items-center gap-1.5 border-b border-[var(--border-subtle)] px-2.5 py-1.5 text-[11px]">
          {/* Harness */}
          <label className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[var(--text-secondary)]">
            <Cpu className="h-3 w-3 text-[var(--accent)]" />
            <select
              value={harness}
              onChange={(e) => handleHarnessChange(e.target.value)}
              className="bg-transparent font-mono text-[11px] text-[var(--text-primary)] focus:outline-none cursor-pointer"
              title="Coding Harness"
            >
              {detectedHarnesses.map((h) => (
                <option key={h.id} value={h.id} className="bg-[var(--bg-surface)]">
                  {h.id}
                </option>
              ))}
            </select>
          </label>

          {/* Model */}
          <label className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[var(--text-secondary)]">
            <select
              value={model}
              onChange={(e) => setModel(e.target.value)}
              className="bg-transparent font-mono text-[11px] text-[var(--text-primary)] focus:outline-none cursor-pointer max-w-[155px]"
              title="Model"
            >
              {modelOptions.map((m) => (
                <option key={m} value={m} className="bg-[var(--bg-surface)]">
                  {m}
                </option>
              ))}
            </select>
          </label>

          {/* Effort */}
          <label className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[var(--text-secondary)]">
            <Layers className="h-3 w-3 text-[var(--violet)]" />
            <select
              value={effort}
              onChange={(e) => setEffort(e.target.value as EffortLevel)}
              className="bg-transparent font-mono text-[11px] text-[var(--text-primary)] focus:outline-none cursor-pointer"
              title="Reasoning Effort"
            >
              <option value="low" className="bg-[var(--bg-surface)]">effort: low</option>
              <option value="medium" className="bg-[var(--bg-surface)]">effort: med</option>
              <option value="high" className="bg-[var(--bg-surface)]">effort: high</option>
              <option value="max" className="bg-[var(--bg-surface)]">effort: max</option>
            </select>
          </label>

          {/* osbx secret account slot */}
          <label
            className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[var(--text-secondary)]"
            title="Blind credential routing via HTTPS_PROXY=http://<slot>@127.0.0.1:3128"
          >
            <KeyRound className="h-3 w-3 text-[var(--emerald)]" />
            <select
              value={accountSlot}
              onChange={(e) => setAccountSlot(e.target.value)}
              className="bg-transparent font-mono text-[11px] text-[var(--text-primary)] focus:outline-none cursor-pointer max-w-[165px]"
            >
              {(activeSandbox?.secret_slots.length
                ? activeSandbox.secret_slots
                : [{ slot: 'default', provider: 'osbx', label: 'Sandbox Default' }]
              ).map((s) => (
                <option key={s.slot} value={s.slot} className="bg-[var(--bg-surface)]">
                  {s.slot}
                </option>
              ))}
            </select>
          </label>

          {/* Permission Mode */}
          <label className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 text-[var(--text-secondary)]">
            <ShieldCheck className="h-3 w-3 text-[var(--amber)]" />
            <select
              value={permissionMode}
              onChange={(e) => setPermissionMode(e.target.value as PermissionMode)}
              className="bg-transparent font-mono text-[11px] text-[var(--text-primary)] focus:outline-none cursor-pointer"
              title="Permission Mode"
            >
              <option value="default" className="bg-[var(--bg-surface)]">perm: default</option>
              <option value="acceptEdits" className="bg-[var(--bg-surface)]">perm: acceptEdits</option>
              <option value="plan" className="bg-[var(--bg-surface)]">perm: plan</option>
              <option value="bypassPermissions" className="bg-[var(--bg-surface)]">perm: bypass</option>
            </select>
          </label>

          {/* Worktree toggle + branch */}
          <div className="ml-auto flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => setWorktreeEnabled((w) => !w)}
              className={clsx(
                'inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 font-mono text-[10.5px] transition cursor-pointer',
                worktreeEnabled
                  ? 'border-[var(--emerald)]/40 bg-[var(--emerald-muted)] text-[var(--emerald)]'
                  : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-muted)]'
              )}
              title="Toggle isolated git worktree vs workspace root"
            >
              <GitBranch className="h-3 w-3" />
              <span>{worktreeEnabled ? 'worktree' : 'root'}</span>
            </button>
            {worktreeEnabled && (
              <input
                type="text"
                value={branchInput}
                onChange={(e) => setBranchInput(e.target.value)}
                placeholder="branch"
                className="w-32 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            )}
          </div>
        </div>

        {/* Prompt textarea */}
        <div className="p-2.5">
          <textarea
            rows={2}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={handleKeyDown}
            placeholder={
              activeThread
                ? `Instruct ${harness} in ${activeThread.worktree_path || '/workspace'}... (⌘Enter to send)`
                : 'Describe a task for the sandbox agent...'
            }
            className="w-full resize-none bg-transparent text-[13px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none leading-relaxed"
          />

          <div className="mt-2 flex items-center justify-between gap-2">
            <span className="text-[11px] text-[var(--text-muted)]">
              Blind secrets via <code className="font-mono">osbx-proxy</code> • Brain MCP auto-wired
            </span>

            <div className="flex items-center gap-1.5">
              {isRunning && activeThread && (
                <>
                  <Button
                    size="xs"
                    variant="danger"
                    onClick={() => void interruptThread(activeThread.id)}
                    title="Interrupt active turn"
                  >
                    <Square className="h-3 w-3 fill-current" />
                    Interrupt
                  </Button>
                  <Button
                    size="xs"
                    variant="secondary"
                    disabled={!prompt.trim()}
                    onClick={() => void dispatch('steer')}
                    title="Steer the currently running turn"
                  >
                    <Navigation className="h-3 w-3" />
                    Steer
                  </Button>
                  <Button
                    size="xs"
                    variant="primary"
                    disabled={!prompt.trim()}
                    onClick={() => void dispatch('queue')}
                    title="Queue next turn"
                  >
                    <ListPlus className="h-3 w-3" />
                    Queue
                  </Button>
                </>
              )}
              {!isRunning && (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={!prompt.trim()}
                  onClick={() => void dispatch('send')}
                >
                  <span>Send</span>
                  <CornerDownLeft className="h-3 w-3" />
                </Button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
