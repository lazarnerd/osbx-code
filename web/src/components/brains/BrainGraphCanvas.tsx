import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Background,
  Controls,
  Handle,
  MarkerType,
  MiniMap,
  Position,
  ReactFlow,
  type Edge,
  type Node,
  type NodeProps,
} from '@xyflow/react';
import clsx from 'clsx';
import {
  ArrowRight,
  Code2,
  FileCode2,
  Loader2,
  Play,
  RefreshCw,
  Terminal,
  X,
} from 'lucide-react';
import { api } from '../../lib/api';
import { useApp } from '../../state/AppContext';
import type {
  BrainCypherResult,
  BrainGraphNode,
  BrainNodeType,
  BrainSubgraph,
} from '../../types/api';
import { Badge, Button } from '../ui/Primitives';

const NODE_COLORS: Record<BrainNodeType, { border: string; bg: string; dot: string }> = {
  Repository: { border: '#60a5fa', bg: 'rgba(96, 165, 250, 0.12)', dot: '#60a5fa' },
  Service: { border: '#34d399', bg: 'rgba(52, 211, 153, 0.12)', dot: '#34d399' },
  APIEndpoint: { border: '#22d3ee', bg: 'rgba(34, 211, 238, 0.12)', dot: '#22d3ee' },
  Capability: { border: '#a78bfa', bg: 'rgba(167, 139, 250, 0.14)', dot: '#a78bfa' },
  UsageContract: { border: '#fbbf24', bg: 'rgba(251, 191, 36, 0.13)', dot: '#fbbf24' },
  Workflow: { border: '#f472b6', bg: 'rgba(244, 114, 182, 0.12)', dot: '#f472b6' },
  Database: { border: '#fb7185', bg: 'rgba(251, 113, 133, 0.13)', dot: '#fb7185' },
  DatabaseTable: { border: '#f97316', bg: 'rgba(249, 115, 22, 0.12)', dot: '#f97316' },
  ExternalService: { border: '#94a3b8', bg: 'rgba(148, 163, 184, 0.14)', dot: '#94a3b8' },
  Concept: { border: '#c084fc', bg: 'rgba(192, 132, 252, 0.12)', dot: '#c084fc' },
};

const ALL_NODE_TYPES = Object.keys(NODE_COLORS) as BrainNodeType[];

type BrainFlowNodeData = {
  graphNode: BrainGraphNode;
  selectedNodeId: string | null;
};

const BrainEntityNode: React.FC<NodeProps<Node<BrainFlowNodeData>>> = ({ data }) => {
  const { graphNode, selectedNodeId } = data;
  const palette = NODE_COLORS[graphNode.label] ?? NODE_COLORS.Concept;
  const isSelected = selectedNodeId === graphNode.id;

  return (
    <div
      style={{
        borderColor: isSelected ? palette.dot : palette.border,
        backgroundColor: 'var(--bg-surface)',
        boxShadow: isSelected ? `0 0 0 2px ${palette.dot}55` : 'var(--shadow-sm)',
      }}
      className="min-w-[175px] max-w-[230px] rounded-lg border px-3 py-2 transition"
    >
      <Handle
        type="target"
        position={Position.Left}
        className="!h-2 !w-2 !border-0 !bg-[var(--border-strong)]"
      />
      <div className="flex items-center justify-between gap-2 mb-0.5">
        <span className="inline-flex items-center gap-1.5 text-[10px] font-mono uppercase tracking-wide text-[var(--text-muted)]">
          <span
            className="h-2 w-2 rounded-full shrink-0"
            style={{ backgroundColor: palette.dot }}
          />
          {graphNode.label}
        </span>
        <span className="font-mono text-[9.5px] text-[var(--text-muted)] truncate max-w-[75px]">
          {graphNode.repo}
        </span>
      </div>
      <div className="text-[12.5px] font-semibold text-[var(--text-primary)] truncate">
        {graphNode.name}
      </div>
      {graphNode.evidence && (
        <div className="mt-0.5 font-mono text-[10px] text-[var(--text-muted)] truncate">
          {graphNode.evidence}
        </div>
      )}
      <Handle
        type="source"
        position={Position.Right}
        className="!h-2 !w-2 !border-0 !bg-[var(--border-strong)]"
      />
    </div>
  );
};

const nodeTypes = { brainEntity: BrainEntityNode };

