import React from 'react';
import clsx from 'clsx';
import { Box, GitCompare, Shield, X } from 'lucide-react';
import { useApp, type InspectorTab } from '../../state/AppContext';
import { GitDiffTab } from './GitDiffTab';
import { GortexTab } from './GortexTab';
import { SandboxInfoTab } from './SandboxInfoTab';

const TABS: Array<{ id: InspectorTab; label: string; icon: React.ReactNode }> = [
  { id: 'diff', label: 'Git Diff', icon: <GitCompare className="h-3.5 w-3.5" /> },
  { id: 'gortex', label: 'Gortex', icon: <Shield className="h-3.5 w-3.5" /> },
  { id: 'sandbox', label: 'Sandbox', icon: <Box className="h-3.5 w-3.5" /> },
];

export const RightInspector: React.FC = () => {
  const { inspectorOpen, setInspectorOpen, inspectorTab, setInspectorTab } = useApp();

  if (!inspectorOpen) return null;

  return (
    <aside className="flex h-full w-[380px] shrink-0 flex-col border-l border-[var(--border-subtle)] bg-[var(--bg-sidebar)]">
      <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-2 py-1.5">
        <div className="flex items-center gap-1">
          {TABS.map((tab) => (
            <button
              key={tab.id}
              type="button"
              onClick={() => setInspectorTab(tab.id)}
              className={clsx(
                'inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-[12px] font-medium transition cursor-pointer',
                inspectorTab === tab.id
                  ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                  : 'text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
              )}
            >
              {tab.icon}
              <span>{tab.label}</span>
            </button>
          ))}
        </div>
        <button
          type="button"
          onClick={() => setInspectorOpen(false)}
          className="rounded-md p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
          title="Collapse Inspector"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      <div className="flex-1 min-h-0 overflow-hidden">
        {inspectorTab === 'diff' && <GitDiffTab />}
        {inspectorTab === 'gortex' && <GortexTab />}
        {inspectorTab === 'sandbox' && <SandboxInfoTab />}
      </div>
    </aside>
  );
};
