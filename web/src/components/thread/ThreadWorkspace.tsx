import React, { useEffect, useRef, useState } from 'react';
import clsx from 'clsx';
import {
  AlertTriangle,
  Brain,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Cpu,
  FileCode2,
  GitBranch,
  Loader2,
  PanelLeft,
  PanelRight,
  Shield,
  Sparkles,
  Terminal as TerminalIcon,
  User,
  Wrench,
  XCircle,
} from 'lucide-react';
import { useApp } from '../../state/AppContext';
import type { PromptRequest, Turn, TurnEvent } from '../../types/api';
import { Badge, Button, formatRelativeTime } from '../ui/Primitives';
import { OnboardingEmptyState } from '../layout/OnboardingEmptyState';
import { Composer } from './Composer';
import { MarkdownBlock } from './MarkdownBlock';

const ThinkingBlock: React.FC<{ text: string }> = ({ text }) => {
  const [open, setOpen] = useState(false);
  return (
    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)]/70 overflow-hidden">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        className="w-full flex items-center justify-between gap-2 px-3 py-1.5 text-left text-[11.5px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] transition cursor-pointer"
      >
        <span className="flex items-center gap-1.5">
          {open ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
          <Sparkles className="h-3.5 w-3.5 text-[var(--violet)]" />
          <span className="font-medium">Reasoning / Thinking</span>
          <span className="font-mono text-[10.5px] text-[var(--text-muted)]">
            ({text.length} chars)
          </span>
        </span>
      </button>
      {open && (
        <div className="border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-3.5 py-2.5 text-[12px] text-[var(--text-secondary)] whitespace-pre-wrap leading-relaxed font-mono">
          {text}
        </div>
      )}
    </div>
  );
};

const ToolCallCard: React.FC<{ event: TurnEvent }> = ({ event }) => {
  const [expanded, setExpanded] = useState(false);
  const category = event.tool_category ?? 'other';

  const icon =
    category === 'brain_mcp' ? (
      <Brain className="h-3.5 w-3.5 text-[var(--violet)]" />
    ) : category === 'gortex' ? (
      <Shield className="h-3.5 w-3.5 text-[var(--cyan)]" />
    ) : category === 'file' ? (
      <FileCode2 className="h-3.5 w-3.5 text-[var(--accent)]" />
    ) : category === 'shell' ? (
      <TerminalIcon className="h-3.5 w-3.5 text-[var(--amber)]" />
    ) : (
      <Wrench className="h-3.5 w-3.5 text-[var(--text-muted)]" />
    );

  const inputPreview =
    event.tool_input !== undefined
      ? typeof event.tool_input === 'string'
        ? event.tool_input
        : JSON.stringify(event.tool_input, null, 2)
      : '';

  return (
    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] overflow-hidden">
      <button
        type="button"
        onClick={() => setExpanded((e) => !e)}
        className="w-full flex items-center justify-between gap-2 px-3 py-2 text-left hover:bg-[var(--bg-hover)] transition cursor-pointer"
      >
        <div className="flex items-center gap-2 min-w-0">
          {expanded ? (
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
          ) : (
            <ChevronRight className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
          )}
          {icon}
          <span className="font-mono text-[12px] font-medium text-[var(--text-primary)] truncate">
            {event.tool_name || 'tool_call'}
          </span>
          {category !== 'other' && (
            <Badge
              tone={
                category === 'brain_mcp'
                  ? 'violet'
                  : category === 'gortex'
                  ? 'cyan'
                  : category === 'file'
                  ? 'accent'
                  : 'amber'
              }
            >
              {category === 'brain_mcp' ? 'Brain MCP' : category}
            </Badge>
          )}
        </div>
        <div className="flex items-center gap-2 shrink-0">
          {event.duration_ms !== undefined && (
            <span className="font-mono text-[10.5px] text-[var(--text-muted)]">
              {event.duration_ms}ms
            </span>
          )}
          {event.tool_status === 'running' ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--accent)]" />
          ) : event.tool_status === 'error' ? (
            <XCircle className="h-3.5 w-3.5 text-[var(--rose)]" />
          ) : (
            <CheckCircle2 className="h-3.5 w-3.5 text-[var(--emerald)]" />
          )}
        </div>
      </button>

      {expanded && (
        <div className="border-t border-[var(--border-subtle)] divide-y divide-[var(--border-subtle)] bg-[var(--bg-code)]">
          {inputPreview && (
            <div className="p-3">
              <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                Input
              </div>
              <pre className="overflow-x-auto font-mono text-[11.5px] text-[var(--text-secondary)] whitespace-pre-wrap">
                {inputPreview}
              </pre>
            </div>
          )}
          {event.tool_output && (
            <div className="p-3">
              <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                Output
              </div>
              <pre className="overflow-x-auto max-h-60 font-mono text-[11.5px] text-[var(--text-primary)] whitespace-pre-wrap">
                {event.tool_output}
              </pre>
            </div>
          )}
        </div>
      )}
    </div>
  );
};

