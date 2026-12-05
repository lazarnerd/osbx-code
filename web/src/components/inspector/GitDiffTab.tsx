import React, { useCallback, useEffect, useState } from 'react';
import clsx from 'clsx';
import { FileCode2, GitBranch, RefreshCw } from 'lucide-react';
import { api } from '../../lib/api';
import { DEMO_GIT_DIFF, DEMO_GIT_STATUS } from '../../lib/demoData';
import { useApp } from '../../state/AppContext';
import type { GitDiffResponse, GitStatusResponse } from '../../types/api';
import { Badge, Button } from '../ui/Primitives';

const statusColors: Record<string, string> = {
  M: 'text-[var(--amber)]',
  A: 'text-[var(--emerald)]',
  D: 'text-[var(--rose)]',
  R: 'text-[var(--cyan)]',
  '?': 'text-[var(--violet)]',
};

export const GitDiffTab: React.FC = () => {
  const { backendMode, activeThread } = useApp();
  const [status, setStatus] = useState<GitStatusResponse | null>(null);
  const [diff, setDiff] = useState<GitDiffResponse | null>(null);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    if (!activeThread) {
      setStatus(null);
      setDiff(null);
      return;
    }
    if (backendMode === 'demo') {
      setStatus(DEMO_GIT_STATUS);
      setDiff(DEMO_GIT_DIFF);
      setSelectedFile((prev) => prev ?? DEMO_GIT_DIFF.files[0]?.path ?? null);
      setError(null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const [st, df] = await Promise.all([
        api.getThreadGitStatus(activeThread.id),
        api.getThreadGitDiff(activeThread.id),
      ]);
      setStatus(st);
      setDiff(df);
      setSelectedFile((prev) =>
        prev && df.files.some((f) => f.path === prev) ? prev : df.files[0]?.path ?? null
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Unable to fetch git status');
    } finally {
      setLoading(false);
    }
  }, [activeThread, backendMode]);

  useEffect(() => {
    void load();
  }, [load]);

  if (!activeThread) {
    return (
      <div className="p-4 text-[12px] text-[var(--text-muted)]">
        Select a thread to inspect its live workspace or worktree Git diff.
      </div>
    );
  }

  const activeDiffFile = diff?.files.find((f) => f.path === selectedFile) ?? diff?.files[0] ?? null;

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Branch summary bar */}
      <div className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-3 py-2">
        <div className="flex items-center gap-1.5 min-w-0">
          <GitBranch className="h-3.5 w-3.5 text-[var(--accent)] shrink-0" />
          <span className="truncate font-mono text-[11.5px] font-medium text-[var(--text-primary)]">
            {status?.branch || activeThread.branch || 'HEAD'}
          </span>
          {status?.ahead ? <Badge tone="emerald">+{status.ahead}</Badge> : null}
        </div>
        <Button size="xs" variant="ghost" onClick={() => void load()} disabled={loading}>
          <RefreshCw className={clsx('h-3 w-3', loading && 'animate-spin')} />
        </Button>
      </div>

      {error && (
        <div className="m-3 rounded-lg border border-[var(--rose)]/40 bg-[var(--rose-muted)] px-3 py-2 text-[11.5px] text-[var(--rose)]">
          {error}
        </div>
      )}

      {/* Changed files list */}
      <div className="max-h-44 overflow-y-auto border-b border-[var(--border-subtle)] p-1.5 space-y-0.5">
        {!status || status.files.length === 0 ? (
          <div className="px-2 py-3 text-center text-[11.5px] text-[var(--text-muted)]">
            Working tree clean
          </div>
        ) : (
          status.files.map((f) => {
            const isSelected = f.path === (activeDiffFile?.path ?? selectedFile);
            return (
              <button
                key={f.path}
                type="button"
                onClick={() => setSelectedFile(f.path)}
                className={clsx(
                  'w-full flex items-center justify-between gap-2 rounded-md px-2 py-1 text-left transition cursor-pointer',
                  isSelected
                    ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                    : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                )}
              >
                <span className="flex items-center gap-1.5 min-w-0">
                  <span
                    className={clsx(
                      'w-3 text-center font-mono text-[11px] font-bold shrink-0',
                      statusColors[f.status] ?? 'text-[var(--text-muted)]'
                    )}
                  >
                    {f.status}
                  </span>
                  <FileCode2 className="h-3 w-3 shrink-0 text-[var(--text-muted)]" />
                  <span className="truncate font-mono text-[11px]">{f.path}</span>
                </span>
                <span className="flex items-center gap-1 font-mono text-[10.5px] shrink-0">
                  {f.additions > 0 && <span className="text-[var(--emerald)]">+{f.additions}</span>}
                  {f.deletions > 0 && <span className="text-[var(--rose)]">-{f.deletions}</span>}
                </span>
              </button>
            );
          })
        )}
      </div>

      {/* Unified Diff viewer */}
      <div className="flex-1 overflow-auto bg-[var(--bg-code)]">
        {!activeDiffFile ? (
          <div className="p-4 text-[12px] text-[var(--text-muted)]">
            No diff hunks to display.
          </div>
        ) : (
          <div className="min-w-max">
            <div className="sticky top-0 z-10 flex items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-1.5 font-mono text-[11px] text-[var(--text-secondary)]">
              <span className="truncate">{activeDiffFile.path}</span>
              <span className="shrink-0 ml-2">
                <span className="text-[var(--emerald)]">+{activeDiffFile.additions}</span>{' '}
                <span className="text-[var(--rose)]">-{activeDiffFile.deletions}</span>
              </span>
            </div>
            <div className="py-1 font-mono text-[11.5px] leading-[1.55]">
              {activeDiffFile.diff.split('\n').map((line, i) => {
                const isAdd = line.startsWith('+') && !line.startsWith('+++');
                const isDel = line.startsWith('-') && !line.startsWith('---');
                const isHunk = line.startsWith('@@');
                return (
                  <div
                    key={i}
                    className={clsx(
                      'flex px-2 whitespace-pre',
                      isAdd && 'bg-[var(--diff-add-bg)] text-[var(--diff-add-text)]',
                      isDel && 'bg-[var(--diff-del-bg)] text-[var(--diff-del-text)]',
                      isHunk && 'bg-[var(--diff-hunk-bg)] text-[var(--diff-hunk-text)] font-medium',
                      !isAdd && !isDel && !isHunk && 'text-[var(--text-secondary)]'
                    )}
                  >
                    <span className="w-8 shrink-0 select-none pr-2 text-right text-[10px] opacity-45">
                      {i + 1}
                    </span>
                    <span>{line || ' '}</span>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
