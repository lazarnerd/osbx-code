import React, { useEffect, useMemo, useState } from 'react';
import clsx from 'clsx';
import {
  Brain,
  GitBranch,
  MessageSquare,
  Moon,
  PanelRight,
  Search,
  Settings,
  Shield,
  SlidersHorizontal,
  Sparkles,
  Sun,
  Terminal,
} from 'lucide-react';
import { useApp } from '../../state/AppContext';
import type { GortexHookMode } from '../../types/api';

interface PaletteAction {
  id: string;
  group: string;
  label: string;
  detail?: string;
  icon: React.ReactNode;
  run: () => void;
}

export const CommandPalette: React.FC = () => {
  const {
    commandPaletteOpen,
    setCommandPaletteOpen,
    threads,
    brains,
    activeSandbox,
    selectThread,
    setSelectedBrainId,
    setActiveView,
    setInspectorOpen,
    setInspectorTab,
    setTerminalOpen,
    theme,
    toggleTheme,
    updateGortexHookMode,
    backendMode,
    enableDemoMode,
    retryLiveConnection,
  } = useApp();

  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState(0);

  const actions = useMemo<PaletteAction[]>(() => {
    const items: PaletteAction[] = [
      {
        id: 'nav-brains',
        group: 'Navigation',
        label: 'Open Brain Hub & Knowledge Graph',
        icon: <Brain className="h-3.5 w-3.5 text-[var(--violet)]" />,
        run: () => setActiveView('brains'),
      },
      {
        id: 'nav-setup',
        group: 'Navigation',
        label: 'Open Agent Setup (MCP, Instructions, Skills)',
        icon: <SlidersHorizontal className="h-3.5 w-3.5 text-[var(--cyan)]" />,
        run: () => setActiveView('setup'),
      },
      {
        id: 'nav-settings',
        group: 'Navigation',
        label: 'Open Settings & Sandbox Pairing',
        icon: <Settings className="h-3.5 w-3.5 text-[var(--text-muted)]" />,
        run: () => setActiveView('settings'),
      },
      {
        id: 'toggle-terminal',
        group: 'Workspace',
        label: 'Toggle Sandbox PTY Terminal Drawer',
        detail: '⌘J',
        icon: <Terminal className="h-3.5 w-3.5 text-[var(--emerald)]" />,
        run: () => setTerminalOpen((o) => !o),
      },
      {
        id: 'toggle-inspector',
        group: 'Workspace',
        label: 'Toggle Right Inspector Panel',
        detail: '⌘⇧I',
        icon: <PanelRight className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => setInspectorOpen((o) => !o),
      },
      {
        id: 'open-diff',
        group: 'Workspace',
        label: 'Inspect Git Diff',
        icon: <GitBranch className="h-3.5 w-3.5 text-[var(--amber)]" />,
        run: () => {
          setInspectorOpen(true);
          setInspectorTab('diff');
        },
      },
      {
        id: 'open-gortex',
        group: 'Workspace',
        label: 'Inspect Gortex Code Intelligence',
        icon: <Shield className="h-3.5 w-3.5 text-[var(--cyan)]" />,
        run: () => {
          setInspectorOpen(true);
          setInspectorTab('gortex');
        },
      },
      {
        id: 'toggle-theme',
        group: 'Workspace',
        label: `Switch to ${theme === 'dark' ? 'Light' : 'Dark'} Theme`,
        icon:
          theme === 'dark' ? (
            <Sun className="h-3.5 w-3.5 text-[var(--amber)]" />
          ) : (
            <Moon className="h-3.5 w-3.5 text-[var(--accent)]" />
          ),
        run: toggleTheme,
      },
    ];

    if (backendMode !== 'demo') {
      items.push({
        id: 'mode-demo',
        group: 'Workspace',
        label: 'Load Interactive Demo Workspace',
        detail: 'Preview UI with sample data',
        icon: <Sparkles className="h-3.5 w-3.5 text-[var(--violet)]" />,
        run: enableDemoMode,
      });
    } else {
      items.push({
        id: 'mode-live',
        group: 'Workspace',
        label: 'Reconnect to Live osbx-code-server',
        icon: <Sparkles className="h-3.5 w-3.5 text-[var(--emerald)]" />,
        run: () => {
          void retryLiveConnection();
        },
      });
    }

    if (activeSandbox?.gortex?.available) {
      const modes: GortexHookMode[] = ['enrich', 'nudge', 'consult-unlock', 'deny', 'none'];
      for (const m of modes) {
        items.push({
          id: `gortex-mode-${m}`,
          group: 'Gortex Hook Mode',
          label: `Set Gortex hook_mode → ${m}`,
          detail: activeSandbox.name,
          icon: <Shield className="h-3.5 w-3.5 text-[var(--cyan)]" />,
          run: () => {
            void updateGortexHookMode(activeSandbox.id, m);
          },
        });
      }
    }

    for (const thr of threads) {
      items.push({
        id: `thread-${thr.id}`,
        group: 'Threads',
        label: thr.title,
        detail: thr.branch || thr.harness,
        icon: <MessageSquare className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => selectThread(thr.id),
      });
    }

    for (const b of brains) {
      items.push({
        id: `brain-${b.id}`,
        group: 'Brains',
        label: `Brain: ${b.name}`,
        detail: `${b.projects.length} bound repos`,
        icon: <Brain className="h-3.5 w-3.5 text-[var(--violet)]" />,
        run: () => {
          setSelectedBrainId(b.id);
          setActiveView('brains');
        },
      });
    }

    return items;
  }, [
    activeSandbox,
    backendMode,
    brains,
    enableDemoMode,
    retryLiveConnection,
    selectThread,
    setActiveView,
    setInspectorOpen,
    setInspectorTab,
    setSelectedBrainId,
    setTerminalOpen,
    theme,
    threads,
    toggleTheme,
    updateGortexHookMode,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return actions;
    return actions.filter(
      (a) =>
        a.label.toLowerCase().includes(q) ||
        a.group.toLowerCase().includes(q) ||
        (a.detail && a.detail.toLowerCase().includes(q))
    );
  }, [actions, query]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [query, commandPaletteOpen]);

  useEffect(() => {
    if (!commandPaletteOpen) {
      setQuery('');
      return;
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setCommandPaletteOpen(false);
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        setSelectedIdx((i) => (filtered.length ? (i + 1) % filtered.length : 0));
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setSelectedIdx((i) =>
          filtered.length ? (i - 1 + filtered.length) % filtered.length : 0
        );
      } else if (e.key === 'Enter' && filtered[selectedIdx]) {
        e.preventDefault();
        filtered[selectedIdx].run();
        setCommandPaletteOpen(false);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [commandPaletteOpen, filtered, selectedIdx, setCommandPaletteOpen]);

  if (!commandPaletteOpen) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/55 pt-[14vh] p-4 backdrop-blur-[2px]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) setCommandPaletteOpen(false);
      }}
    >
      <div className="w-full max-w-xl overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] shadow-[var(--shadow-lg)]">
        <div className="flex items-center gap-2.5 border-b border-[var(--border-subtle)] px-3.5 py-2.5">
          <Search className="h-4 w-4 text-[var(--text-muted)]" />
          <input
            type="text"
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Jump to thread, brain, Gortex hook_mode, or action..."
            className="flex-1 bg-transparent text-[13.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
          />
          <kbd className="rounded border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
            ESC
          </kbd>
        </div>

        <div className="max-h-[360px] overflow-y-auto p-1.5">
          {filtered.length === 0 ? (
            <div className="py-8 text-center text-[12.5px] text-[var(--text-muted)]">
              No matching commands
            </div>
          ) : (
            filtered.map((item, idx) => (
              <button
                key={item.id}
                type="button"
                onMouseEnter={() => setSelectedIdx(idx)}
                onClick={() => {
                  item.run();
                  setCommandPaletteOpen(false);
                }}
                className={clsx(
                  'w-full flex items-center justify-between gap-2 rounded-lg px-3 py-2 text-left transition cursor-pointer',
                  idx === selectedIdx
                    ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                )}
              >
                <span className="flex items-center gap-2.5 min-w-0">
                  {item.icon}
                  <span className="truncate text-[12.5px] font-medium">{item.label}</span>
                </span>
                <span className="flex items-center gap-2 shrink-0">
                  {item.detail && (
                    <span className="font-mono text-[11px] text-[var(--text-muted)]">
                      {item.detail}
                    </span>
                  )}
                  <span className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                    {item.group}
                  </span>
                </span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
