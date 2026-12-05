import React, { useState } from 'react';
import {
  Box,
  KeyRound,
  Lock,
  Moon,
  Plus,
  RefreshCw,
  Settings,
  Sparkles,
  Sun,
  Terminal,
  Trash2,
} from 'lucide-react';
import { useApp } from '../../state/AppContext';
import { Badge, Button, CopyButton, formatRelativeTime } from '../ui/Primitives';

export const SettingsView: React.FC = () => {
  const {
    theme,
    toggleTheme,
    authToken,
    saveAuthToken,
    backendMode,
    enableDemoMode,
    retryLiveConnection,
    projects,
    sandboxes,
    enrollmentTokens,
    createEnrollmentToken,
    revokeEnrollmentToken,
    revokeSandbox,
  } = useApp();

  const [label, setLabel] = useState('dev-sandbox-pool');
  const [tokenProjectId, setTokenProjectId] = useState<string>('');
  const [reusable, setReusable] = useState(true);
  const [latestToken, setLatestToken] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  const [tokenInput, setTokenInput] = useState(authToken);

  const serverUrl = window.location.origin;
  const serverHost = window.location.hostname || '127.0.0.1';
  const serverPort = window.location.port || '4100';
  const snippetToken = latestToken || '<ENROLLMENT_TOKEN>';

  const composeYaml = `args:
  registry:
    default: ghcr.io/lazarnerd/osbx-code
  tag:
    default: latest
  kits_registry:
    default: ghcr.io/lazarnerd/osbx-kits
  kits_tag:
    default: latest
  server_url:
    default: "${serverUrl}"
  server_host:
    default: "${serverHost}"
  server_port:
    default: "${serverPort}"
  enroll_token:
    default: "${snippetToken}"
  mcp_port:
    default: "7420"

secrets:
  anthropic:personal:
    ref: env://ANTHROPIC_API_KEY_PERSONAL
  anthropic:work:
    ref: env://ANTHROPIC_API_KEY_WORK
  gemini:
    ref: env://GEMINI_API_KEY

sandboxes:
  dev:
    image: ubuntu:24.04
    workspace: .
    kits:
      - "\${registry}/osbx-code-base:\${tag}"
      - source: "\${registry}/osbx-code-agent:\${tag}"
        args:
          server_url: "\${server_url}"
          server_host: "\${server_host}"
          server_port: "\${server_port}"
          enroll_token: "\${enroll_token}"
          mcp_port: "\${mcp_port}"
      - "\${kits_registry}/claude:\${kits_tag}"
      - "\${kits_registry}/agy:\${kits_tag}"
      - "\${kits_registry}/gortex:\${kits_tag}"
    secrets:
      - anthropic:personal
      - anthropic:work
      - gemini`;

  const kitArgSnippet = `osbx compose \\
  --arg server_url=${serverUrl} \\
  --arg server_host=${serverHost} \\
  --arg server_port=${serverPort} \\
  --arg enroll_token=${snippetToken} \\
  up -d`;

  const handleGenerate = async (e: React.FormEvent) => {
    e.preventDefault();
    setCreating(true);
    const created = await createEnrollmentToken({
      label: label.trim() || 'sandbox-token',
      project_id: tokenProjectId || null,
      reusable,
    });
    if (created?.token) {
      setLatestToken(created.token);
    }
    setCreating(false);
  };

  return (
    <div className="flex flex-1 min-w-0 flex-col bg-[var(--bg-canvas)] overflow-hidden">
      {/* Header */}
      <header className="flex items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-2.5">
        <div className="flex items-center gap-2.5">
          <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-[var(--bg-elevated)] border border-[var(--border-subtle)] text-[var(--text-secondary)]">
            <Settings className="h-4 w-4" />
          </div>
          <div>
            <h1 className="text-[14px] font-semibold text-[var(--text-primary)]">
              Settings & Sandbox Pairing
            </h1>
            <p className="text-[11.5px] text-[var(--text-muted)]">
              Mint outbound enrollment tokens, copy <code className="font-mono">osbx-compose.yml</code> snippets, revoke sandboxes, and configure UI auth.
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          {backendMode === 'demo' ? (
            <Button size="xs" variant="secondary" onClick={() => void retryLiveConnection()}>
              <RefreshCw className="h-3.5 w-3.5" />
              Switch to Live Server
            </Button>
          ) : (
            <Button size="xs" variant="secondary" onClick={enableDemoMode}>
              <Sparkles className="h-3.5 w-3.5" />
              Load Demo Workspace
            </Button>
          )}
        </div>
      </header>

      <div className="flex-1 overflow-y-auto p-5">
        <div className="mx-auto max-w-4xl space-y-5">
          {/* 1. Enrollment Tokens */}
          <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-4">
            <div className="flex items-center gap-2">
              <KeyRound className="h-4 w-4 text-[var(--accent)]" />
              <div>
                <h2 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                  Sandbox Enrollment Tokens
                </h2>
                <p className="text-[12px] text-[var(--text-muted)]">
                  Exchanged once at <code className="font-mono">POST /api/v1/agents/enroll</code> for a unique per-sandbox bearer token persisted in <code className="font-mono">/home/agent/.osbx-code/credentials.json</code>.
                </p>
              </div>
            </div>

            <form
              onSubmit={handleGenerate}
              className="grid grid-cols-1 md:grid-cols-4 gap-2.5 items-end"
            >
              <div>
                <label className="block text-[11px] font-medium text-[var(--text-secondary)] mb-1">
                  Label
                </label>
                <input
                  type="text"
                  value={label}
                  onChange={(e) => setLabel(e.target.value)}
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
                />
              </div>
              <div>
                <label className="block text-[11px] font-medium text-[var(--text-secondary)] mb-1">
                  Auto-Bind Project (optional)
                </label>
                <select
                  value={tokenProjectId}
                  onChange={(e) => setTokenProjectId(e.target.value)}
                  className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
                >
                  <option value="">Any project</option>
                  {projects.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                </select>
              </div>
              <label className="inline-flex items-center gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-3 py-1.5 text-[12px] text-[var(--text-secondary)] cursor-pointer">
                <input
                  type="checkbox"
                  checked={reusable}
                  onChange={(e) => setReusable(e.target.checked)}
                  className="accent-[var(--accent)]"
                />
                Reusable token
              </label>
              <Button type="submit" variant="primary" disabled={creating}>
                <Plus className="h-3.5 w-3.5" />
                {creating ? 'Generating...' : 'Generate Token'}
              </Button>
            </form>

            {latestToken && (
              <div className="rounded-lg border border-[var(--emerald)]/45 bg-[var(--bg-code)] p-3 space-y-1">
                <div className="text-[11px] font-medium text-[var(--emerald)]">
                  New Enrollment Token (copy now — shown once & injected into snippets below)
                </div>
                <div className="flex items-center justify-between gap-2">
                  <code className="truncate font-mono text-[12px] text-[var(--text-primary)]">
                    {latestToken}
                  </code>
                  <CopyButton text={latestToken} label="Copy" />
                </div>
              </div>
            )}

            {/* Token list */}
            <div className="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
              {enrollmentTokens.length === 0 ? (
                <div className="p-3 text-[12px] text-[var(--text-muted)]">
                  No active enrollment tokens.
                </div>
              ) : (
                enrollmentTokens.map((tok) => (
                  <div
                    key={tok.id}
                    className="flex items-center justify-between gap-3 px-3.5 py-2.5"
                  >
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-[12.5px] font-medium text-[var(--text-primary)]">
                          {tok.label}
                        </span>
                        <Badge tone={tok.reusable ? 'accent' : 'neutral'}>
                          {tok.reusable ? 'reusable' : 'one-time'}
                        </Badge>
                        <span className="font-mono text-[11px] text-[var(--text-muted)]">
                          used {tok.used_count}x
                        </span>
                      </div>
                      <div className="font-mono text-[11px] text-[var(--text-muted)]">
                        {tok.token_prefix || tok.id} • created {formatRelativeTime(tok.created_at)}
                      </div>
                    </div>
                    <Button
                      size="xs"
                      variant="danger"
                      onClick={() => void revokeEnrollmentToken(tok.id)}
                    >
                      <Trash2 className="h-3 w-3" />
                      Revoke
                    </Button>
                  </div>
                ))
              )}
            </div>
          </section>

          {/* 2. Copyable Pairing Snippets */}
          <section className="grid grid-cols-1 lg:grid-cols-2 gap-4">
            <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] overflow-hidden flex flex-col">
              <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-3.5 py-2">
                <span className="inline-flex items-center gap-1.5 text-[12px] font-semibold text-[var(--text-primary)]">
                  <Terminal className="h-3.5 w-3.5 text-[var(--cyan)]" />
                  osbx-compose.yml Snippet
                </span>
                <CopyButton text={composeYaml} label="Copy YAML" />
              </div>
              <pre className="flex-1 overflow-x-auto bg-[var(--bg-code)] p-3 font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
                {composeYaml}
              </pre>
            </div>

            <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] overflow-hidden flex flex-col">
              <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-3.5 py-2">
                <span className="inline-flex items-center gap-1.5 text-[12px] font-semibold text-[var(--text-primary)]">
                  <Terminal className="h-3.5 w-3.5 text-[var(--emerald)]" />
                  osbx CLI Mixin Args
                </span>
                <CopyButton text={kitArgSnippet} label="Copy CLI" />
              </div>
              <pre className="flex-1 overflow-x-auto bg-[var(--bg-code)] p-3 font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
                {kitArgSnippet}
              </pre>
            </div>
          </section>

          {/* 3. Paired Sandboxes Inventory */}
          <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
            <div className="flex items-center gap-2">
              <Box className="h-4 w-4 text-[var(--emerald)]" />
              <h2 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                Paired Sandboxes ({sandboxes.length})
              </h2>
            </div>
            <div className="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
              {sandboxes.length === 0 ? (
                <div className="p-3 text-[12px] text-[var(--text-muted)]">
                  No enrolled sandboxes yet.
                </div>
              ) : (
                sandboxes.map((s) => (
                  <div
                    key={s.id}
                    className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5"
                  >
                    <div>
                      <div className="flex items-center gap-2">
                        <span className="font-mono text-[12.5px] font-semibold text-[var(--text-primary)]">
                          {s.name}
                        </span>
                        <Badge tone={s.status === 'online' ? 'emerald' : 'neutral'}>
                          {s.status}
                        </Badge>
                        {s.gortex?.available && (
                          <Badge tone="cyan">gortex:{s.gortex.hook_mode}</Badge>
                        )}
                      </div>
                      <div className="font-mono text-[11px] text-[var(--text-muted)]">
                        {s.workspace_path} • last seen {formatRelativeTime(s.last_seen_at)}
                      </div>
                    </div>
                    <Button
                      size="xs"
                      variant="danger"
                      onClick={() => void revokeSandbox(s.id)}
                    >
                      <Trash2 className="h-3 w-3" />
                      Revoke
                    </Button>
                  </div>
                ))
              )}
            </div>
          </section>

          {/* 4. Auth Token & Appearance */}
          <section className="grid grid-cols-1 md:grid-cols-2 gap-4">
            <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
              <div className="flex items-center gap-2">
                <Lock className="h-4 w-4 text-[var(--amber)]" />
                <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                  Web UI Auth Token
                </h2>
              </div>
              <p className="text-[12px] text-[var(--text-muted)]">
                Optional in loopback local-first mode. Required when <code className="font-mono">OSBX_CODE_AUTH_MODE=token</code> for LAN/remote access.
              </p>
              <div className="flex items-center gap-2">
                <input
                  type="password"
                  value={tokenInput}
                  onChange={(e) => setTokenInput(e.target.value)}
                  placeholder="Bearer token (stored locally in browser)"
                  className="flex-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
                />
                <Button
                  size="sm"
                  variant="primary"
                  onClick={() => saveAuthToken(tokenInput)}
                >
                  Save
                </Button>
              </div>
            </div>

            <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col justify-between gap-3">
              <div className="space-y-1">
                <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                  Appearance & Theme
                </h2>
                <p className="text-[12px] text-[var(--text-muted)]">
                  Dark-first IDE palette with a crisp light mode toggle synchronized with xterm.js and React Flow.
                </p>
              </div>
              <div className="flex items-center justify-between">
                <span className="text-[12.5px] font-medium text-[var(--text-secondary)]">
                  Current theme: <strong className="capitalize text-[var(--text-primary)]">{theme}</strong>
                </span>
                <Button size="sm" variant="secondary" onClick={toggleTheme}>
                  {theme === 'dark' ? (
                    <>
                      <Sun className="h-3.5 w-3.5 text-[var(--amber)]" />
                      Switch to Light
                    </>
                  ) : (
                    <>
                      <Moon className="h-3.5 w-3.5 text-[var(--accent)]" />
                      Switch to Dark
                    </>
                  )}
                </Button>
              </div>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
};