const PromptCard: React.FC<{ threadId: string; prompt: PromptRequest }> = ({
  threadId,
  prompt,
}) => {
  const { respondToPrompt } = useApp();
  const [freeText, setFreeText] = useState('');
  const [submitting, setSubmitting] = useState(false);

  const handleChoose = async (decision: string) => {
    setSubmitting(true);
    await respondToPrompt(threadId, prompt.req_id, decision, freeText.trim() || undefined);
    setSubmitting(false);
  };

  return (
    <div
      className={clsx(
        'rounded-xl border p-3.5 space-y-2.5',
        prompt.resolved
          ? 'border-[var(--border-subtle)] bg-[var(--bg-surface)]/70'
          : 'border-[var(--amber)]/50 bg-[var(--amber-muted)]/40 shadow-[var(--shadow-sm)]'
      )}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-center gap-2">
          <AlertTriangle
            className={clsx(
              'h-4 w-4 shrink-0',
              prompt.resolved ? 'text-[var(--emerald)]' : 'text-[var(--amber)]'
            )}
          />
          <div>
            <div className="text-[13px] font-semibold text-[var(--text-primary)]">
              {prompt.title}
            </div>
            {prompt.description && (
              <div className="text-[12px] text-[var(--text-secondary)] mt-0.5">
                {prompt.description}
              </div>
            )}
          </div>
        </div>
        <Badge tone={prompt.resolved ? 'emerald' : 'amber'}>
          {prompt.resolved ? `Resolved: ${prompt.resolution}` : prompt.kind}
        </Badge>
      </div>

      {prompt.tool_input !== undefined && (
        <pre className="overflow-x-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] text-[var(--text-primary)]">
          {typeof prompt.tool_input === 'string'
            ? prompt.tool_input
            : JSON.stringify(prompt.tool_input, null, 2)}
        </pre>
      )}

      {!prompt.resolved && (
        <div className="space-y-2 pt-1">
          {prompt.allow_free_text && (
            <input
              type="text"
              value={freeText}
              onChange={(e) => setFreeText(e.target.value)}
              placeholder="Optional guidance or answer..."
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          )}
          <div className="flex flex-wrap items-center gap-2">
            {prompt.options.map((opt) => (
              <Button
                key={opt.id}
                size="sm"
                variant={
                  opt.style === 'primary'
                    ? 'primary'
                    : opt.style === 'danger'
                    ? 'danger'
                    : 'secondary'
                }
                disabled={submitting}
                onClick={() => void handleChoose(opt.id)}
              >
                {opt.label}
              </Button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
};

// Coalesce contiguous delta events for smooth rendering
interface RenderedSegment {
  key: string;
  kind: 'thinking' | 'assistant' | 'tool' | 'prompt' | 'error';
  text?: string;
  event?: TurnEvent;
}

function buildSegments(events: TurnEvent[]): RenderedSegment[] {
  const segments: RenderedSegment[] = [];
  for (const ev of events) {
    if (ev.type === 'thinking_delta') {
      const prev = segments[segments.length - 1];
      if (prev && prev.kind === 'thinking') {
        prev.text = (prev.text ?? '') + (ev.text ?? '');
      } else {
        segments.push({ key: ev.id, kind: 'thinking', text: ev.text ?? '' });
      }
    } else if (ev.type === 'assistant_delta') {
      const prev = segments[segments.length - 1];
      if (prev && prev.kind === 'assistant') {
        prev.text = (prev.text ?? '') + (ev.text ?? '');
      } else {
        segments.push({ key: ev.id, kind: 'assistant', text: ev.text ?? '' });
      }
    } else if (ev.type === 'tool_start' || ev.type === 'tool_end' || ev.type === 'tool_output') {
      const existingIdx = ev.tool_call_id
        ? segments.findIndex((s) => s.kind === 'tool' && s.event?.tool_call_id === ev.tool_call_id)
        : -1;
      if (existingIdx !== -1 && segments[existingIdx].event) {
        const prevEv = segments[existingIdx].event!;
        segments[existingIdx].event = {
          ...prevEv,
          ...ev,
          tool_output:
            ev.type === 'tool_output'
              ? `${prevEv.tool_output ?? ''}${ev.tool_output ?? ''}`
              : ev.tool_output ?? prevEv.tool_output,
        };
      } else {
        segments.push({ key: ev.id, kind: 'tool', event: ev });
      }
    } else if (ev.type === 'prompt_request' && ev.prompt) {
      segments.push({ key: ev.id, kind: 'prompt', event: ev });
    } else if (ev.type === 'turn_error') {
      segments.push({ key: ev.id, kind: 'error', text: ev.error || ev.text || 'Turn failed' });
    }
  }
  return segments;
}

const TurnBlock: React.FC<{ turn: Turn }> = ({ turn }) => {
  const segments = buildSegments(turn.events ?? []);
  return (
    <div className="space-y-3">
      {/* User Prompt */}
      {turn.prompt && (
        <div className="flex items-start gap-2.5">
          <div className="mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-[var(--bg-elevated)] border border-[var(--border-subtle)] text-[var(--text-secondary)]">
            <User className="h-3.5 w-3.5" />
          </div>
          <div className="flex-1 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2.5">
            <div className="flex items-center justify-between gap-2 mb-1">
              <span className="text-[11.5px] font-semibold text-[var(--text-primary)]">You</span>
              <div className="flex items-center gap-1.5 text-[10.5px] text-[var(--text-muted)] font-mono">
                <span>{turn.harness}</span>
                {turn.osbx_account_slot && <span>• {turn.osbx_account_slot}</span>}
                <span>• {formatRelativeTime(turn.created_at)}</span>
              </div>
            </div>
            <MarkdownBlock content={turn.prompt} />
          </div>
        </div>
      )}

      {/* Agent Stream */}
      <div className="flex items-start gap-2.5">
        <div className="mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-[var(--accent-muted)] border border-[var(--accent-border)] text-[var(--accent)]">
          <Cpu className="h-3.5 w-3.5" />
        </div>
        <div className="flex-1 min-w-0 space-y-2.5">
          {segments.map((seg) => {
            if (seg.kind === 'thinking' && seg.text) {
              return <ThinkingBlock key={seg.key} text={seg.text} />;
            }
            if (seg.kind === 'tool' && seg.event) {
              return <ToolCallCard key={seg.key} event={seg.event} />;
            }
            if (seg.kind === 'prompt' && seg.event?.prompt) {
              return (
                <PromptCard
                  key={seg.key}
                  threadId={turn.thread_id}
                  prompt={seg.event.prompt}
                />
              );
            }
            if (seg.kind === 'error') {
              return (
                <div
                  key={seg.key}
                  className="rounded-lg border border-[var(--rose)]/40 bg-[var(--rose-muted)] px-3 py-2 text-[12.5px] text-[var(--rose)]"
                >
                  {seg.text}
                </div>
              );
            }
            if (seg.kind === 'assistant' && seg.text) {
              return (
                <div
                  key={seg.key}
                  className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]/55 px-4 py-3"
                >
                  <MarkdownBlock content={seg.text} />
                </div>
              );
            }
            return null;
          })}

          {/* Usage & Running footer */}
          <div className="flex flex-wrap items-center gap-2 text-[11px] font-mono text-[var(--text-muted)]">
            {turn.status === 'running' && (
              <span className="inline-flex items-center gap-1 text-[var(--accent)]">
                <Loader2 className="h-3 w-3 animate-spin" />
                streaming...
              </span>
            )}
            {turn.usage && (
              <span>
                in {turn.usage.input_tokens.toLocaleString()} • out{' '}
                {turn.usage.output_tokens.toLocaleString()}
                {turn.usage.cost_usd !== undefined ? ` • $${turn.usage.cost_usd.toFixed(3)}` : ''}
              </span>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};

export const ThreadWorkspace: React.FC = () => {
  const {
    projects,
    sandboxes,
    activeThread,
    activeSandbox,
    activeProject,
    activeBrainForProject,
    turnsByThread,
    sidebarOpen,
    setSidebarOpen,
    inspectorOpen,
    setInspectorOpen,
    setInspectorTab,
    terminalOpen,
    setTerminalOpen,
    setActiveView,
    setSelectedBrainId,
  } = useApp();

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const turns = activeThread ? turnsByThread[activeThread.id] ?? [] : [];

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [turns.length, activeThread?.id]);

  // Show onboarding when no projects & no sandboxes exist yet
  if (projects.length === 0 && sandboxes.length === 0) {
    return <OnboardingEmptyState />;
  }

  return (
    <div className="flex flex-1 min-w-0 flex-col bg-[var(--bg-canvas)]">
      {/* Workspace Header */}
      <header className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2 shrink-0">
        <div className="flex items-center gap-2 min-w-0">
          {!sidebarOpen && (
            <button
              type="button"
              onClick={() => setSidebarOpen(true)}
              className="rounded-md p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
              title="Show Sidebar"
            >
              <PanelLeft className="h-4 w-4" />
            </button>
          )}
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <h1 className="truncate text-[13.5px] font-semibold text-[var(--text-primary)]">
                {activeThread?.title || activeProject?.name || 'Select or Start a Thread'}
              </h1>
              {activeThread?.status === 'working' && (
                <Badge tone="accent">
                  <Loader2 className="h-3 w-3 animate-spin" />
                  Working
                </Badge>
              )}
              {activeThread?.status === 'waiting_approval' && (
                <Badge tone="amber">Awaiting Approval</Badge>
              )}
            </div>

            <div className="mt-0.5 flex flex-wrap items-center gap-1.5">
              {activeThread?.branch && (
                <Badge tone="neutral" title={activeThread.worktree_path || '/workspace'}>
                  <GitBranch className="h-3 w-3 text-[var(--accent)]" />
                  <span className="font-mono">{activeThread.branch}</span>
                </Badge>
              )}
              {activeThread && (
                <Badge tone={activeThread.worktree_mode === 'worktree' ? 'emerald' : 'neutral'}>
                  {activeThread.worktree_mode === 'worktree' ? 'Worktree' : 'Workspace Root'}
                </Badge>
              )}
              {activeThread?.harness && (
                <Badge tone="accent">
                  <Cpu className="h-3 w-3" />
                  <span className="font-mono">{activeThread.harness}</span>
                </Badge>
              )}
              {activeBrainForProject && (
                <Badge
                  tone="violet"
                  onClick={() => {
                    setSelectedBrainId(activeBrainForProject.id);
                    setActiveView('brains');
                  }}
                  title="Open bound Project Brain"
                >
                  <Brain className="h-3 w-3" />
                  <span>{activeBrainForProject.name}</span>
                </Badge>
              )}
              {activeSandbox?.gortex?.available && (
                <Badge
                  tone={activeSandbox.gortex.running ? 'cyan' : 'neutral'}
                  onClick={() => {
                    setInspectorOpen(true);
                    setInspectorTab('gortex');
                  }}
                  title="Open Gortex Code Intelligence"
                >
                  <Shield className="h-3 w-3" />
                  <span>Gortex: {activeSandbox.gortex.hook_mode}</span>
                </Badge>
              )}
            </div>
          </div>
        </div>

        {/* Right Header Controls */}
        <div className="flex items-center gap-1.5 shrink-0">
          <Button
            size="xs"
            variant={terminalOpen ? 'primary' : 'secondary'}
            onClick={() => setTerminalOpen((o) => !o)}
            title="Toggle Sandbox Terminal (⌘J)"
          >
            <TerminalIcon className="h-3.5 w-3.5" />
            <span className="hidden sm:inline">Terminal</span>
          </Button>
          <Button
            size="xs"
            variant={inspectorOpen ? 'primary' : 'secondary'}
            onClick={() => setInspectorOpen((o) => !o)}
            title="Toggle Inspector (⌘⇧I)"
          >
            <PanelRight className="h-3.5 w-3.5" />
            <span className="hidden sm:inline">Inspector</span>
          </Button>
        </div>
      </header>

      {/* Streaming Timeline */}
      <div ref={scrollRef} className="flex-1 overflow-y-auto px-4 py-5">
        <div className="mx-auto max-w-4xl space-y-6">
          {!activeThread ? (
            <div className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)]/40 p-8 text-center space-y-2">
              <Cpu className="mx-auto h-7 w-7 text-[var(--accent)] opacity-80" />
              <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                Start a thread in {activeSandbox?.name ?? 'your sandbox'}
              </h2>
              <p className="text-[12.5px] text-[var(--text-secondary)] max-w-md mx-auto">
                Type a prompt below to launch a fresh thread in an isolated git worktree or directly in <code className="font-mono">/workspace</code>.
              </p>
            </div>
          ) : turns.length === 0 ? (
            <div className="rounded-xl border border-dashed border-[var(--border-subtle)] bg-[var(--bg-surface)]/40 p-8 text-center space-y-2">
              <Sparkles className="mx-auto h-6 w-6 text-[var(--violet)]" />
              <div className="text-[13.5px] font-medium text-[var(--text-primary)]">
                Thread ready on <code className="font-mono">{activeThread.branch || 'main'}</code>
              </div>
              <p className="text-[12px] text-[var(--text-muted)]">
                Brain <code className="font-mono">orient</code> bearings and Gortex hooks are automatically wired inside <code className="font-mono">{activeSandbox?.name}</code>.
              </p>
            </div>
          ) : (
            turns.map((turn) => <TurnBlock key={turn.id} turn={turn} />)
          )}
        </div>
      </div>

      {/* Bottom Composer */}
      <Composer />
    </div>
  );
};