const PRESET_CYPHERS = [
  {
    label: 'All Services & Calls',
    query: 'MATCH (a:Service)-[r]->(b) RETURN a.name, type(r), b.name, a.evidence LIMIT 25',
  },
  {
    label: 'Usage Contracts',
    query: 'MATCH (s)-[r:CALLS_WITH_CONTRACT]->(c:UsageContract) RETURN s.name, c.name, c.evidence',
  },
  {
    label: 'Repo Inventory',
    query: 'MATCH (repo:Repository)-[:OWNS]->(n) RETURN repo.name, labels(n), n.name LIMIT 40',
  },
];

// Deterministic layered layout grouped by architectural tier
function layoutNodes(
  graphNodes: BrainGraphNode[],
  selectedNodeId: string | null
): Node<BrainFlowNodeData>[] {
  const tierOrder: Record<BrainNodeType, number> = {
    Repository: 0,
    Service: 1,
    APIEndpoint: 2,
    UsageContract: 2,
    Capability: 2,
    Workflow: 2,
    Database: 3,
    DatabaseTable: 3,
    ExternalService: 3,
    Concept: 3,
  };

  const buckets = new Map<number, BrainGraphNode[]>();
  for (const n of graphNodes) {
    const t = tierOrder[n.label] ?? 2;
    const list = buckets.get(t) ?? [];
    list.push(n);
    buckets.set(t, list);
  }

  const flowNodes: Node<BrainFlowNodeData>[] = [];
  for (const [tier, list] of Array.from(buckets.entries()).sort((a, b) => a[0] - b[0])) {
    list.forEach((gn, idx) => {
      flowNodes.push({
        id: gn.id,
        type: 'brainEntity',
        position: { x: tier * 290 + 40, y: idx * 120 + 40 },
        data: { graphNode: gn, selectedNodeId },
      });
    });
  }
  return flowNodes;
}

