import React from 'react';
import {
  Box,
  CheckCircle2,
  Cpu,
  Folder,
  GitBranch,
  KeyRound,
  Plug,
  SlidersHorizontal,
} from 'lucide-react';
import { useApp } from '../../state/AppContext';
import { Badge, Button, formatRelativeTime } from '../ui/Primitives';

export const SandboxInfoTab: React.FC = () => {
  const { activeSandbox, activeThread, setActiveView } = useApp();

  if (!activeSandbox) {
    return (
      <div className="p-4 text-[12px] text-[var(--text-muted)]">
        No sandbox selected. Pair an osbx microVM to inspect harnesses, secret slots, and MCP sync status.
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col overflow-y-auto p-3 space-y-3.5">
      {/* Identity Card */}
      <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 space-y-2">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            <Box className="h-4 w-4 text-[var(--accent)] shrink-0" />
            <span className="font-mono text-[12.5px] font-semibold text-[var(--text-primary)] truncate">
              {activeSandbox.name}
            </span>
          </div>
          <Badge tone={activeSandbox.status === 'online' ? 'emerald' : 'neutral'}>
            {activeSandbox.status}
          </Badge>
        </div>

        <div className="space-y-1 text-[11.5px]">
          <div className="flex items-center gap-1.5 text-[var(--text-secondary)]">
            <Folder className="h-3.5 w-3.5 text-[var(--text-muted)] shrink-0" />
            <code className="font-mono text-[11px] truncate">
              {activeThread?.worktree_path || activeSandbox.workspace_path}
            </code>
          </div>
          {activeSandbox.git_branch && (
            <div className="flex items-center gap-1.5 text-[var(--text-secondary)]">
              <GitBranch className="h-3.5 w-3.5 text-[var(--text-muted)] shrink-0" />
              <code className="font-mono text-[11px] truncate">{activeSandbox.git_branch}</code>
            </div>
          )}
          <div className="text-[11px] text-[var(--text-muted)]">
            Last heartbeat: {formatRelativeTime(activeSandbox.last_seen_at)}
          </div>
        </div>
      </div>

      {/* Detected Harnesses */}
      <div className="space-y-1.5">
        <div className="flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
          <Cpu className="h-3 w-3" />
          Detected Harnesses ({activeSandbox.harnesses.length})
        </div>
        <div className="space-y-1.5">
          {activeSandbox.harnesses.map((h) => (
            <div
              key={h.id}
              className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 space-y-1"
            >
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-[12px] text-[var(--text-primary)]">
                  {h.name || h.id}
                </span>
                <div className="flex items-center gap-1">
                  {h.protocol && <Badge tone="accent">{h.protocol}</Badge>}
                  {h.version && <Badge tone="neutral">v{h.version}</Badge>}
                </div>
              </div>
              {h.binary_path && (
                <div className="font-mono text-[10.5px] text-[var(--text-muted)] truncate">
                  {h.binary_path}
                </div>
              )}
            </div>
          ))}
        </div>
      </div>

      {/* osbx Secret Account Slots */}
      <div className="space-y-1.5">
        <div className="flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
          <KeyRound className="h-3 w-3 text-[var(--emerald)]" />
          osbx Blind Secret Slots ({activeSandbox.secret_slots.length})
        </div>
        <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] divide-y divide-[var(--border-subtle)]">
          {activeSandbox.secret_slots.length === 0 ? (
            <div className="p-2.5 text-[11.5px] text-[var(--text-muted)]">
              No named account slots detected.
            </div>
          ) : (
            activeSandbox.secret_slots.map((slot) => (
              <div key={slot.slot} className="flex items-center justify-between gap-2 px-2.5 py-2">
                <div className="min-w-0">
                  <div className="font-mono text-[11.5px] text-[var(--text-primary)] truncate">
                    {slot.slot}
                  </div>
                  {slot.label && (
                    <div className="text-[10.5px] text-[var(--text-muted)]">{slot.label}</div>
                  )}
                </div>
                <Badge tone={slot.is_default ? 'emerald' : 'neutral'}>
                  {slot.is_default ? 'default' : slot.provider}
                </Badge>
              </div>
            ))
          )}
        </div>
      </div>

      {/* Synced MCP Status */}
      <div className="space-y-1.5">
        <div className="flex items-center justify-between">
          <span className="flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            <Plug className="h-3 w-3 text-[var(--violet)]" />
            Synced MCP Bridges
          </span>
          {activeSandbox.mcp_synced && (
            <span className="inline-flex items-center gap-1 text-[10.5px] text-[var(--emerald)]">
              <CheckCircle2 className="h-3 w-3" />
              In Sync
            </span>
          )}
        </div>
        <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] divide-y divide-[var(--border-subtle)]">
          {(activeSandbox.mcp_endpoints?.length
            ? activeSandbox.mcp_endpoints
            : [
                {
                  name: 'brain-mcp (auto)',
                  url: 'http://127.0.0.1:7420/mcp',
                  managed: true,
                  status: 'connected' as const,
                },
                {
                  name: 'gortex-mcp (auto)',
                  url: 'http://127.0.0.1:7411/mcp',
                  managed: true,
                  status: activeSandbox.gortex?.running ? ('connected' as const) : ('offline' as const),
                },
              ]
          ).map((ep) => (
            <div key={ep.name} className="px-2.5 py-2 space-y-0.5">
              <div className="flex items-center justify-between gap-2">
                <span className="text-[12px] font-medium text-[var(--text-primary)]">
                  {ep.name}
                </span>
                <Badge
                  tone={
                    ep.status === 'connected'
                      ? 'emerald'
                      : ep.status === 'synced'
                      ? 'accent'
                      : 'neutral'
                  }
                >
                  {ep.status}
                </Badge>
              </div>
              <div className="font-mono text-[10.5px] text-[var(--text-muted)] truncate">
                {ep.url}
              </div>
            </div>
          ))}
        </div>
        <Button
          size="xs"
          variant="secondary"
          className="w-full"
          onClick={() => setActiveView('setup')}
        >
          <SlidersHorizontal className="h-3 w-3" />
          Configure MCP, Instructions & Skills
        </Button>
      </div>
    </div>
  );
};
