import React, { useEffect, useState } from 'react';
import clsx from 'clsx';
import {
  Activity,
  ArrowDownLeft,
  ArrowUpRight,
  Flame,
  Loader2,
  RefreshCw,
  Search,
  Shield,
} from 'lucide-react';
import { api } from '../../lib/api';
import { DEMO_GORTEX_IMPACT, DEMO_GORTEX_SYMBOLS } from '../../lib/demoData';
import { useApp } from '../../state/AppContext';
import type {
  GortexHookMode,
  GortexImpactEntry,
  GortexStatus,
  GortexSymbolMatch,
} from '../../types/api';
import { Badge, Button } from '../ui/Primitives';

const HOOK_MODES: Array<{ value: GortexHookMode; label: string; hint: string }> = [
  { value: 'enrich', label: 'enrich', hint: 'Attach AST context to tool calls' },
  { value: 'nudge', label: 'nudge', hint: 'Soft reminders to check callers' },
  { value: 'consult-unlock', label: 'unlock', hint: 'Require Gortex consult before edit' },
  { value: 'deny', label: 'deny', hint: 'Block risky unverified edits' },
  { value: 'none', label: 'none', hint: 'Hooks disabled (--no-hooks)' },
];

export const GortexTab: React.FC = () => {
  const { backendMode, activeSandbox, updateGortexHookMode } = useApp();
  const [status, setStatus] = useState<GortexStatus | null>(activeSandbox?.gortex ?? null);
  const [searchQuery, setSearchQuery] = useState('');
  const [symbols, setSymbols] = useState<GortexSymbolMatch[]>([]);
  const [impact, setImpact] = useState<GortexImpactEntry[]>([]);
  const [selectedSymbolId, setSelectedSymbolId] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [updatingMode, setUpdatingMode] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setStatus(activeSandbox?.gortex ?? null);
    if (!activeSandbox) return;
    if (backendMode === 'demo') {
      setSymbols(DEMO_GORTEX_SYMBOLS);
      setImpact(DEMO_GORTEX_IMPACT);
      setSelectedSymbolId(DEMO_GORTEX_SYMBOLS[0]?.id ?? null);
      return;
    }
    void (async () => {
      try {
        const st = await api.getGortexStatus(activeSandbox.id);
        setStatus(st);
      } catch {
        // fallback to cached sandbox inventory status
      }
    })();
  }, [activeSandbox, backendMode]);

  const handleSetMode = async (mode: GortexHookMode) => {
    if (!activeSandbox) return;
    setUpdatingMode(true);
    await updateGortexHookMode(activeSandbox.id, mode);
    setStatus((prev) => (prev ? { ...prev, hook_mode: mode } : prev));
    setUpdatingMode(false);
  };

  const handleSearch = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!activeSandbox) return;
    const q = searchQuery.trim();
    if (backendMode === 'demo') {
      const filtered = q
        ? DEMO_GORTEX_SYMBOLS.filter(
            (s) =>
              s.name.toLowerCase().includes(q.toLowerCase()) ||
              s.file.toLowerCase().includes(q.toLowerCase())
          )
        : DEMO_GORTEX_SYMBOLS;
      setSymbols(filtered);
      setSelectedSymbolId(filtered[0]?.id ?? null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const res = await api.queryGortex(activeSandbox.id, {
        kind: 'search',
        query: q,
      });
      setSymbols(res.symbols ?? []);
      if (res.impact) setImpact(res.impact);
      setSelectedSymbolId(res.symbols?.[0]?.id ?? null);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gortex query failed');
    } finally {
      setLoading(false);
    }
  };

  const handleRefreshImpact = async () => {
    if (!activeSandbox) return;
    if (backendMode === 'demo') {
      setImpact(DEMO_GORTEX_IMPACT);
      return;
    }
    setLoading(true);
    try {
      const res = await api.queryGortex(activeSandbox.id, { kind: 'impact' });
      setImpact(res.impact ?? []);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Impact query failed');
    } finally {
      setLoading(false);
    }
  };

  if (!activeSandbox) {
    return (
      <div className="p-4 text-[12px] text-[var(--text-muted)]">
        No active sandbox selected.
      </div>
    );
  }

  const currentSymbol = symbols.find((s) => s.id === selectedSymbolId) ?? symbols[0] ?? null;

  return (
    <div className="flex h-full flex-col overflow-y-auto p-3 space-y-3.5">
      {/* Daemon status card */}
      <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 space-y-2.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Shield className="h-4 w-4 text-[var(--cyan)]" />
            <span className="text-[12.5px] font-semibold text-[var(--text-primary)]">
              Gortex Daemon
            </span>
            {status?.version && (
              <span className="font-mono text-[10.5px] text-[var(--text-muted)]">
                v{status.version}
              </span>
            )}
          </div>
          <Badge tone={status?.running ? 'emerald' : status?.available ? 'amber' : 'neutral'}>
            <Activity className="h-3 w-3" />
            {status?.running ? 'Online :7411' : status?.available ? 'Stopped' : 'Not Installed'}
          </Badge>
        </div>

        {status?.indexed_symbols !== undefined && (
          <div className="flex items-center gap-3 font-mono text-[11px] text-[var(--text-muted)]">
            <span>{status.indexed_files ?? 0} files</span>
            <span>•</span>
            <span>{status.indexed_symbols.toLocaleString()} symbols</span>
            <span>•</span>
            <span>{(status.tracked_workspaces ?? []).length} tracked</span>
          </div>
        )}

        {/* Live hook_mode segmented control */}
        <div className="space-y-1">
          <div className="flex items-center justify-between text-[11px] text-[var(--text-muted)]">
            <span>Live Hook Mode</span>
            {updatingMode && <Loader2 className="h-3 w-3 animate-spin text-[var(--accent)]" />}
          </div>
          <div className="grid grid-cols-5 gap-1 rounded-lg bg-[var(--bg-canvas)] p-1 border border-[var(--border-subtle)]">
            {HOOK_MODES.map((m) => {
              const active = (status?.hook_mode ?? 'none') === m.value;
              return (
                <button
                  key={m.value}
                  type="button"
                  disabled={updatingMode || !status?.available}
                  onClick={() => void handleSetMode(m.value)}
                  title={m.hint}
                  className={clsx(
                    'rounded-md py-1 text-[10.5px] font-mono font-medium transition cursor-pointer disabled:opacity-45',
                    active
                      ? 'bg-[var(--cyan)] text-slate-950 shadow-xs'
                      : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                  )}
                >
                  {m.label}
                </button>
              );
            })}
          </div>
        </div>
      </div>

      {/* Symbol & File Search */}
      <form onSubmit={handleSearch} className="flex items-center gap-1.5">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-[var(--text-muted)]" />
          <input
            type="text"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            placeholder="Search symbols or files via /v1/*..."
            className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] pl-8 pr-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:border-[var(--cyan)] focus:outline-none"
          />
        </div>
        <Button size="sm" variant="secondary" type="submit" disabled={loading}>
          {loading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : 'Query'}
        </Button>
      </form>

      {error && (
        <div className="rounded-lg border border-[var(--rose)]/40 bg-[var(--rose-muted)] px-2.5 py-1.5 text-[11.5px] text-[var(--rose)]">
          {error}
        </div>
      )}

      {/* Symbol results + Callers/Callees */}
      <div className="space-y-2">
        <div className="text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
          Symbols ({symbols.length})
        </div>
        {symbols.length === 0 ? (
          <div className="rounded-lg border border-dashed border-[var(--border-subtle)] p-3 text-[11.5px] text-[var(--text-muted)]">
            Search any function, struct, trait, or file to inspect callers & callees.
          </div>
        ) : (
          <div className="space-y-1.5">
            {symbols.map((sym) => {
              const selected = sym.id === currentSymbol?.id;
              return (
                <button
                  key={sym.id}
                  type="button"
                  onClick={() => setSelectedSymbolId(sym.id)}
                  className={clsx(
                    'w-full rounded-lg border p-2.5 text-left transition cursor-pointer',
                    selected
                      ? 'border-[var(--cyan)]/50 bg-[var(--bg-active)]/70'
                      : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)]'
                  )}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono text-[12px] font-semibold text-[var(--text-primary)] truncate">
                      {sym.name}
                    </span>
                    <Badge tone="cyan">{sym.kind}</Badge>
                  </div>
                  <div className="mt-0.5 font-mono text-[10.5px] text-[var(--text-muted)] truncate">
                    {sym.file}:{sym.line}
                  </div>
                  {selected && (
                    <div className="mt-2 space-y-2 border-t border-[var(--border-subtle)] pt-2">
                      {sym.signature && (
                        <pre className="overflow-x-auto rounded bg-[var(--bg-code)] p-1.5 font-mono text-[10.5px] text-[var(--text-secondary)]">
                          {sym.signature}
                        </pre>
                      )}
                      {sym.callers && sym.callers.length > 0 && (
                        <div className="space-y-1">
                          <div className="flex items-center gap-1 text-[10.5px] font-medium text-[var(--amber)]">
                            <ArrowDownLeft className="h-3 w-3" />
                            Callers ({sym.callers.length})
                          </div>
                          {sym.callers.map((c, idx) => (
                            <div
                              key={idx}
                              className="flex items-center justify-between gap-2 font-mono text-[10.5px] text-[var(--text-secondary)] pl-3"
                            >
                              <span className="truncate">{c.name}</span>
                              <span className="text-[var(--text-muted)] shrink-0">:{c.line}</span>
                            </div>
                          ))}
                        </div>
                      )}
                      {sym.callees && sym.callees.length > 0 && (
                        <div className="space-y-1">
                          <div className="flex items-center gap-1 text-[10.5px] font-medium text-[var(--emerald)]">
                            <ArrowUpRight className="h-3 w-3" />
                            Callees ({sym.callees.length})
                          </div>
                          {sym.callees.map((c, idx) => (
                            <div
                              key={idx}
                              className="flex items-center justify-between gap-2 font-mono text-[10.5px] text-[var(--text-secondary)] pl-3"
                            >
                              <span className="truncate">{c.name}</span>
                              <span className="text-[var(--text-muted)] shrink-0">:{c.line}</span>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}
                </button>
              );
            })}
          </div>
        )}
      </div>

      {/* Blast Radius / Diff Impact */}
      <div className="space-y-2 pt-1">
        <div className="flex items-center justify-between">
          <span className="flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            <Flame className="h-3 w-3 text-[var(--amber)]" />
            Diff Blast Radius
          </span>
          <Button size="xs" variant="ghost" onClick={() => void handleRefreshImpact()}>
            <RefreshCw className="h-3 w-3" />
          </Button>
        </div>
        {impact.length === 0 ? (
          <div className="text-[11.5px] text-[var(--text-muted)]">
            No impacted symbols reported for current diff.
          </div>
        ) : (
          <div className="space-y-1.5">
            {impact.map((item, i) => (
              <div
                key={i}
                className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 space-y-1"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-mono text-[11.5px] font-medium text-[var(--text-primary)] truncate">
                    {item.symbol}
                  </span>
                  <Badge
                    tone={
                      item.risk === 'high' ? 'rose' : item.risk === 'medium' ? 'amber' : 'emerald'
                    }
                  >
                    d={item.distance} • {item.risk}
                  </Badge>
                </div>
                <div className="font-mono text-[10.5px] text-[var(--text-muted)] truncate">
                  {item.file}
                </div>
                <p className="text-[11.5px] text-[var(--text-secondary)]">{item.reason}</p>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
};
