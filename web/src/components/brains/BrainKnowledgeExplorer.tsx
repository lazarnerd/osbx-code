import React, { useCallback, useEffect, useMemo, useState } from 'react';
import clsx from 'clsx';
import {
  BookOpen,
  CheckCircle2,
  Edit3,
  Flag,
  Lightbulb,
  Loader2,
  NotebookPen,
  Plus,
  Search,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { api } from '../../lib/api';
import { useApp } from '../../state/AppContext';
import type {
  BrainDocument,
  BrainDocumentKind,
  BrainGraphFlag,
  BrainSearchHit,
} from '../../types/api';
import { MarkdownBlock } from '../thread/MarkdownBlock';
import { Badge, Button, formatRelativeTime, Modal } from '../ui/Primitives';

const KIND_META: Record<
  BrainDocumentKind,
  { label: string; tone: 'accent' | 'violet' | 'emerald' | 'amber'; icon: React.ReactNode }
> = {
  notes: { label: 'Notes', tone: 'accent', icon: <NotebookPen className="h-3 w-3" /> },
  doc: { label: 'Doc', tone: 'emerald', icon: <BookOpen className="h-3 w-3" /> },
  skill: { label: 'Skill', tone: 'violet', icon: <Sparkles className="h-3 w-3" /> },
  memory: { label: 'Memory', tone: 'amber', icon: <Lightbulb className="h-3 w-3" /> },
};

export const BrainKnowledgeExplorer: React.FC<{ brainId: string }> = ({ brainId }) => {
  const {
    backendMode,
    demoDocuments,
    setDemoDocuments,
    demoFlags,
    setDemoFlags,
    pushToast,
  } = useApp();

  const [documents, setDocuments] = useState<BrainDocument[]>([]);
  const [flags, setFlags] = useState<BrainGraphFlag[]>([]);
  const [searchQuery, setSearchQuery] = useState('');
  const [searchHits, setSearchHits] = useState<BrainSearchHit[] | null>(null);
  const [kindFilter, setKindFilter] = useState<BrainDocumentKind | 'all' | 'flags'>('all');
  const [selectedDocId, setSelectedDocId] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const [editorOpen, setEditorOpen] = useState(false);
  const [editingDoc, setEditingDoc] = useState<BrainDocument | null>(null);
  const [docTitle, setDocTitle] = useState('');
  const [docKind, setDocKind] = useState<BrainDocumentKind>('memory');
  const [docRepo, setDocRepo] = useState('');
  const [docContent, setDocContent] = useState('');

  const loadDocs = useCallback(async () => {
    if (backendMode === 'demo') {
      const list = demoDocuments.filter((d) => d.brain_id === brainId || brainId === 'brain-osbx-eco');
      setDocuments(list);
      setFlags(demoFlags);
      setSelectedDocId((prev) => prev ?? list[0]?.id ?? null);
      return;
    }
    setLoading(true);
    try {
      const [docs, flgs] = await Promise.all([
        api.listBrainDocuments(brainId),
        api.listBrainGraphFlags(brainId),
      ]);
      setDocuments(docs);
      setFlags(flgs);
      setSelectedDocId((prev) => prev ?? docs[0]?.id ?? null);
    } catch {
      setDocuments([]);
    } finally {
      setLoading(false);
    }
  }, [backendMode, brainId, demoDocuments, demoFlags]);

  useEffect(() => {
    void loadDocs();
  }, [loadDocs]);

  const handleSearch = async (e: React.FormEvent) => {
    e.preventDefault();
    const q = searchQuery.trim();
    if (!q) {
      setSearchHits(null);
      return;
    }
    if (backendMode === 'demo') {
      const lower = q.toLowerCase();
      const hits: BrainSearchHit[] = documents
        .filter(
          (d) =>
            (kindFilter === 'all' || kindFilter === 'flags' || d.kind === kindFilter) &&
            (d.title.toLowerCase().includes(lower) || d.content.toLowerCase().includes(lower))
        )
        .map((doc, idx) => ({
          document: doc,
          rrf_score: Number((0.92 - idx * 0.11).toFixed(2)),
          lexical_rank: idx + 1,
          vector_rank: idx + 1,
          snippet: doc.content.slice(0, 140),
        }));
      setSearchHits(hits);
      if (hits[0]) setSelectedDocId(hits[0].document.id);
      return;
    }
    setLoading(true);
    try {
      const hits = await api.searchBrainKnowledge(
        brainId,
        q,
        kindFilter === 'flags' ? 'all' : kindFilter
      );
      setSearchHits(hits);
      if (hits[0]) setSelectedDocId(hits[0].document.id);
    } catch (err) {
      pushToast({
        title: 'Hybrid search failed',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    } finally {
      setLoading(false);
    }
  };

  const openCreateModal = () => {
    setEditingDoc(null);
    setDocTitle('');
    setDocKind('memory');
    setDocRepo('');
    setDocContent('');
    setEditorOpen(true);
  };

  const openEditModal = (doc: BrainDocument) => {
    setEditingDoc(doc);
    setDocTitle(doc.title);
    setDocKind(doc.kind);
    setDocRepo(doc.repo_slug ?? '');
    setDocContent(doc.content);
    setEditorOpen(true);
  };

  const handleSaveDoc = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!docTitle.trim() || !docContent.trim()) return;
    if (backendMode === 'demo') {
      if (editingDoc) {
        const updated: BrainDocument = {
          ...editingDoc,
          title: docTitle.trim(),
          kind: docKind,
          repo_slug: docRepo.trim() || null,
          content: docContent,
          updated_at: new Date().toISOString(),
        };
        setDemoDocuments((prev) => prev.map((d) => (d.id === updated.id ? updated : d)));
        setSelectedDocId(updated.id);
      } else {
        const created: BrainDocument = {
          id: `doc-${Date.now()}`,
          brain_id: brainId,
          kind: docKind,
          title: docTitle.trim(),
          content: docContent,
          repo_slug: docRepo.trim() || null,
          status: 'active',
          created_at: new Date().toISOString(),
          updated_at: new Date().toISOString(),
        };
        setDemoDocuments((prev) => [created, ...prev]);
        setSelectedDocId(created.id);
      }
      setEditorOpen(false);
      pushToast({ title: editingDoc ? 'Document updated' : 'Document created', tone: 'success' });
      return;
    }

    try {
      if (editingDoc) {
        const updated = await api.updateBrainDocument(brainId, editingDoc.id, {
          title: docTitle.trim(),
          kind: docKind,
          content: docContent,
        });
        setDocuments((prev) => prev.map((d) => (d.id === updated.id ? updated : d)));
      } else {
        const created = await api.createBrainDocument(brainId, {
          kind: docKind,
          title: docTitle.trim(),
          content: docContent,
          repo_slug: docRepo.trim() || null,
        });
        setDocuments((prev) => [created, ...prev]);
        setSelectedDocId(created.id);
      }
      setEditorOpen(false);
      pushToast({ title: editingDoc ? 'Document saved' : 'Document indexed', tone: 'success' });
    } catch (err) {
      pushToast({
        title: 'Save failed',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    }
  };

  const handleDeleteDoc = async (doc: BrainDocument) => {
    if (backendMode === 'demo') {
      setDemoDocuments((prev) => prev.filter((d) => d.id !== doc.id));
      pushToast({ title: 'Document removed', tone: 'warning' });
      return;
    }
    try {
      await api.deleteBrainDocument(brainId, doc.id);
      setDocuments((prev) => prev.filter((d) => d.id !== doc.id));
      pushToast({ title: 'Document deleted', tone: 'warning' });
    } catch (err) {
      pushToast({
        title: 'Delete failed',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    }
  };

  const handleUpdateFlag = async (flagId: string, nextStatus: 'applied' | 'rejected') => {
    if (backendMode === 'demo') {
      setDemoFlags((prev) =>
        prev.map((x) => (x.id === flagId ? { ...x, status: nextStatus } : x))
      );
      setFlags((prev) =>
        prev.map((x) => (x.id === flagId ? { ...x, status: nextStatus } : x))
      );
      pushToast({
        title: nextStatus === 'applied' ? 'Correction applied to Brain graph' : 'Flag dismissed',
        tone: nextStatus === 'applied' ? 'success' : 'info',
      });
      return;
    }
    try {
      const updated = await api.updateBrainGraphFlag(brainId, flagId, nextStatus);
      setFlags((prev) => prev.map((x) => (x.id === flagId ? updated : x)));
      pushToast({
        title: nextStatus === 'applied' ? 'Correction applied to Brain graph' : 'Flag rejected',
        tone: nextStatus === 'applied' ? 'success' : 'info',
      });
    } catch (err) {
      pushToast({
        title: 'Failed to update graph flag',
        detail: err instanceof Error ? err.message : String(err),
        tone: 'error',
      });
    }
  };

  const displayedDocs = useMemo(() => {
    if (searchHits) {
      return searchHits.map((h) => ({ doc: h.document, score: h.rrf_score }));
    }
    return documents
      .filter((d) => kindFilter === 'all' || d.kind === kindFilter)
      .map((doc) => ({ doc, score: undefined as number | undefined }));
  }, [documents, kindFilter, searchHits]);

  const activeDoc =
    displayedDocs.find((x) => x.doc.id === selectedDocId)?.doc ?? displayedDocs[0]?.doc ?? null;

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Search & Filter Bar */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-2.5">
        <form onSubmit={handleSearch} className="flex items-center gap-1.5 flex-1 min-w-[240px] max-w-xl">
          <div className="relative flex-1">
            <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-[var(--text-muted)]" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => {
                setSearchQuery(e.target.value);
                if (!e.target.value.trim()) setSearchHits(null);
              }}
              placeholder="Hybrid FTS + pgvector search across notes, docs, skills & memories..."
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] pl-8 pr-2.5 py-1.5 text-[12px] text-[var(--text-primary)] focus:border-[var(--violet)] focus:outline-none"
            />
          </div>
          <Button size="sm" variant="secondary" type="submit" disabled={loading}>
            {loading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : 'Search'}
          </Button>
        </form>

        <div className="flex items-center gap-1.5">
          {(['all', 'notes', 'doc', 'skill', 'memory', 'flags'] as const).map((k) => (
            <button
              key={k}
              type="button"
              onClick={() => setKindFilter(k)}
              className={clsx(
                'inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11.5px] font-medium transition cursor-pointer',
                kindFilter === k
                  ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                  : 'text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
              )}
            >
              {k === 'flags' && <Flag className="h-3 w-3 text-[var(--amber)]" />}
              <span className="capitalize">{k === 'flags' ? `Flags (${flags.length})` : k}</span>
            </button>
          ))}
          <Button size="xs" variant="primary" onClick={openCreateModal}>
            <Plus className="h-3.5 w-3.5" />
            New Document
          </Button>
        </div>
      </div>

      {/* Main split: List vs Reader OR Flags Review */}
      {kindFilter === 'flags' ? (
        <div className="flex-1 overflow-y-auto p-4 space-y-3">
          <div className="max-w-4xl mx-auto space-y-3">
            <div className="text-[12.5px] text-[var(--text-secondary)]">
              Graph correction flags submitted by agents via <code className="font-mono">correct_graph</code> for verification against cached repo snapshots before updating FalkorDB.
            </div>
            {flags.length === 0 ? (
              <div className="rounded-xl border border-dashed border-[var(--border-subtle)] p-8 text-center text-[12.5px] text-[var(--text-muted)]">
                No pending graph correction flags.
              </div>
            ) : (
              flags.map((f) => (
                <div
                  key={f.id}
                  className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-2"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <Flag className="h-4 w-4 text-[var(--amber)]" />
                      <span className="font-semibold text-[13px] text-[var(--text-primary)]">
                        {f.target_name || f.node_id || 'Graph Entity'}
                      </span>
                      <Badge
                        tone={
                          f.status === 'applied'
                            ? 'emerald'
                            : f.status === 'verified'
                            ? 'accent'
                            : f.status === 'pending'
                            ? 'amber'
                            : 'neutral'
                        }
                      >
                        {f.status}
                      </Badge>
                    </div>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      {f.submitted_by} • {formatRelativeTime(f.created_at)}
                    </span>
                  </div>
                  <p className="text-[12.5px] text-[var(--text-secondary)]">{f.reason}</p>
                  <div className="flex items-center justify-between gap-2 pt-1">
                    <code className="rounded bg-[var(--bg-code)] px-2 py-0.5 font-mono text-[11px] text-[var(--cyan)]">
                      {f.evidence}
                    </code>
                    {f.status !== 'applied' && f.status !== 'rejected' && f.status !== 'dismissed' && (
                      <div className="flex items-center gap-1.5">
                        <Button
                          size="xs"
                          variant="primary"
                          onClick={() => void handleUpdateFlag(f.id, 'applied')}
                        >
                          <CheckCircle2 className="h-3 w-3" />
                          Apply to Graph
                        </Button>
                        <Button
                          size="xs"
                          variant="ghost"
                          onClick={() => void handleUpdateFlag(f.id, 'rejected')}
                        >
                          Dismiss
                        </Button>
                      </div>
                    )}
                  </div>
                </div>
              ))
            )}
          </div>
        </div>
      ) : (
        <div className="flex flex-1 min-h-0 overflow-hidden">
          {/* Document List */}
          <div className="w-[330px] shrink-0 overflow-y-auto border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] p-2 space-y-1">
            {displayedDocs.length === 0 ? (
              <div className="p-4 text-center text-[12px] text-[var(--text-muted)]">
                No matching documents.
              </div>
            ) : (
              displayedDocs.map(({ doc, score }) => {
                const meta = KIND_META[doc.kind] ?? KIND_META.doc;
                const active = activeDoc?.id === doc.id;
                return (
                  <button
                    key={doc.id}
                    type="button"
                    onClick={() => setSelectedDocId(doc.id)}
                    className={clsx(
                      'w-full rounded-lg border p-2.5 text-left transition cursor-pointer space-y-1',
                      active
                        ? 'border-[var(--accent-border)] bg-[var(--bg-active)]'
                        : 'border-transparent hover:bg-[var(--bg-hover)]'
                    )}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <Badge tone={meta.tone}>
                        {meta.icon}
                        {meta.label}
                      </Badge>
                      <span className="font-mono text-[10px] text-[var(--text-muted)]">
                        {score !== undefined ? `RRF ${score}` : formatRelativeTime(doc.updated_at)}
                      </span>
                    </div>
                    <div className="text-[12.5px] font-medium text-[var(--text-primary)] line-clamp-2">
                      {doc.title}
                    </div>
                    {doc.repo_slug && (
                      <div className="font-mono text-[10.5px] text-[var(--text-muted)]">
                        repo:{doc.repo_slug}
                      </div>
                    )}
                  </button>
                );
              })
            )}
          </div>

          {/* Document Reader */}
          <div className="flex-1 overflow-y-auto p-5 bg-[var(--bg-canvas)]">
            {!activeDoc ? (
              <div className="text-[12.5px] text-[var(--text-muted)]">
                Select a document to inspect or create a new Brain doc, memory, or skill.
              </div>
            ) : (
              <div className="max-w-3xl space-y-4">
                <div className="flex items-start justify-between gap-3 border-b border-[var(--border-subtle)] pb-3">
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-2">
                      <Badge tone={(KIND_META[activeDoc.kind] ?? KIND_META.doc).tone}>
                        {activeDoc.kind}
                      </Badge>
                      {activeDoc.repo_slug && (
                        <Badge tone="neutral">repo:{activeDoc.repo_slug}</Badge>
                      )}
                      <span className="text-[11px] text-[var(--text-muted)]">
                        Updated {formatRelativeTime(activeDoc.updated_at)}
                      </span>
                    </div>
                    <h2 className="text-[16px] font-semibold text-[var(--text-primary)]">
                      {activeDoc.title}
                    </h2>
                  </div>
                  <div className="flex items-center gap-1.5 shrink-0">
                    <Button size="xs" variant="secondary" onClick={() => openEditModal(activeDoc)}>
                      <Edit3 className="h-3 w-3" />
                      Edit
                    </Button>
                    <Button
                      size="xs"
                      variant="danger"
                      onClick={() => void handleDeleteDoc(activeDoc)}
                    >
                      <Trash2 className="h-3 w-3" />
                    </Button>
                  </div>
                </div>

                <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4">
                  <MarkdownBlock content={activeDoc.content} />
                </div>
              </div>
            )}
          </div>
        </div>
      )}

      {/* Create / Edit Document Modal */}
      <Modal
        open={editorOpen}
        title={editingDoc ? 'Edit Brain Document' : 'New Brain Document'}
        subtitle="Automatically embedded locally via fastembed-rs and searchable via Brain MCP."
        onClose={() => setEditorOpen(false)}
        maxWidthClass="max-w-2xl"
      >
        <form onSubmit={handleSaveDoc} className="space-y-3">
          <div className="grid grid-cols-3 gap-3">
            <div className="col-span-2">
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Title
              </label>
              <input
                type="text"
                required
                value={docTitle}
                onChange={(e) => setDocTitle(e.target.value)}
                placeholder="e.g., Auth Middleware Principal Contract"
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[13px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </div>
            <div>
              <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
                Kind
              </label>
              <select
                value={docKind}
                onChange={(e) => setDocKind(e.target.value as BrainDocumentKind)}
                className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
              >
                <option value="memory">memory</option>
                <option value="doc">doc</option>
                <option value="skill">skill</option>
                <option value="notes">notes</option>
              </select>
            </div>
          </div>

          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Repo Slug (optional)
            </label>
            <input
              type="text"
              value={docRepo}
              onChange={(e) => setDocRepo(e.target.value)}
              placeholder="e.g., osbx-code"
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
            />
          </div>

          <div>
            <label className="block text-[11.5px] font-medium text-[var(--text-secondary)] mb-1">
              Markdown Content
            </label>
            <textarea
              required
              rows={9}
              value={docContent}
              onChange={(e) => setDocContent(e.target.value)}
              placeholder="Write durable architecture docs, rules, or SKILL.md instructions..."
              className="w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
            />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" onClick={() => setEditorOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary">
              {editingDoc ? 'Save Changes' : 'Create & Embed'}
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
};
