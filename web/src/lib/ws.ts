import type { BrowserClientMessage, BrowserServerEvent } from '../types/api';
import { getStoredAuthToken } from './api';
import {
  normalizeBrainIndexJob,
  normalizeGortexStatus,
  normalizeSandbox,
  normalizeThread,
  normalizeTurn,
  normalizeTurnEvent,
} from './normalize';

export type WsConnectionState = 'connecting' | 'open' | 'closed';

type EventListener = (event: BrowserServerEvent) => void;
type StateListener = (state: WsConnectionState) => void;

function encodeBase64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary);
}

function decodeBase64(b64: string): string {
  try {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new TextDecoder().decode(bytes);
  } catch {
    return b64;
  }
}

// Convert UI BrowserClientMessage into osbx-code-proto BrowserCommand JSON
function serializeCommand(msg: BrowserClientMessage): Record<string, unknown>[] {
  switch (msg.type) {
    case 'Subscribe':
      return msg.channels.flatMap<Record<string, unknown>>((ch) => {
        if (ch.startsWith('thread:')) {
          return [{ type: 'subscribe_thread', thread_id: ch.slice('thread:'.length) }];
        }
        if (ch.startsWith('brain:')) {
          return [{ type: 'subscribe_brain', brain_id: ch.slice('brain:'.length) }];
        }
        if (ch.startsWith('sandbox:')) {
          return [{ type: 'subscribe_sandbox', sandbox_id: ch.slice('sandbox:'.length) }];
        }
        return [];
      });
    case 'Unsubscribe':
      return msg.channels.flatMap<Record<string, unknown>>((ch) => {
        if (ch.startsWith('thread:')) {
          return [{ type: 'unsubscribe_thread', thread_id: ch.slice('thread:'.length) }];
        }
        return [];
      });
    case 'PtyOpen':
      return [
        {
          type: 'pty_open',
          sandbox_id: msg.sandbox_id,
          thread_id: msg.thread_id,
          pty_id: msg.pty_id,
          cols: msg.cols,
          rows: msg.rows,
          cwd: msg.cwd,
        },
      ];
    case 'PtyResize':
      return [
        {
          type: 'pty_resize',
          pty_id: msg.pty_id,
          cols: msg.cols,
          rows: msg.rows,
        },
      ];
    case 'PtyData':
      return [
        {
          type: 'pty_input',
          pty_id: msg.pty_id,
          data_base64: encodeBase64(msg.data),
        },
      ];
    case 'PtyClose':
      return [{ type: 'pty_close', pty_id: msg.pty_id }];
  }
}

// Normalize both osbx-code-proto snake_case BrowserEvent and PascalCase variants
function normalizeServerEvent(raw: Record<string, unknown>): BrowserServerEvent | null {
  const t = String(raw.type ?? '');

  if (t === 'turn_event' || t === 'TurnEvent') {
    const normalized = normalizeTurnEvent(raw.event ?? {}, {
      thread_id: typeof raw.thread_id === 'string' ? raw.thread_id : undefined,
      turn_id: typeof raw.turn_id === 'string' ? raw.turn_id : undefined,
      seq: typeof raw.seq === 'number' ? raw.seq : undefined,
    });
    return {
      type: 'TurnEvent',
      thread_id: normalized.thread_id,
      event: normalized,
    };
  }

  if (t === 'thread_updated' || t === 'ThreadUpdated') {
    return {
      type: 'ThreadUpdated',
      thread: normalizeThread(raw.thread),
    };
  }

  if (t === 'turn_updated' || t === 'TurnUpdated') {
    return {
      type: 'TurnUpdated',
      turn: normalizeTurn(raw.turn, []),
    };
  }

  if (t === 'sandbox_updated' || t === 'SandboxUpdated') {
    return {
      type: 'SandboxUpdated',
      sandbox: normalizeSandbox(raw.sandbox),
    };
  }

  if (t === 'sandbox_status_changed' || t === 'SandboxStatusChanged') {
    const rawStatus = String(raw.status ?? 'offline');
    const status: 'online' | 'offline' | 'connecting' =
      rawStatus === 'online'
        ? 'online'
        : rawStatus === 'connecting'
        ? 'connecting'
        : 'offline';
    return {
      type: 'SandboxStatusChanged',
      sandbox_id: String(raw.sandbox_id ?? ''),
      status,
      last_seen_at: typeof raw.last_seen_at === 'string' ? raw.last_seen_at : null,
    };
  }

  if (t === 'gortex_status_updated' || t === 'GortexStatusUpdated') {
    return {
      type: 'GortexStatusUpdated',
      sandbox_id: String(raw.sandbox_id ?? ''),
      status: normalizeGortexStatus(raw.status),
    };
  }

  if (t === 'index_job_updated' || t === 'BrainIndexProgress') {
    return {
      type: 'BrainIndexProgress',
      job: normalizeBrainIndexJob(raw.job ?? raw.status ?? {}),
    };
  }

  if (t === 'pty_output' || t === 'PtyData') {
    const data =
      typeof raw.data_base64 === 'string'
        ? decodeBase64(raw.data_base64)
        : String(raw.data ?? '');
    return { type: 'PtyData', pty_id: String(raw.pty_id ?? ''), data };
  }

  if (t === 'pty_closed' || t === 'PtyExit') {
    return {
      type: 'PtyExit',
      pty_id: String(raw.pty_id ?? ''),
      code:
        typeof raw.exit_code === 'number'
          ? raw.exit_code
          : typeof raw.code === 'number'
          ? raw.code
          : undefined,
    };
  }

  if (t === 'error' || t === 'Error') {
    return { type: 'Error', message: String(raw.message ?? 'WebSocket error') };
  }

  return null;
}

