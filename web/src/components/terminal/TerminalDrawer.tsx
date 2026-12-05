import React, { useEffect, useRef, useState } from 'react';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal as XTerm } from '@xterm/xterm';
import { Folder, Maximize2, Minimize2, RotateCw, Terminal as TerminalIcon, X } from 'lucide-react';
import { realtimeClient } from '../../lib/ws';
import { useApp } from '../../state/AppContext';
import { Badge } from '../ui/Primitives';

export const TerminalDrawer: React.FC = () => {
  const {
    terminalOpen,
    setTerminalOpen,
    activeThread,
    activeSandbox,
    backendMode,
    theme,
  } = useApp();

  const [height, setHeight] = useState(250);
  const [expanded, setExpanded] = useState(false);
  const [sessionNonce, setSessionNonce] = useState(0);

  const containerRef = useRef<HTMLDivElement | null>(null);
  const xtermRef = useRef<XTerm | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const ptyIdRef = useRef<string>('');
  const draggingRef = useRef(false);

  const cwd = activeThread?.worktree_path || activeSandbox?.workspace_path || '/workspace';
  const sandboxId = activeSandbox?.id;

  // Resizable top drag handle
  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (!draggingRef.current) return;
      const next = Math.min(Math.max(window.innerHeight - e.clientY, 140), window.innerHeight * 0.72);
      setHeight(next);
      fitRef.current?.fit();
    };
    const onUp = () => {
      draggingRef.current = false;
    };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, []);

  // Mount / wire xterm.js to PtyOpen / PtyResize / PtyData / PtyClose
  useEffect(() => {
    if (!terminalOpen || !containerRef.current) return;

    const ptyId =
      typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? crypto.randomUUID()
        : '00000000-0000-4000-8000-000000000000';
    ptyIdRef.current = ptyId;

    const term = new XTerm({
      cursorBlink: true,
      fontFamily: '"JetBrains Mono", "Fira Code", ui-monospace, monospace',
      fontSize: 12.5,
      lineHeight: 1.35,
      theme:
        theme === 'dark'
          ? {
              background: '#0c0f16',
              foreground: '#e5ecf6',
              cursor: '#60a5fa',
              selectionBackground: 'rgba(96, 165, 250, 0.28)',
              black: '#1e2433',
              red: '#fb7185',
              green: '#34d399',
              yellow: '#fbbf24',
              blue: '#60a5fa',
              magenta: '#a78bfa',
              cyan: '#22d3ee',
              white: '#e5ecf6',
            }
          : {
              background: '#f8fafc',
              foreground: '#0f172a',
              cursor: '#2563eb',
              selectionBackground: 'rgba(37, 99, 235, 0.2)',
              black: '#1e293b',
              red: '#e11d48',
              green: '#059669',
              yellow: '#d97706',
              blue: '#2563eb',
              magenta: '#7c3aed',
              cyan: '#0891b2',
              white: '#f8fafc',
            },
    });

    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(containerRef.current);
    fit.fit();

    xtermRef.current = term;
    fitRef.current = fit;

    const isDemo = backendMode !== 'live' || !sandboxId;
    let demoLineBuf = '';

    if (isDemo) {
      term.writeln(
        `\x1b[36mosbx-code PTY\x1b[0m — ${activeSandbox?.name ?? 'sandbox'} (${cwd})`
      );
      term.writeln(
        `\x1b[90mDemo terminal mode (connect osbx-code-server for live portable-pty over WS).\x1b[0m`
      );
      term.write(`\r\n\x1b[32magent@${activeSandbox?.name ?? 'sbx-dev-1'}\x1b[0m:\x1b[34m${cwd}\x1b[0m$ `);
    } else {
      realtimeClient.send({
        type: 'PtyOpen',
        pty_id: ptyId,
        sandbox_id: sandboxId,
        thread_id: activeThread?.id,
        cwd,
        cols: term.cols,
        rows: term.rows,
      });
    }

    const inputDisposable = term.onData((data) => {
      if (isDemo) {
        if (data === '\r') {
          term.write('\r\n');
          const cmd = demoLineBuf.trim();
          demoLineBuf = '';
          if (cmd === 'pwd') {
            term.writeln(cwd);
          } else if (cmd === 'git status') {
            term.writeln('On branch feat/ws-tunnel-reconnect');
            term.writeln('  \x1b[33mmodified:\x1b[0m   crates/osbx-code-agent/src/tunnel.rs');
            term.writeln('  \x1b[32mnew file:\x1b[0m   crates/osbx-code-agent/src/replay.rs');
          } else if (cmd === 'gortex daemon status') {
            term.writeln('gortexd v0.7.2 running on 127.0.0.1:7411 (hook_mode=enrich, 1846 symbols)');
          } else if (cmd === 'clear') {
            term.clear();
          } else if (cmd) {
            term.writeln(`\x1b[90m[demo pty] executed: ${cmd}\x1b[0m`);
          }
          term.write(`\x1b[32magent@${activeSandbox?.name ?? 'sbx-dev-1'}\x1b[0m:\x1b[34m${cwd}\x1b[0m$ `);
        } else if (data === '\u007F') {
          if (demoLineBuf.length > 0) {
            demoLineBuf = demoLineBuf.slice(0, -1);
            term.write('\b \b');
          }
        } else {
          demoLineBuf += data;
          term.write(data);
        }
      } else {
        realtimeClient.send({ type: 'PtyData', pty_id: ptyId, data });
      }
    });

    const resizeDisposable = term.onResize(({ cols, rows }) => {
      if (!isDemo) {
        realtimeClient.send({ type: 'PtyResize', pty_id: ptyId, cols, rows });
      }
    });

    const unsubWs = realtimeClient.onEvent((ev) => {
      if (ev.type === 'PtyData' && ev.pty_id === ptyId) {
        term.write(ev.data);
      } else if (ev.type === 'PtyExit' && ev.pty_id === ptyId) {
        term.writeln(`\r\n\x1b[33m[PTY exited with code ${ev.code ?? 0}]\x1b[0m`);
      }
    });

    const observer = new ResizeObserver(() => {
      fit.fit();
    });
    observer.observe(containerRef.current);

    return () => {
      observer.disconnect();
      unsubWs();
      inputDisposable.dispose();
      resizeDisposable.dispose();
      if (!isDemo) {
        realtimeClient.send({ type: 'PtyClose', pty_id: ptyId });
      }
      term.dispose();
      xtermRef.current = null;
      fitRef.current = null;
    };
  }, [terminalOpen, sandboxId, activeThread?.id, cwd, backendMode, theme, sessionNonce, activeSandbox?.name]);

  if (!terminalOpen) return null;

  return (
    <div
      style={{ height: expanded ? '58vh' : `${height}px` }}
      className="flex shrink-0 flex-col border-t border-[var(--border-strong)] bg-[var(--bg-code)]"
    >
      {/* Drag resize handle */}
      <div
        onMouseDown={() => {
          draggingRef.current = true;
        }}
        className="h-1 w-full cursor-row-resize hover:bg-[var(--accent)]/60 transition"
      />

      {/* Drawer Header */}
      <div className="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-1">
        <div className="flex items-center gap-2 min-w-0">
          <TerminalIcon className="h-3.5 w-3.5 text-[var(--emerald)] shrink-0" />
          <span className="text-[12px] font-medium text-[var(--text-primary)]">
            Sandbox Terminal
          </span>
          {activeSandbox && <Badge tone="neutral">{activeSandbox.name}</Badge>}
          <span className="inline-flex items-center gap-1 truncate font-mono text-[11px] text-[var(--text-muted)]">
            <Folder className="h-3 w-3 shrink-0" />
            <span className="truncate">{cwd}</span>
          </span>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setSessionNonce((n) => n + 1)}
            className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
            title="Restart PTY session"
          >
            <RotateCw className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => setExpanded((e) => !e)}
            className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
            title={expanded ? 'Restore height' : 'Expand terminal'}
          >
            {expanded ? (
              <Minimize2 className="h-3.5 w-3.5" />
            ) : (
              <Maximize2 className="h-3.5 w-3.5" />
            )}
          </button>
          <button
            type="button"
            onClick={() => setTerminalOpen(false)}
            className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
            title="Close Terminal (⌘J)"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* xterm Mount */}
      <div ref={containerRef} className="flex-1 min-h-0 overflow-hidden" />
    </div>
  );
};
