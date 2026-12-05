import React from 'react';
import clsx from 'clsx';
import { X } from 'lucide-react';
import { BrainHub } from './components/brains/BrainHub';
import { RightInspector } from './components/inspector/RightInspector';
import { CommandPalette } from './components/layout/CommandPalette';
import { StatusBanner } from './components/layout/OnboardingEmptyState';
import { Sidebar } from './components/layout/Sidebar';
import { SettingsView } from './components/settings/SettingsView';
import { AgentSetupView } from './components/setup/AgentSetupView';
import { TerminalDrawer } from './components/terminal/TerminalDrawer';
import { ThreadWorkspace } from './components/thread/ThreadWorkspace';
import { AppProvider, useApp } from './state/AppContext';

const ToastStack: React.FC = () => {
  const { toasts, dismissToast } = useApp();
  if (toasts.length === 0) return null;
  return (
    <div className="fixed bottom-4 right-4 z-50 flex flex-col gap-2 max-w-sm">
      {toasts.map((t) => (
        <div
          key={t.id}
          className={clsx(
            'flex items-start justify-between gap-2.5 rounded-lg border px-3.5 py-2.5 shadow-[var(--shadow-lg)] bg-[var(--bg-surface)]',
            t.tone === 'success' && 'border-[var(--emerald)]/50',
            t.tone === 'error' && 'border-[var(--rose)]/50',
            t.tone === 'warning' && 'border-[var(--amber)]/50',
            (!t.tone || t.tone === 'info') && 'border-[var(--border-strong)]'
          )}
        >
          <div className="min-w-0">
            <div className="text-[12.5px] font-semibold text-[var(--text-primary)]">{t.title}</div>
            {t.detail && (
              <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 break-words">
                {t.detail}
              </div>
            )}
          </div>
          <button
            type="button"
            onClick={() => dismissToast(t.id)}
            className="rounded p-0.5 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] cursor-pointer"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
};

const Shell: React.FC = () => {
  const { sidebarOpen, activeView } = useApp();

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-canvas)] text-[var(--text-primary)]">
      <StatusBanner />

      <div className="flex flex-1 min-h-0 overflow-hidden">
        {sidebarOpen && <Sidebar />}

        <div className="flex flex-1 min-w-0 flex-col overflow-hidden">
          <div className="flex flex-1 min-h-0 overflow-hidden">
            {activeView === 'thread' && <ThreadWorkspace />}
            {activeView === 'brains' && <BrainHub />}
            {activeView === 'setup' && <AgentSetupView />}
            {activeView === 'settings' && <SettingsView />}

            {activeView === 'thread' && <RightInspector />}
          </div>

          <TerminalDrawer />
        </div>
      </div>

      <CommandPalette />
      <ToastStack />
    </div>
  );
};

export const App: React.FC = () => {
  return (
    <AppProvider>
      <Shell />
    </AppProvider>
  );
};

export default App;