class RealtimeClient {
  private ws: WebSocket | null = null;
  private state: WsConnectionState = 'closed';
  private listeners = new Set<EventListener>();
  private stateListeners = new Set<StateListener>();
  private subscribedChannels = new Set<string>();
  private reconnectTimer: number | null = null;
  private reconnectAttempt = 0;
  private manualClose = false;

  getState(): WsConnectionState {
    return this.state;
  }

  connect(): void {
    if (
      this.ws &&
      (this.ws.readyState === WebSocket.OPEN || this.ws.readyState === WebSocket.CONNECTING)
    ) {
      return;
    }
    this.manualClose = false;
    this.setState('connecting');

    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const token = getStoredAuthToken();
    const qs = token ? `?token=${encodeURIComponent(token)}` : '';
    const url = `${proto}//${window.location.host}/api/v1/events/ws${qs}`;

    try {
      const ws = new WebSocket(url);
      ws.binaryType = 'arraybuffer';
      this.ws = ws;

      ws.onopen = () => {
        this.reconnectAttempt = 0;
        this.setState('open');
        if (this.subscribedChannels.size > 0) {
          this.send({
            type: 'Subscribe',
            channels: Array.from(this.subscribedChannels),
          });
        }
      };

      ws.onmessage = (ev) => {
        if (typeof ev.data === 'string') {
          try {
            const parsed = JSON.parse(ev.data) as Record<string, unknown>;
            const event = normalizeServerEvent(parsed);
            if (event) this.emit(event);
          } catch {
            // ignore malformed JSON
          }
        } else if (ev.data instanceof ArrayBuffer) {
          // 18-byte osbx-code-proto binary PTY frame: [1 byte version][1 byte kind][16 bytes UUID][payload]
          const bytes = new Uint8Array(ev.data);
          if (bytes.byteLength >= 18) {
            const hex = Array.from(bytes.slice(2, 18))
              .map((b) => b.toString(16).padStart(2, '0'))
              .join('');
            const ptyId = `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
            const data = new TextDecoder().decode(bytes.slice(18));
            this.emit({ type: 'PtyData', pty_id: ptyId, data });
          }
        }
      };

      ws.onerror = () => {
        // onclose will follow
      };

      ws.onclose = () => {
        this.ws = null;
        this.setState('closed');
        if (!this.manualClose) {
          this.scheduleReconnect();
        }
      };
    } catch {
      this.setState('closed');
      this.scheduleReconnect();
    }
  }

  disconnect(): void {
    this.manualClose = true;
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      this.ws.close();
      this.ws = null;
    }
    this.setState('closed');
  }

  subscribe(channels: string[]): void {
    const added: string[] = [];
    for (const ch of channels) {
      if (!this.subscribedChannels.has(ch)) {
        this.subscribedChannels.add(ch);
        added.push(ch);
      }
    }
    if (added.length > 0 && this.state === 'open') {
      this.send({ type: 'Subscribe', channels: added });
    }
  }

  unsubscribe(channels: string[]): void {
    const removed: string[] = [];
    for (const ch of channels) {
      if (this.subscribedChannels.delete(ch)) {
        removed.push(ch);
      }
    }
    if (removed.length > 0 && this.state === 'open') {
      this.send({ type: 'Unsubscribe', channels: removed });
    }
  }

  send(msg: BrowserClientMessage): boolean {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
      return false;
    }
    const frames = serializeCommand(msg);
    for (const frame of frames) {
      this.ws.send(JSON.stringify(frame));
    }
    return true;
  }

  onEvent(listener: EventListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  onState(listener: StateListener): () => void {
    this.stateListeners.add(listener);
    listener(this.state);
    return () => this.stateListeners.delete(listener);
  }

  private emit(event: BrowserServerEvent): void {
    for (const listener of this.listeners) {
      listener(event);
    }
  }

  private setState(next: WsConnectionState): void {
    if (this.state === next) return;
    this.state = next;
    for (const listener of this.stateListeners) {
      listener(next);
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer !== null) return;
    const delay = Math.min(1000 * Math.pow(1.6, this.reconnectAttempt), 15000);
    this.reconnectAttempt += 1;
    this.reconnectTimer = window.setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }
}

export const realtimeClient = new RealtimeClient();