export const BrainGraphCanvas: React.FC<{ brainId: string }> = ({ brainId }) => {
  const { backendMode, demoGraph } = useApp();
  const [subgraph, setSubgraph] = useState<BrainSubgraph>({
    brain_id: brainId,
    nodes: [],
    edges: [],
  });
  const [loading, setLoading] = useState(false);
  const [activeTypes, setActiveTypes] = useState<Set<BrainNodeType>>(new Set());
  const [activeRepo, setActiveRepo] = useState<string>('all');
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);

  const [cypherOpen, setCypherOpen] = useState(false);
  const [cypherText, setCypherText] = useState(PRESET_CYPHERS[0].query);
  const [cypherLoading, setCypherLoading] = useState(false);
  const [cypherResult, setCypherResult] = useState<BrainCypherResult | null>(null);
  const [cypherError, setCypherError] = useState<string | null>(null);

  const fetchGraph = useCallback(async () => {
    if (backendMode === 'demo') {
      setSubgraph(demoGraph);
      return;
    }
    setLoading(true);
    try {
      const g = await api.getBrainGraph(brainId);
      setSubgraph(g);
    } catch {
      setSubgraph({ brain_id: brainId, nodes: [], edges: [] });
    } finally {
      setLoading(false);
    }
  }, [backendMode, brainId, demoGraph]);

  useEffect(() => {
    void fetchGraph();
  }, [fetchGraph]);

  const repos = useMemo(() => {
    const set = new Set<string>();
    subgraph.nodes.forEach((n) => {
      if (n.repo) set.add(n.repo);
    });
    return Array.from(set).sort();
  }, [subgraph.nodes]);

  const presentTypes = useMemo(() => {
    const set = new Set<BrainNodeType>();
    subgraph.nodes.forEach((n) => set.add(n.label));
    return ALL_NODE_TYPES.filter((t) => set.has(t));
  }, [subgraph.nodes]);

  const filteredNodes = useMemo(() => {
    return subgraph.nodes.filter((n) => {
      if (activeRepo !== 'all' && n.repo !== activeRepo) return false;
      if (activeTypes.size > 0 && !activeTypes.has(n.label)) return false;
      return true;
    });
  }, [subgraph.nodes, activeRepo, activeTypes]);

  const visibleIdSet = useMemo(() => new Set(filteredNodes.map((n) => n.id)), [filteredNodes]);

  const flowNodes = useMemo(
    () => layoutNodes(filteredNodes, selectedNodeId),
    [filteredNodes, selectedNodeId]
  );

  const flowEdges = useMemo<Edge[]>(() => {
    return subgraph.edges
      .filter((e) => visibleIdSet.has(e.source) && visibleIdSet.has(e.target))
      .map((e) => {
        const highlighted =
          selectedNodeId !== null && (e.source === selectedNodeId || e.target === selectedNodeId);
        return {
          id: e.id,
          source: e.source,
          target: e.target,
          label: e.type,
          animated: highlighted,
          style: {
            stroke: highlighted ? 'var(--accent)' : 'var(--border-strong)',
            strokeWidth: highlighted ? 2 : 1.3,
          },
          labelStyle: {
            fill: 'var(--text-muted)',
            fontSize: 9.5,
            fontFamily: 'var(--font-mono)',
          },
          labelBgStyle: {
            fill: 'var(--bg-canvas)',
            fillOpacity: 0.85,
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            width: 14,
            height: 14,
            color: highlighted ? '#60a5fa' : '#6c7890',
          },
        };
      });
  }, [subgraph.edges, visibleIdSet, selectedNodeId]);

  const selectedNode = useMemo(
    () => subgraph.nodes.find((n) => n.id === selectedNodeId) ?? null,
    [subgraph.nodes, selectedNodeId]
  );

  const relatedEdges = useMemo(() => {
    if (!selectedNodeId) return { incoming: [], outgoing: [] };
    const nodeById = new Map(subgraph.nodes.map((n) => [n.id, n]));
    const incoming = subgraph.edges
      .filter((e) => e.target === selectedNodeId)
      .map((e) => ({ edge: e, peer: nodeById.get(e.source) }));
    const outgoing = subgraph.edges
      .filter((e) => e.source === selectedNodeId)
      .map((e) => ({ edge: e, peer: nodeById.get(e.target) }));
    return { incoming, outgoing };
  }, [selectedNodeId, subgraph]);

  const toggleType = (t: BrainNodeType) => {
    setActiveTypes((prev) => {
      const next = new Set(prev);
      if (next.has(t)) next.delete(t);
      else next.add(t);
      return next;
    });
  };

  const runCypher = async () => {
    const q = cypherText.trim();
    if (!q) return;
    // Basic client-side read-only hint guard (server enforces full AST guard)
    if (/\b(CREATE|MERGE|DELETE|DETACH|SET|REMOVE|DROP)\b/i.test(q)) {
      setCypherError('Read-only Cypher guard: write clauses (CREATE/MERGE/DELETE/SET) are disallowed.');
      return;
    }
    setCypherLoading(true);
    setCypherError(null);
    if (backendMode === 'demo') {
      window.setTimeout(() => {
        setCypherResult({
          columns: ['source', 'relation', 'target', 'evidence'],
          rows: subgraph.edges.slice(0, 8).map((e) => {
            const src = subgraph.nodes.find((n) => n.id === e.source);
            const dst = subgraph.nodes.find((n) => n.id === e.target);
            return [src?.name ?? e.source, e.type, dst?.name ?? e.target, src?.evidence ?? '—'];
          }),
          execution_ms: 4,
        });
        setCypherLoading(false);
      }, 220);
      return;
    }
    try {
      const res = await api.queryBrainCypher(brainId, q);
      setCypherResult(res);
    } catch (err) {
      setCypherError(err instanceof Error ? err.message : 'Cypher execution failed');
    } finally {
      setCypherLoading(false);
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Filter Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2">
        <div className="flex flex-wrap items-center gap-1.5">
          {repos.length > 1 && (
            <select
              value={activeRepo}
              onChange={(e) => setActiveRepo(e.target.value)}
              className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 py-1 font-mono text-[11px] text-[var(--text-primary)] focus:outline-none"
            >
              <option value="all">All repos ({repos.length})</option>
              {repos.map((r) => (
                <option key={r} value={r}>
                  {r}
                </option>
              ))}
            </select>
          )}
          {presentTypes.map((t) => {
            const selected = activeTypes.has(t);
            const palette = NODE_COLORS[t];
            return (
              <button
                key={t}
                type="button"
                onClick={() => toggleType(t)}
                className={clsx(
                  'inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium transition cursor-pointer',
                  selected
                    ? 'border-[var(--accent)] bg-[var(--accent-muted)] text-[var(--text-primary)]'
                    : 'border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]'
                )}
              >
                <span
                  className="h-2 w-2 rounded-full"
                  style={{ backgroundColor: palette.dot }}
                />
                <span>{t}</span>
              </button>
            );
          })}
          {activeTypes.size > 0 && (
            <button
              type="button"
              onClick={() => setActiveTypes(new Set())}
              className="text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)] px-1 cursor-pointer"
            >
              Reset
            </button>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <Button
            size="xs"
            variant={cypherOpen ? 'primary' : 'secondary'}
            onClick={() => setCypherOpen((o) => !o)}
          >
            <Terminal className="h-3 w-3" />
            Cypher Explorer
          </Button>
          <Button size="xs" variant="ghost" onClick={() => void fetchGraph()} disabled={loading}>
            <RefreshCw className={clsx('h-3.5 w-3.5', loading && 'animate-spin')} />
          </Button>
        </div>
      </div>

      {/* Canvas + Node Inspector */}
      <div className="relative flex flex-1 min-h-0">
        <div className="flex-1 min-w-0 h-full bg-[var(--bg-canvas)]">
          {flowNodes.length === 0 ? (
            <div className="flex h-full items-center justify-center p-6 text-center text-[12.5px] text-[var(--text-muted)]">
              {loading
                ? 'Loading FalkorDB knowledge graph...'
                : 'No graph nodes indexed yet. Trigger a repo index from the Overview tab.'}
            </div>
          ) : (
            <ReactFlow
              nodes={flowNodes}
              edges={flowEdges}
              nodeTypes={nodeTypes}
              fitView
              onNodeClick={(_, node) => setSelectedNodeId(node.id)}
              onPaneClick={() => setSelectedNodeId(null)}
            >
              <Background gap={22} size={1} color="var(--border-subtle)" />
              <Controls showInteractive={false} />
              <MiniMap
                nodeColor={(n) => {
                  const data = n.data as BrainFlowNodeData | undefined;
                  const lbl = data?.graphNode.label ?? 'Concept';
                  return NODE_COLORS[lbl]?.dot ?? '#60a5fa';
                }}
              />
            </ReactFlow>
          )}
        </div>

        {/* Selected Node Inspector Sidebar */}
        {selectedNode && (
          <aside className="w-[310px] shrink-0 overflow-y-auto border-l border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3.5 space-y-3">
            <div className="flex items-start justify-between gap-2">
              <div className="min-w-0">
                <Badge tone="accent">{selectedNode.label}</Badge>
                <h3 className="mt-1.5 text-[14px] font-semibold text-[var(--text-primary)] break-words">
                  {selectedNode.name}
                </h3>
              </div>
              <button
                type="button"
                onClick={() => setSelectedNodeId(null)}
                className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>

            <p className="text-[12.5px] text-[var(--text-secondary)] leading-relaxed">
              {selectedNode.description}
            </p>

            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2.5 space-y-1.5 text-[11.5px]">
              <div className="flex items-center justify-between">
                <span className="text-[var(--text-muted)]">Repo</span>
                <span className="font-mono text-[var(--text-primary)]">{selectedNode.repo}</span>
              </div>
              {selectedNode.evidence && (
                <div className="flex items-center justify-between gap-2">
                  <span className="text-[var(--text-muted)] shrink-0">Evidence</span>
                  <span className="inline-flex items-center gap-1 font-mono text-[11px] text-[var(--cyan)] truncate">
                    <FileCode2 className="h-3 w-3 shrink-0" />
                    <span className="truncate">{selectedNode.evidence}</span>
                  </span>
                </div>
              )}
              {selectedNode.confidence !== undefined && (
                <div className="flex items-center justify-between">
                  <span className="text-[var(--text-muted)]">Confidence</span>
                  <span className="font-mono text-[var(--emerald)]">
                    {Math.round(selectedNode.confidence * 100)}%
                  </span>
                </div>
              )}
              {selectedNode.aliases && selectedNode.aliases.length > 0 && (
                <div className="pt-1 border-t border-[var(--border-subtle)]">
                  <div className="text-[10.5px] text-[var(--text-muted)] mb-1">Aliases</div>
                  <div className="flex flex-wrap gap-1">
                    {selectedNode.aliases.map((al) => (
                      <Badge key={al} tone="neutral">
                        {al}
                      </Badge>
                    ))}
                  </div>
                </div>
              )}
            </div>

            {/* 1-Hop Outgoing & Incoming Edges */}
            {relatedEdges.outgoing.length > 0 && (
              <div className="space-y-1.5">
                <div className="text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                  Outgoing ({relatedEdges.outgoing.length})
                </div>
                {relatedEdges.outgoing.map(({ edge, peer }) => (
                  <button
                    key={edge.id}
                    type="button"
                    onClick={() => peer && setSelectedNodeId(peer.id)}
                    className="w-full flex items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-left hover:bg-[var(--bg-hover)] cursor-pointer"
                  >
                    <span className="font-mono text-[10px] text-[var(--accent)]">{edge.type}</span>
                    <span className="inline-flex items-center gap-1 text-[11.5px] text-[var(--text-primary)] truncate">
                      <ArrowRight className="h-3 w-3 text-[var(--text-muted)] shrink-0" />
                      <span className="truncate">{peer?.name ?? edge.target}</span>
                    </span>
                  </button>
                ))}
              </div>
            )}

            {relatedEdges.incoming.length > 0 && (
              <div className="space-y-1.5">
                <div className="text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                  Incoming ({relatedEdges.incoming.length})
                </div>
                {relatedEdges.incoming.map(({ edge, peer }) => (
                  <button
                    key={edge.id}
                    type="button"
                    onClick={() => peer && setSelectedNodeId(peer.id)}
                    className="w-full flex items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 text-left hover:bg-[var(--bg-hover)] cursor-pointer"
                  >
                    <span className="text-[11.5px] text-[var(--text-primary)] truncate">
                      {peer?.name ?? edge.source}
                    </span>
                    <span className="font-mono text-[10px] text-[var(--violet)] shrink-0">
                      {edge.type}
                    </span>
                  </button>
                ))}
              </div>
            )}
          </aside>
        )}
      </div>

      {/* Expandable Read-Only Cypher Runner */}
      {cypherOpen && (
        <div className="h-60 shrink-0 flex flex-col border-t border-[var(--border-strong)] bg-[var(--bg-surface)]">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-3.5 py-1.5">
            <div className="flex items-center gap-2">
              <Code2 className="h-3.5 w-3.5 text-[var(--violet)]" />
              <span className="text-[12px] font-semibold text-[var(--text-primary)]">
                Read-Only OpenCypher Runner
              </span>
              <div className="flex items-center gap-1">
                {PRESET_CYPHERS.map((p) => (
                  <button
                    key={p.label}
                    type="button"
                    onClick={() => setCypherText(p.query)}
                    className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10.5px] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] cursor-pointer"
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            </div>
            <div className="flex items-center gap-1.5">
              <Button size="xs" variant="primary" onClick={() => void runCypher()} disabled={cypherLoading}>
                {cypherLoading ? (
                  <Loader2 className="h-3 w-3 animate-spin" />
                ) : (
                  <Play className="h-3 w-3" />
                )}
                Run Query
              </Button>
              <button
                type="button"
                onClick={() => setCypherOpen(false)}
                className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] cursor-pointer"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          <div className="grid grid-cols-1 md:grid-cols-2 flex-1 min-h-0 divide-x divide-[var(--border-subtle)]">
            <textarea
              value={cypherText}
              onChange={(e) => setCypherText(e.target.value)}
              className="h-full w-full resize-none bg-[var(--bg-code)] p-3 font-mono text-[12px] text-[var(--text-primary)] focus:outline-none"
              placeholder="MATCH (n) RETURN n.name, labels(n) LIMIT 25"
            />
            <div className="overflow-auto bg-[var(--bg-canvas)] p-2.5">
              {cypherError ? (
                <div className="rounded-lg border border-[var(--rose)]/40 bg-[var(--rose-muted)] p-2.5 text-[11.5px] text-[var(--rose)]">
                  {cypherError}
                </div>
              ) : !cypherResult ? (
                <div className="text-[11.5px] text-[var(--text-muted)] p-2">
                  Execute a read-only Cypher query against FalkorDB graph <code className="font-mono">brain_{brainId.slice(0, 8)}</code>.
                </div>
              ) : (
                <div className="space-y-1.5">
                  <div className="text-[10.5px] font-mono text-[var(--text-muted)]">
                    {cypherResult.rows.length} rows
                    {cypherResult.execution_ms !== undefined ? ` • ${cypherResult.execution_ms}ms` : ''}
                  </div>
                  <table className="w-full border-collapse text-[11.5px] font-mono">
                    <thead>
                      <tr className="border-b border-[var(--border-subtle)] text-left text-[var(--text-muted)]">
                        {cypherResult.columns.map((c) => (
                          <th key={c} className="px-2 py-1 font-medium">
                            {c}
                          </th>
                        ))}
                      </tr>
                    </thead>
                    <tbody>
                      {cypherResult.rows.map((row, idx) => (
                        <tr key={idx} className="border-b border-[var(--border-subtle)]/50">
                          {row.map((cell, ci) => (
                            <td key={ci} className="px-2 py-1 text-[var(--text-primary)]">
                              {typeof cell === 'object' ? JSON.stringify(cell) : String(cell ?? '')}
                            </td>
                          ))}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
