import React, { useState } from 'react';
import clsx from 'clsx';
import { Check, Copy, X } from 'lucide-react';

export type BadgeTone = 'neutral' | 'accent' | 'emerald' | 'amber' | 'rose' | 'violet' | 'cyan';

const toneClasses: Record<BadgeTone, string> = {
  neutral:
    'bg-[var(--bg-elevated)] text-[var(--text-secondary)] border-[var(--border-subtle)]',
  accent:
    'bg-[var(--accent-muted)] text-[var(--accent)] border-[var(--accent-border)]',
  emerald:
    'bg-[var(--emerald-muted)] text-[var(--emerald)] border-transparent',
  amber:
    'bg-[var(--amber-muted)] text-[var(--amber)] border-transparent',
  rose:
    'bg-[var(--rose-muted)] text-[var(--rose)] border-transparent',
  violet:
    'bg-[var(--violet-muted)] text-[var(--violet)] border-transparent',
  cyan:
    'bg-[var(--cyan-muted)] text-[var(--cyan)] border-transparent',
};

export const Badge: React.FC<{
  children: React.ReactNode;
  tone?: BadgeTone;
  className?: string;
  title?: string;
  onClick?: () => void;
}> = ({ children, tone = 'neutral', className, title, onClick }) => {
  const Tag = onClick ? 'button' : 'span';
  return (
    <Tag
      type={onClick ? 'button' : undefined}
      title={title}
      onClick={onClick}
      className={clsx(
        'inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[11px] font-medium leading-tight whitespace-nowrap',
        toneClasses[tone],
        onClick && 'cursor-pointer hover:brightness-110 transition',
        className
      )}
    >
      {children}
    </Tag>
  );
};

export const Button: React.FC<
  React.ButtonHTMLAttributes<HTMLButtonElement> & {
    variant?: 'primary' | 'secondary' | 'ghost' | 'danger';
    size?: 'xs' | 'sm' | 'md';
  }
> = ({ variant = 'secondary', size = 'sm', className, children, ...props }) => {
  return (
    <button
      {...props}
      className={clsx(
        'inline-flex items-center justify-center gap-1.5 rounded-md font-medium transition cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed',
        size === 'xs' && 'px-2 py-1 text-[11px]',
        size === 'sm' && 'px-2.5 py-1.5 text-[12px]',
        size === 'md' && 'px-3.5 py-2 text-[13px]',
        variant === 'primary' &&
          'bg-[var(--accent)] text-white hover:bg-[var(--accent-hover)] shadow-xs',
        variant === 'secondary' &&
          'bg-[var(--bg-elevated)] text-[var(--text-primary)] border border-[var(--border-subtle)] hover:bg-[var(--bg-hover)] hover:border-[var(--border-strong)]',
        variant === 'ghost' &&
          'text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)]',
        variant === 'danger' &&
          'bg-[var(--rose-muted)] text-[var(--rose)] border border-transparent hover:bg-[var(--rose)] hover:text-white',
        className
      )}
    >
      {children}
    </button>
  );
};

export const CopyButton: React.FC<{
  text: string;
  label?: string;
  className?: string;
}> = ({ text, label, className }) => {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // ignore clipboard errors
    }
  };

  return (
    <button
      type="button"
      onClick={handleCopy}
      className={clsx(
        'inline-flex items-center gap-1 rounded px-1.5 py-1 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-hover)] transition cursor-pointer',
        className
      )}
      title="Copy to clipboard"
    >
      {copied ? <Check className="w-3.5 h-3.5 text-[var(--emerald)]" /> : <Copy className="w-3.5 h-3.5" />}
      {label && <span>{copied ? 'Copied' : label}</span>}
    </button>
  );
};

export const Modal: React.FC<{
  open: boolean;
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: React.ReactNode;
  maxWidthClass?: string;
}> = ({ open, title, subtitle, onClose, children, maxWidthClass = 'max-w-lg' }) => {
  if (!open) return null;
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-[2px] p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className={clsx(
          'w-full rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] shadow-[var(--shadow-lg)] overflow-hidden',
          maxWidthClass
        )}
      >
        <div className="flex items-start justify-between gap-3 border-b border-[var(--border-subtle)] px-4 py-3">
          <div>
            <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">{title}</h3>
            {subtitle && (
              <p className="text-[12px] text-[var(--text-muted)] mt-0.5">{subtitle}</p>
            )}
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
        <div className="p-4">{children}</div>
      </div>
    </div>
  );
};

export function formatRelativeTime(iso?: string | null): string {
  if (!iso) return '—';
  const diff = Date.now() - new Date(iso).getTime();
  if (Number.isNaN(diff)) return '—';
  const secs = Math.max(0, Math.floor(diff / 1000));
  if (secs < 60) return 'just now';
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  return `${days}d ago`;
}
