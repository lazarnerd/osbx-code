import React, { useState } from 'react';
import { KeyRound, RefreshCw, Sparkles, Terminal, WifiOff } from 'lucide-react';
import { useApp } from '../../state/AppContext';
import { Badge, Button, CopyButton } from '../ui/Primitives';

export const StatusBanner: React.FC = () => {
  const { backendMode, backendError, enableDemoMode, retryLiveConnection } = useApp();

  if (backendMode === 'live') return null;

  if (backendMode === 'demo') {
    return (
      <div className="flex items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--violet-muted)] px-4 py-1.5 text-[12px]">
        <div className="flex items-center gap-2 text-[var(--text-primary)]">
          <Sparkles className="h-3.5 w-3.5 text-[var(--violet)] shrink-0" />
          <span>
            <strong>Demo Workspace</strong> — exploring interactive sample sandboxes, Gortex intel, and Brain graph.
          </span>
        </div>
        <Button size="xs" variant="secondary" onClick={() => void retryLiveConnection()}>
          <RefreshCw className="h-3 w-3" />
          Connect Live Server
        </Button>
      </div>
    );
  }

  return (
    <div className="flex items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--amber-muted)] px-4 py-1.5 text-[12px]">
      <div className="flex items-center gap-2 min-w-0 text-[var(--text-primary)]">
        <WifiOff className="h-3.5 w-3.5 text-[var(--amber)] shrink-0" />
        <span className="truncate">
          {backendMode === 'connecting'
            ? 'Connecting to osbx-code-server...'
            : backendError || 'Backend offline (expected on http://127.0.0.1:4100)'}
        </span>
      </div>
      <div className="flex items-center gap-1.5 shrink-0">
        <Button size="xs" variant="secondary" onClick={() => void retryLiveConnection()}>
          <RefreshCw className="h-3 w-3" />
          Retry
        </Button>
        <Button size="xs" variant="primary" onClick={enableDemoMode}>
          <Sparkles className="h-3 w-3" />
          Explore Demo Workspace
        </Button>
      </div>
    </div>
  );
};

export const OnboardingEmptyState: React.FC = () => {
  const { backendMode, createEnrollmentToken, enableDemoMode, setActiveView } = useApp();
  const [generatedToken, setGeneratedToken] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);

  const serverUrl = window.location.origin;
  const serverHost = window.location.hostname || '127.0.0.1';
  const serverPort = window.location.port || '4100';

  const tokenPlaceholder = generatedToken ?? '<PASTE_ENROLL_TOKEN>';

  const composeSnippet = `# osbx-compose.yml — pair an osbx sandbox with osbx-code
sandboxes:
  dev:
    image: ubuntu:24.04
    workspace: .
    kits:
      - ghcr.io/lazarnerd/osbx-code/osbx-code-base:latest
      - source: ghcr.io/lazarnerd/osbx-code/osbx-code-agent:latest
        args:
          server_url: "${serverUrl}"
          server_host: "${serverHost}"
          server_port: "${serverPort}"
          enroll_token: "${tokenPlaceholder}"
      - ghcr.io/lazarnerd/osbx-kits/claude:latest
      - ghcr.io/lazarnerd/osbx-kits/agy:latest
      - ghcr.io/lazarnerd/osbx-kits/gortex:latest

# Then launch your microVM sandbox:
osbx compose --arg enroll_token=${tokenPlaceholder} up -d`;

  const handleGenerate = async () => {
    setCreating(true);
    const tok = await createEnrollmentToken({
      label: 'quick-start-sandbox',
      reusable: true,
    });
    if (tok?.token) {
      setGeneratedToken(tok.token);
    }
    setCreating(false);
  };

  return (
    <div className="flex flex-1 items-center justify-center overflow-y-auto p-6">
      <div className="w-full max-w-2xl space-y-5">
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <Badge tone="accent">osbx-code</Badge>
            <Badge tone={backendMode === 'live' ? 'emerald' : 'amber'}>
              {backendMode === 'live' ? 'Server Connected' : 'Waiting for Server'}
            </Badge>
          </div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)]">
            Pair your first <span className="font-mono text-[var(--accent)]">osbx</span> sandbox
          </h1>
          <p className="text-[13px] text-[var(--text-secondary)] leading-relaxed">
            Sandboxes connect <strong>outbound</strong> over the guest egress proxy (<code className="font-mono">127.0.0.1:3128</code>) — zero inbound port forwarding required. Generate an enrollment token below and boot your sandbox with <code className="font-mono">osbx compose up</code>.
          </p>
        </div>

        {/* Step 1: Token */}
        <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <KeyRound className="h-4 w-4 text-[var(--accent)]" />
              <h2 className="text-[13px] font-semibold text-[var(--text-primary)]">
                1. Generate Sandbox Enrollment Token
              </h2>
            </div>
            <Button
              size="sm"
              variant="primary"
              disabled={creating || backendMode === 'offline'}
              onClick={handleGenerate}
            >
              {creating ? 'Generating...' : generatedToken ? 'Regenerate Token' : 'Generate Token'}
            </Button>
          </div>
          {generatedToken ? (
            <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--emerald)]/40 bg-[var(--bg-code)] px-3 py-2">
              <code className="truncate font-mono text-[12px] text-[var(--emerald)]">
                {generatedToken}
              </code>
              <CopyButton text={generatedToken} label="Copy token" />
            </div>
          ) : (
            <p className="text-[12px] text-[var(--text-muted)]">
              {backendMode === 'offline'
                ? 'Start osbx-code-server (docker compose up) to mint live tokens, or launch Demo Workspace to explore the full UI immediately.'
                : 'Reusable tokens let any sandbox built with the osbx-code-agent mixin auto-enroll on boot.'}
            </p>
          )}
        </div>

        {/* Step 2: Compose snippet */}
        <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] overflow-hidden">
          <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-4 py-2.5">
            <div className="flex items-center gap-2">
              <Terminal className="h-4 w-4 text-[var(--cyan)]" />
              <span className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                2. Boot Sandbox via <code className="font-mono">osbx compose up</code>
              </span>
            </div>
            <CopyButton text={composeSnippet} label="Copy snippet" />
          </div>
          <pre className="overflow-x-auto bg-[var(--bg-code)] p-4 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
            {composeSnippet}
          </pre>
        </div>

        {/* Quick Actions */}
        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <div className="flex items-center gap-2">
            <Button variant="primary" onClick={enableDemoMode}>
              <Sparkles className="h-3.5 w-3.5" />
              Explore Interactive Demo Workspace
            </Button>
            <Button variant="secondary" onClick={() => setActiveView('settings')}>
              Manage Tokens & Auth
            </Button>
          </div>
          <span className="text-[11.5px] text-[var(--text-muted)]">
            Press <kbd className="font-mono">⌘K</kbd> anytime for quick actions
          </span>
        </div>
      </div>
    </div>
  );
};
