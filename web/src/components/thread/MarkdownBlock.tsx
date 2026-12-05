import React from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { CopyButton } from '../ui/Primitives';

export const MarkdownBlock: React.FC<{ content: string }> = ({ content }) => {
  return (
    <div className="md-prose break-words">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          pre({ children }) {
            let codeText = '';
            let lang = '';
            if (React.isValidElement<{ children?: React.ReactNode; className?: string }>(children)) {
              const cls = children.props.className ?? '';
              const match = /language-([\w-]+)/.exec(cls);
              if (match) lang = match[1];
              codeText = String(children.props.children ?? '').replace(/\n$/, '');
            }
            return (
              <div className="my-2.5 overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
                <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-3 py-1 text-[11px] text-[var(--text-muted)]">
                  <span className="font-mono uppercase tracking-wide">{lang || 'code'}</span>
                  <CopyButton text={codeText} label="Copy" />
                </div>
                <pre className="overflow-x-auto p-3 font-mono text-[12px] leading-relaxed text-[var(--text-primary)]">
                  {children}
                </pre>
              </div>
            );
          },
        }}
      >
        {content}
      </ReactMarkdown>
    </div>
  );
};
