import { useCallback, useEffect, useMemo, useState, type FormEvent } from 'react';
import {
  Activity,
  Bookmark,
  Brain,
  Copy,
  FileText,
  Hand,
  Monitor,
  Play,
  RefreshCw,
  Search,
  Server,
  Trash2,
} from 'lucide-react';
import { api } from '../api';
import type {
  ActRequest,
  ActResult,
  AuditEntry,
  EyeQueryResponse,
  EyeSession,
  EyeSource,
  ObserveResponse,
  QueryCandidate,
  RunRecord,
  SystemStatus,
  UiElement,
  VisualMemoryEntry,
} from '../types';
import {
  copyToClipboard,
  extractElements,
  formatTimeShort,
  getCandidateLabel,
  getCandidateRole,
  getCandidateScore,
  splitThinkTags,
} from '../utils';
import { CanvasInspector } from './CanvasInspector';

export type DevMobileTab = 'canvas' | 'eye' | 'hand' | 'llm';
type WorkbenchTab = 'query' | 'scene' | 'hand' | 'sources' | 'llm' | 'health';

interface DevModeProps {
  status: SystemStatus | null;
  runs: RunRecord[];
  frameNonce: number;
  mobileTab: DevMobileTab;
  onRefreshFrame: () => void;
  onRefreshAll: () => void;
  onNotify: (msg: string) => void;
  onSwitchMobileTab: (tab: DevMobileTab) => void;
}

const HAND_ACTIONS = [
  'click',
  'double_click',
  'right_click',
  'hover',
  'drag',
  'type',
  'key',
  'scroll',
] as const;

export function DevMode({
  status,
  runs,
  frameNonce,
  mobileTab,
  onRefreshFrame,
  onRefreshAll,
  onNotify,
  onSwitchMobileTab,
}: DevModeProps) {
  const [workbenchTab, setWorkbenchTab] = useState<WorkbenchTab>('query');
  const [observation, setObservation] = useState<ObserveResponse | null>(null);
  const [includeCoords, setIncludeCoords] = useState(false);
  const [loadingObserve, setLoadingObserve] = useState(false);
  const [selectedElement, setSelectedElement] = useState<UiElement | null>(null);

  // Eye Query state
  const [queryTarget, setQueryTarget] = useState('');
  const [queryRoleHint, setQueryRoleHint] = useState('');
  const [queryMaxTier, setQueryMaxTier] = useState(2);
  const [queryMinConf, setQueryMinConf] = useState(0.25);
  const [queryResult, setQueryResult] = useState<EyeQueryResponse | null>(null);
  const [loadingQuery, setLoadingQuery] = useState(false);

  // Sources, Sessions, Test-set, Memory
  const [sources, setSources] = useState<EyeSource[]>([]);
  const [sessions, setSessions] = useState<EyeSession[]>([]);
  const [testSet, setTestSet] = useState<string[]>([]);
  const [memoryEntries, setMemoryEntries] = useState<VisualMemoryEntry[]>([]);
  const [newSessionMode, setNewSessionMode] = useState('monitor');
  const [newSessionTarget, setNewSessionTarget] = useState('');
  const [teachLabel, setTeachLabel] = useState('');
  const [teachRole, setTeachRole] = useState('Icon');

  // Hand Action Tester
  const [handAction, setHandAction] = useState<string>('click');
  const [handTarget, setHandTarget] = useState('');
  const [handText, setHandText] = useState('');
  const [handKey, setHandKey] = useState('Enter');
  const [handToTarget, setHandToTarget] = useState('');
  const [handDeltaY, setHandDeltaY] = useState(-240);
  const [handBypassGate, setHandBypassGate] = useState(false);
  const [handResult, setHandResult] = useState<ActResult | null>(null);
  const [loadingHand, setLoadingHand] = useState(false);

  // Audit + LLM Transcript
  const [auditEntries, setAuditEntries] = useState<AuditEntry[]>([]);
  const [selectedRunId, setSelectedRunId] = useState<string>('');
  const [selectedRunDetail, setSelectedRunDetail] = useState<RunRecord | null>(null);
  const [selectedStepIdx, setSelectedStepIdx] = useState(0);

  const frameUrl = api.frameUrl(status?.active_session, frameNonce);

  const fetchObserve = useCallback(async () => {
    setLoadingObserve(true);
    try {
      const data = await api.observeEye({
        session_id: status?.active_session,
        include_coords: includeCoords,
      });
      setObservation(data);
      onRefreshFrame();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Observe failed');
    } finally {
      setLoadingObserve(false);
    }
  }, [status?.active_session, includeCoords, onRefreshFrame, onNotify]);

  const fetchSourcesAndMemory = useCallback(async () => {
    try {
      const [srcRes, sessRes, testRes, memRes] = await Promise.allSettled([
        api.getEyeSources(),
        api.getEyeSessions(),
        api.getEyeTestSet(),
        api.getEyeMemory(),
      ]);

      if (srcRes.status === 'fulfilled') {
        const raw = srcRes.value as Record<string, unknown>;
        const list = Array.isArray(raw)
          ? raw
          : Array.isArray(raw?.sources)
            ? raw.sources
            : [
                ...((raw?.monitors as EyeSource[]) ?? []),
                ...((raw?.windows as EyeSource[]) ?? []),
              ];
        setSources(list as EyeSource[]);
      }

      if (sessRes.status === 'fulfilled') {
        const raw = sessRes.value as Record<string, unknown>;
        const list = Array.isArray(raw) ? raw : (raw?.sessions as EyeSession[]) ?? [];
        setSessions(list as EyeSession[]);
      }

      if (testRes.status === 'fulfilled') {
        const raw = testRes.value as Record<string, unknown>;
        const arr = Array.isArray(raw)
          ? raw
          : (raw?.images as unknown[]) ?? (raw?.files as unknown[]) ?? (raw?.items as unknown[]) ?? [];
        setTestSet(
          arr.map((item) =>
            typeof item === 'string'
              ? item
              : String((item as Record<string, unknown>)?.name ?? item)
          )
        );
      }

      if (memRes.status === 'fulfilled') {
        const raw = memRes.value as unknown;
        if (Array.isArray(raw)) {
          setMemoryEntries(raw as VisualMemoryEntry[]);
        } else if (raw && typeof raw === 'object') {
          const obj = raw as { entries?: VisualMemoryEntry[]; items?: VisualMemoryEntry[] };
          setMemoryEntries(obj.entries ?? obj.items ?? []);
        }
      }
    } catch {
      // ignore
    }
  }, []);

  const fetchAudit = useCallback(async () => {
    try {
      const res = await api.getHandAudit(100);
      setAuditEntries(res.entries ?? []);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    void fetchObserve();
    void fetchSourcesAndMemory();
    void fetchAudit();
  }, [fetchObserve, fetchSourcesAndMemory, fetchAudit]);

  // Keep mobileTab synced with workbenchTab when switching on mobile
  useEffect(() => {
    if (mobileTab === 'eye' && !['query', 'scene', 'sources'].includes(workbenchTab)) {
      setWorkbenchTab('query');
    } else if (mobileTab === 'hand' && workbenchTab !== 'hand') {
      setWorkbenchTab('hand');
    } else if (mobileTab === 'llm' && !['llm', 'health'].includes(workbenchTab)) {
      setWorkbenchTab('llm');
    }
  }, [mobileTab, workbenchTab]);

  // Load selected run detail for LLM Transcript
  useEffect(() => {
    if (!selectedRunId && runs.length > 0) {
      setSelectedRunId(runs[0].run_id);
    }
  }, [runs, selectedRunId]);

  useEffect(() => {
    if (!selectedRunId) return;
    let cancelled = false;
    api
      .getRun(selectedRunId)
      .then((r) => {
        if (!cancelled) {
          setSelectedRunDetail(r);
          setSelectedStepIdx(0);
        }
      })
      .catch(() => {
        // ignore
      });
    return () => {
      cancelled = true;
    };
  }, [selectedRunId]);

  function handleSendToHand(el: UiElement) {
    setSelectedElement(el);
    setHandTarget(el.label || el.id);
    setWorkbenchTab('hand');
    onSwitchMobileTab('hand');
  }

  function handlePrepareTeach(el: UiElement) {
    setSelectedElement(el);
    setTeachLabel(el.label || el.id);
    setTeachRole(el.role || 'Icon');
    setWorkbenchTab('sources');
    onSwitchMobileTab('eye');
  }

  async function handleRunQuery(e: FormEvent) {
    e.preventDefault();
    if (!queryTarget.trim()) {
      onNotify('Enter a target label to query');
      return;
    }
    setLoadingQuery(true);
    try {
      const res = await api.queryEye({
        target: queryTarget.trim(),
        role_hint: queryRoleHint.trim() || undefined,
        max_tier: queryMaxTier,
        min_confidence: queryMinConf,
        session_id: status?.active_session,
      });
      setQueryResult(res);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Eye query failed');
    } finally {
      setLoadingQuery(false);
    }
  }

  async function handleFireHand(e: FormEvent) {
    e.preventDefault();
    setLoadingHand(true);
    try {
      const trimmedInput = handTarget.trim();
      const selectedMatchesInput =
        Boolean(selectedElement) &&
        (!trimmedInput ||
          trimmedInput === (selectedElement?.label || '') ||
          trimmedInput === selectedElement?.id);
      const revRaw = (observation as { revision?: { epoch?: number; sequence?: number } } | null)?.revision;
      const revObj =
        revRaw && typeof revRaw.epoch === 'number' && typeof revRaw.sequence === 'number'
          ? { epoch: revRaw.epoch, sequence: revRaw.sequence }
          : undefined;

      const targetObj = selectedMatchesInput && selectedElement
        ? {
            id: selectedElement.id,
            ...(selectedElement.label ? { label: selectedElement.label } : {}),
            ...(selectedElement.role ? { role: selectedElement.role } : {}),
            bounds: selectedElement.bounds,
            ...(selectedElement.region ? { region: selectedElement.region } : {}),
            ...(revObj ? { rev: revObj } : {}),
          }
        : trimmedInput
          ? { label: trimmedInput }
          : undefined;

      const payload: ActRequest = {
        do: handAction,
        ...(targetObj ? { target: targetObj } : {}),
        ...(handBypassGate ? { bypass_gate: true } : {}),
        ...(status?.active_session ? { session_id: status.active_session } : {}),
      };
      if (handAction === 'type') payload.text = handText;
      if (handAction === 'key') payload.keys = handKey;
      if (handAction === 'scroll') payload.scroll = handDeltaY;
      if (handAction === 'drag' && handToTarget.trim()) {
        payload.to_target = { label: handToTarget.trim() };
      }

      const res = await api.actHand(payload);
      setHandResult(res);
      void fetchAudit();
      void fetchObserve();
      onNotify(`Hand ${handAction}: ${res.status ?? (res.ok ? 'Ok' : 'Done')}`);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Hand action failed');
    } finally {
      setLoadingHand(false);
    }
  }

  async function handleCreateSession(e: FormEvent) {
    e.preventDefault();
    try {
      await api.createEyeSession({
        mode: newSessionMode,
        target: newSessionTarget.trim() || undefined,
      });
      onNotify('Session created');
      onRefreshAll();
      void fetchSourcesAndMemory();
      void fetchObserve();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Failed to create session');
    }
  }

  async function handleSelectSession(id: string) {
    try {
      await api.selectEyeSession(id);
      onNotify(`Active session: ${id}`);
      onRefreshAll();
      void fetchObserve();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Failed to select session');
    }
  }

  async function handleDeleteSession(id: string) {
    try {
      await api.deleteEyeSession(id);
      onNotify(`Deleted session ${id}`);
      void fetchSourcesAndMemory();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Failed to delete session');
    }
  }

  async function handleLoadTestImage(name: string) {
    try {
      await api.loadTestImage({ name, session_id: status?.active_session });
      onNotify(`Loaded test image: ${name}`);
      void fetchObserve();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Failed to load test image');
    }
  }

  async function handleTeachMemory(e: FormEvent) {
    e.preventDefault();
    if (!selectedElement) {
      onNotify('Select an element on the canvas first');
      return;
    }
    if (!teachLabel.trim()) {
      onNotify('Enter a memory label');
      return;
    }
    try {
      await api.teachEyeMemory({
        label: teachLabel.trim(),
        role: teachRole,
        bounds: selectedElement.bounds,
        session_id: status?.active_session,
      });
      onNotify(`Taught "${teachLabel.trim()}" to visual memory`);
      setTeachLabel('');
      void fetchSourcesAndMemory();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Teach memory failed');
    }
  }

  async function handleDeleteMemory(label: string) {
    try {
      await api.deleteEyeMemory(label);
      onNotify(`Deleted "${label}" from memory`);
      void fetchSourcesAndMemory();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Delete memory failed');
    }
  }

  const elements = extractElements(observation);
  const queryCandidates: QueryCandidate[] = useMemo(() => {
    const list = [...(queryResult?.candidates ?? []), ...(queryResult?.matches ?? [])];
    if (list.length === 0 && queryResult?.best) list.push(queryResult.best);
    return list;
  }, [queryResult]);

  // Split scene_text into main + diff if present
  const sceneSplit = useMemo(() => {
    const txt = observation?.scene_text ?? '';
    const marker = 'Changes since previous step:';
    const idx = txt.indexOf(marker);
    if (idx === -1) return { main: txt, diff: '' };
    return { main: txt.slice(0, idx).trim(), diff: txt.slice(idx).trim() };
  }, [observation?.scene_text]);

  const activeStep = selectedRunDetail?.steps?.[selectedStepIdx] ?? null;
  const thinkSplit = splitThinkTags(activeStep?.raw_llm);

  const showCanvasCol = mobileTab === 'canvas';
  const showWorkbenchCol = mobileTab !== 'canvas';

  return (
    <div className="dev-grid" data-testid="dev-mode-view">
      {/* Left: Interactive Canvas Inspector */}
      <div className={showCanvasCol ? '' : 'desktop-only'}>
        <CanvasInspector
          frameUrl={frameUrl}
          observation={observation}
          queryResult={queryResult}
          selectedElement={selectedElement}
          onSelectElement={setSelectedElement}
          onRefreshObserve={fetchObserve}
          onSendToHand={handleSendToHand}
          onTeachMemory={handlePrepareTeach}
          loading={loadingObserve}
        />
      </div>

      {/* Right: Tabbed Debugging Workbench */}
      <section className={`card ${showWorkbenchCol ? '' : 'desktop-only'}`} data-testid="dev-workbench">
        <div className="tab-strip" role="tablist" aria-label="Dev Workbench Tabs">
          <button
            type="button"
            className={`tab-btn ${workbenchTab === 'query' ? 'active' : ''}`}
            onClick={() => setWorkbenchTab('query')}
            data-testid="tab-query"
          >
            <Search size={13} /> Query
          </button>
          <button
            type="button"
            className={`tab-btn ${workbenchTab === 'scene' ? 'active' : ''}`}
            onClick={() => setWorkbenchTab('scene')}
            data-testid="tab-scene"
          >
            <FileText size={13} /> Scene Text
          </button>
          <button
            type="button"
            className={`tab-btn ${workbenchTab === 'hand' ? 'active' : ''}`}
            onClick={() => setWorkbenchTab('hand')}
            data-testid="tab-hand"
          >
            <Hand size={13} /> Hand
          </button>
          <button
            type="button"
            className={`tab-btn ${workbenchTab === 'sources' ? 'active' : ''}`}
            onClick={() => setWorkbenchTab('sources')}
            data-testid="tab-sources"
          >
            <Monitor size={13} /> Sources & Memory
          </button>
          <button
            type="button"
            className={`tab-btn ${workbenchTab === 'llm' ? 'active' : ''}`}
            onClick={() => setWorkbenchTab('llm')}
            data-testid="tab-llm"
          >
            <Brain size={13} /> LLM & Audit
          </button>
          <button
            type="button"
            className={`tab-btn ${workbenchTab === 'health' ? 'active' : ''}`}
            onClick={() => setWorkbenchTab('health')}
            data-testid="tab-health"
          >
            <Server size={13} /> Health
          </button>
        </div>

        <div className="card-body stack">
          {/* 1. Eye Query Debugger */}
          {workbenchTab === 'query' && (
            <div className="stack" data-testid="panel-query">
              <form className="stack" onSubmit={handleRunQuery}>
                <div>
                  <label className="field-label" htmlFor="query-target-input">
                    Target Query
                  </label>
                  <input
                    id="query-target-input"
                    className="input"
                    placeholder="e.g. Submit, Continue, Close, Search…"
                    value={queryTarget}
                    onChange={(e) => setQueryTarget(e.target.value)}
                    data-testid="query-target-input"
                  />
                </div>
                <div className="grid-3">
                  <div>
                    <label className="field-label" htmlFor="query-role-input">
                      Role Hint
                    </label>
                    <input
                      id="query-role-input"
                      className="input"
                      placeholder="Button"
                      value={queryRoleHint}
                      onChange={(e) => setQueryRoleHint(e.target.value)}
                    />
                  </div>
                  <div>
                    <label className="field-label" htmlFor="query-tier-select">
                      Max Tier
                    </label>
                    <select
                      id="query-tier-select"
                      className="select mono"
                      value={queryMaxTier}
                      onChange={(e) => setQueryMaxTier(Number(e.target.value))}
                    >
                      <option value={0}>Tier 0 (Fast)</option>
                      <option value={1}>Tier 1 (OCR/Det)</option>
                      <option value={2}>Tier 2 (VLM)</option>
                    </select>
                  </div>
                  <div>
                    <label className="field-label" htmlFor="query-conf-input">
                      Min Conf
                    </label>
                    <input
                      id="query-conf-input"
                      className="input mono"
                      type="number"
                      step={0.05}
                      min={0}
                      max={1}
                      value={queryMinConf}
                      onChange={(e) => setQueryMinConf(Number(e.target.value))}
                    />
                  </div>
                </div>
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={loadingQuery}
                  data-testid="query-submit-btn"
                >
                  <Search size={14} />
                  <span>{loadingQuery ? 'Querying Eye…' : 'Run Eye Query'}</span>
                </button>
              </form>

              {queryResult && (
                <div className="stack" data-testid="query-result">
                  <div className="row-wrap">
                    <span className="badge badge-accent">
                      Status: {queryResult.status ?? queryResult.query_status ?? 'OK'}
                    </span>
                    {queryResult.tier_used !== undefined && (
                      <span className="badge mono">Tier {queryResult.tier_used}</span>
                    )}
                    {queryResult.elapsed_ms !== undefined && (
                      <span className="badge mono">{Math.round(queryResult.elapsed_ms)}ms</span>
                    )}
                  </div>

                  {queryResult.route_trace && queryResult.route_trace.length > 0 && (
                    <div>
                      <div className="field-label">Route Trace</div>
                      <pre className="code-block" style={{ maxHeight: 110 }}>
                        {JSON.stringify(queryResult.route_trace, null, 2)}
                      </pre>
                    </div>
                  )}

                  <div>
                    <div className="field-label">
                      Ranked Candidates ({queryCandidates.length})
                    </div>
                    {queryCandidates.length === 0 ? (
                      <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>
                        No candidates matched.
                      </div>
                    ) : (
                      <div className="stack">
                        {queryCandidates.map((c, idx) => {
                          const score = getCandidateScore(c);
                          return (
                            <button
                              key={idx}
                              type="button"
                              className="feed-item"
                              style={{ textAlign: 'left', width: '100%' }}
                              onClick={() => {
                                const match =
                                  c.element ||
                                  elements.find((el) => el.id === c.id || el.label === c.label);
                                if (match) setSelectedElement(match);
                              }}
                            >
                              <div className="row" style={{ justifyContent: 'space-between', width: '100%' }}>
                                <strong>
                                  #{idx + 1} [{getCandidateRole(c)}] {getCandidateLabel(c)}
                                </strong>
                                {score !== undefined && (
                                  <span className="badge badge-strict mono">
                                    {(score * 100).toFixed(0)}%
                                  </span>
                                )}
                              </div>
                              {c.reason && (
                                <span style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                                  {c.reason}
                                </span>
                              )}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* 2. Scene Text Inspector */}
          {workbenchTab === 'scene' && (
            <div className="stack" data-testid="panel-scene">
              <div className="row" style={{ justifyContent: 'space-between', flexWrap: 'wrap' }}>
                <div className="row-wrap">
                  <span className="badge badge-accent mono">
                    ~{observation?.token_estimate ?? 0} tokens
                  </span>
                  {observation?.eye_ms !== undefined && (
                    <span className="badge mono">eye {Math.round(observation.eye_ms)}ms</span>
                  )}
                </div>
                <div className="row">
                  <label className="row" style={{ fontSize: 12, cursor: 'pointer' }}>
                    <input
                      type="checkbox"
                      checked={includeCoords}
                      onChange={(e) => setIncludeCoords(e.target.checked)}
                    />
                    Include coords
                  </label>
                  <button type="button" className="btn btn-sm" onClick={fetchObserve}>
                    <RefreshCw size={12} /> Refresh
                  </button>
                </div>
              </div>

              {sceneSplit.diff && (
                <div>
                  <div className="field-label" style={{ color: 'var(--amber)' }}>
                    Structural Diff
                  </div>
                  <pre className="code-block" style={{ borderColor: 'rgba(245, 158, 11, 0.45)' }}>
                    {sceneSplit.diff}
                  </pre>
                </div>
              )}

              <div>
                <div className="field-label">Formatted Scene Text</div>
                <pre className="code-block" style={{ maxHeight: 420 }}>
                  {sceneSplit.main || 'No scene_text returned yet. Click Refresh.'}
                </pre>
              </div>
            </div>
          )}

          {/* 3. Manual Hand Action Tester */}
          {workbenchTab === 'hand' && (
            <div className="stack" data-testid="panel-hand">
              <form className="stack" onSubmit={handleFireHand}>
                <div className="grid-2">
                  <div>
                    <label className="field-label" htmlFor="hand-action-select">
                      Action
                    </label>
                    <select
                      id="hand-action-select"
                      className="select mono"
                      value={handAction}
                      onChange={(e) => setHandAction(e.target.value)}
                      data-testid="hand-action-select"
                    >
                      {HAND_ACTIONS.map((a) => (
                        <option key={a} value={a}>
                          {a}
                        </option>
                      ))}
                    </select>
                  </div>
                  <div>
                    <label className="field-label" htmlFor="hand-target-input">
                      Target Label / ID
                    </label>
                    <input
                      id="hand-target-input"
                      className="input"
                      placeholder={selectedElement?.label || 'Target element'}
                      value={handTarget}
                      onChange={(e) => setHandTarget(e.target.value)}
                      data-testid="hand-target-input"
                    />
                  </div>
                </div>

                {handAction === 'type' && (
                  <div>
                    <label className="field-label" htmlFor="hand-text-input">
                      Text to Type
                    </label>
                    <input
                      id="hand-text-input"
                      className="input"
                      placeholder="Enter text…"
                      value={handText}
                      onChange={(e) => setHandText(e.target.value)}
                    />
                  </div>
                )}

                {handAction === 'key' && (
                  <div>
                    <label className="field-label" htmlFor="hand-key-input">
                      Key Combo
                    </label>
                    <input
                      id="hand-key-input"
                      className="input mono"
                      placeholder="Enter, Escape, Ctrl+S…"
                      value={handKey}
                      onChange={(e) => setHandKey(e.target.value)}
                    />
                  </div>
                )}

                {handAction === 'scroll' && (
                  <div>
                    <label className="field-label" htmlFor="hand-scroll-input">
                      Delta Y (negative = down)
                    </label>
                    <input
                      id="hand-scroll-input"
                      className="input mono"
                      type="number"
                      value={handDeltaY}
                      onChange={(e) => setHandDeltaY(Number(e.target.value))}
                    />
                  </div>
                )}

                {handAction === 'drag' && (
                  <div>
                    <label className="field-label" htmlFor="hand-drag-input">
                      Drag To Target
                    </label>
                    <input
                      id="hand-drag-input"
                      className="input"
                      placeholder="Destination element label"
                      value={handToTarget}
                      onChange={(e) => setHandToTarget(e.target.value)}
                    />
                  </div>
                )}

                <label className="row" style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                  <input
                    type="checkbox"
                    checked={handBypassGate}
                    onChange={(e) => setHandBypassGate(e.target.checked)}
                  />
                  Request gate bypass (if permitted by gate mode)
                </label>

                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={loadingHand}
                  data-testid="hand-fire-btn"
                >
                  <Play size={14} />
                  <span>{loadingHand ? 'Executing…' : `Fire ${handAction}`}</span>
                </button>
              </form>

              {handResult && (
                <div className="stack" data-testid="hand-result">
                  <div className="row-wrap">
                    <span
                      className={`badge ${
                        handResult.status === 'Ok' || handResult.ok
                          ? 'badge-strict'
                          : handResult.status === 'NeedsUser'
                            ? 'badge-guarded'
                            : 'badge-risky'
                      }`}
                    >
                      {handResult.status ?? (handResult.ok ? 'Ok' : 'Error')}
                    </span>
                    {handResult.elapsed_ms !== undefined && (
                      <span className="badge mono">{Math.round(handResult.elapsed_ms)}ms</span>
                    )}
                    {handResult.bypassed_gate && (
                      <span className="badge badge-risky">bypassed_gate</span>
                    )}
                  </div>
                  <pre className="code-block">{JSON.stringify(handResult, null, 2)}</pre>
                </div>
              )}
            </div>
          )}

          {/* 4. Sources, Sessions, Test-Set & Visual Memory */}
          {workbenchTab === 'sources' && (
            <div className="stack" data-testid="panel-sources">
              {/* Sessions */}
              <div className="stack">
                <div className="row" style={{ justifyContent: 'space-between' }}>
                  <span className="field-label" style={{ marginBottom: 0 }}>
                    Eye Sessions ({sessions.length})
                  </span>
                  <button type="button" className="btn btn-sm" onClick={fetchSourcesAndMemory}>
                    <RefreshCw size={12} />
                  </button>
                </div>
                <form className="row" onSubmit={handleCreateSession}>
                  <select
                    className="select"
                    style={{ maxWidth: 120 }}
                    value={newSessionMode}
                    onChange={(e) => setNewSessionMode(e.target.value)}
                  >
                    <option value="monitor">monitor</option>
                    <option value="window">window</option>
                    <option value="camera">camera</option>
                    <option value="push">push</option>
                  </select>
                  <input
                    className="input"
                    placeholder="Target / monitor id (optional)"
                    value={newSessionTarget}
                    onChange={(e) => setNewSessionTarget(e.target.value)}
                  />
                  <button type="submit" className="btn btn-sm btn-primary">
                    Create
                  </button>
                </form>

                {sessions.map((s) => {
                  const sid = s.id || s.session_id || '';
                  const isActive = status?.active_session === sid;
                  return (
                    <div key={sid} className="feed-item">
                      <div className="row" style={{ justifyContent: 'space-between' }}>
                        <span className="mono" style={{ fontSize: 12 }}>
                          {sid} {s.mode ? `(${s.mode})` : ''}
                        </span>
                        <div className="row">
                          <button
                            type="button"
                            className={`btn btn-sm ${isActive ? 'btn-primary' : ''}`}
                            onClick={() => handleSelectSession(sid)}
                          >
                            {isActive ? 'Active' : 'Select'}
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm btn-ghost"
                            onClick={() => handleDeleteSession(sid)}
                            aria-label={`Delete session ${sid}`}
                          >
                            <Trash2 size={12} />
                          </button>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>

              {/* Sources */}
              {sources.length > 0 && (
                <div className="stack">
                  <div className="field-label">Detected Sources ({sources.length})</div>
                  <div className="row-wrap">
                    {sources.slice(0, 12).map((src, idx) => (
                      <button
                        key={idx}
                        type="button"
                        className="chip"
                        onClick={() => {
                          setNewSessionMode(src.mode || 'window');
                          setNewSessionTarget(String(src.target || src.title || src.name || src.id || ''));
                        }}
                      >
                        {src.title || src.name || src.id || `Source ${idx + 1}`}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {/* Built-in Test Images */}
              <div className="stack">
                <div className="field-label">Test-Set Image Loader ({testSet.length})</div>
                {testSet.length === 0 ? (
                  <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>
                    No built-in test images reported.
                  </div>
                ) : (
                  <div className="row-wrap">
                    {testSet.map((name) => (
                      <button
                        key={name}
                        type="button"
                        className="chip"
                        onClick={() => handleLoadTestImage(name)}
                      >
                        {name}
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {/* Visual Memory Manager */}
              <div className="stack">
                <div className="field-label">
                  <Bookmark size={11} style={{ verticalAlign: 'middle', marginRight: 4 }} />
                  Visual Memory ({memoryEntries.length})
                </div>
                <form className="row" onSubmit={handleTeachMemory}>
                  <input
                    className="input"
                    placeholder={
                      selectedElement ? 'Label for selected box…' : 'Select a box on canvas first'
                    }
                    value={teachLabel}
                    onChange={(e) => setTeachLabel(e.target.value)}
                  />
                  <input
                    className="input"
                    style={{ maxWidth: 96 }}
                    value={teachRole}
                    onChange={(e) => setTeachRole(e.target.value)}
                    placeholder="Role"
                  />
                  <button
                    type="submit"
                    className="btn btn-sm btn-primary"
                    disabled={!selectedElement}
                  >
                    Teach
                  </button>
                </form>

                {memoryEntries.length === 0 ? (
                  <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>
                    No saved visual memory entries.
                  </div>
                ) : (
                  memoryEntries.map((m) => (
                    <div key={m.label} className="feed-item">
                      <div className="row" style={{ justifyContent: 'space-between' }}>
                        <span>
                          <strong>{m.label}</strong>{' '}
                          {m.role && <span className="badge">{m.role}</span>}
                        </span>
                        <button
                          type="button"
                          className="btn btn-sm btn-ghost"
                          onClick={() => handleDeleteMemory(m.label)}
                          aria-label={`Delete memory ${m.label}`}
                        >
                          <Trash2 size={12} />
                        </button>
                      </div>
                    </div>
                  ))
                )}
              </div>
            </div>
          )}

          {/* 5. LLM Transcript & Hand Audit Log */}
          {workbenchTab === 'llm' && (
            <div className="stack" data-testid="panel-llm">
              <div className="stack">
                <div className="field-label">LLM Step Transcript</div>
                {runs.length === 0 ? (
                  <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>
                    Run a goal in User Mode to inspect prompts, thoughts, and timings here.
                  </div>
                ) : (
                  <>
                    <select
                      className="select"
                      value={selectedRunId}
                      onChange={(e) => setSelectedRunId(e.target.value)}
                    >
                      {runs.map((r) => (
                        <option key={r.run_id} value={r.run_id}>
                          {r.run_id} · {r.goal.slice(0, 48)} ({r.status})
                        </option>
                      ))}
                    </select>

                    {selectedRunDetail?.steps && selectedRunDetail.steps.length > 0 && (
                      <div className="row-wrap">
                        {selectedRunDetail.steps.map((s, idx) => (
                          <button
                            key={s.step}
                            type="button"
                            className={`chip ${idx === selectedStepIdx ? 'active' : ''}`}
                            onClick={() => setSelectedStepIdx(idx)}
                          >
                            Step {s.step}
                          </button>
                        ))}
                      </div>
                    )}

                    {activeStep && (
                      <div className="stack">
                        {activeStep.timings && (
                          <div className="stack" style={{ gap: 4 }}>
                            <div className="row-wrap mono" style={{ fontSize: 11 }}>
                              <span style={{ color: '#22d3ee' }}>
                                eye {Math.round(activeStep.timings.eye_ms ?? 0)}ms
                              </span>
                              <span style={{ color: '#a78bfa' }}>
                                llm {Math.round(activeStep.timings.llm_ms ?? 0)}ms
                              </span>
                              <span style={{ color: '#10b981' }}>
                                hand {Math.round(activeStep.timings.hand_ms ?? 0)}ms
                              </span>
                            </div>
                            <div className="latency-bar">
                              {(() => {
                                const e = activeStep.timings?.eye_ms ?? 0;
                                const l = activeStep.timings?.llm_ms ?? 0;
                                const h = activeStep.timings?.hand_ms ?? 0;
                                const sum = Math.max(1, e + l + h);
                                return (
                                  <>
                                    <div className="latency-seg-eye" style={{ width: `${(e / sum) * 100}%` }} />
                                    <div className="latency-seg-llm" style={{ width: `${(l / sum) * 100}%` }} />
                                    <div className="latency-seg-hand" style={{ width: `${(h / sum) * 100}%` }} />
                                  </>
                                );
                              })()}
                            </div>
                          </div>
                        )}

                        {(activeStep.thought || thinkSplit.think) && (
                          <div>
                            <div className="field-label">Thought / Reasoning</div>
                            <pre className="code-block" style={{ maxHeight: 130 }}>
                              {activeStep.thought || thinkSplit.think}
                            </pre>
                          </div>
                        )}

                        {activeStep.actions && (
                          <div>
                            <div className="field-label">Parsed Action Batch</div>
                            <pre className="code-block" style={{ maxHeight: 140 }}>
                              {JSON.stringify(activeStep.actions, null, 2)}
                            </pre>
                          </div>
                        )}

                        {activeStep.raw_llm && (
                          <div>
                            <div className="field-label">Raw LLM Output</div>
                            <pre className="code-block" style={{ maxHeight: 150 }}>
                              {activeStep.raw_llm}
                            </pre>
                          </div>
                        )}

                        {activeStep.prompt && (
                          <details>
                            <summary className="field-label" style={{ cursor: 'pointer' }}>
                              View Full Prompt
                            </summary>
                            <pre className="code-block" style={{ maxHeight: 200 }}>
                              {activeStep.prompt}
                            </pre>
                          </details>
                        )}
                      </div>
                    )}
                  </>
                )}
              </div>

              {/* Hand Audit Log */}
              <div className="stack">
                <div className="row" style={{ justifyContent: 'space-between' }}>
                  <span className="field-label" style={{ marginBottom: 0 }}>
                    hand_audit.jsonl ({auditEntries.length})
                  </span>
                  <button type="button" className="btn btn-sm" onClick={fetchAudit}>
                    <RefreshCw size={12} /> Refresh
                  </button>
                </div>
                <div className="table-wrap">
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>Time</th>
                        <th>Action</th>
                        <th>Target</th>
                        <th>Status</th>
                        <th>ms</th>
                      </tr>
                    </thead>
                    <tbody>
                      {auditEntries.length === 0 ? (
                        <tr>
                          <td colSpan={5} style={{ color: 'var(--text-muted)' }}>
                            No audit entries yet.
                          </td>
                        </tr>
                      ) : (
                        auditEntries.slice(0, 30).map((a, idx) => (
                          <tr key={idx}>
                            <td className="mono">{formatTimeShort(a.timestamp ?? a.ts)}</td>
                            <td className="mono">{a.action ?? '—'}</td>
                            <td>{a.target ?? '—'}</td>
                            <td>
                              <span
                                className={`badge ${
                                  a.status === 'Ok'
                                    ? 'badge-strict'
                                    : a.status === 'NeedsUser'
                                      ? 'badge-guarded'
                                      : ''
                                }`}
                              >
                                {a.status ?? '—'}
                              </span>
                            </td>
                            <td className="mono">
                              {a.elapsed_ms !== undefined ? Math.round(a.elapsed_ms) : '—'}
                            </td>
                          </tr>
                        ))
                      )}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          )}

          {/* 6. Service Health Panel */}
          {workbenchTab === 'health' && (
            <div className="stack" data-testid="panel-health">
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <div className="card-title">
                  <Activity size={14} color="var(--accent)" />
                  <span>Service Health</span>
                </div>
                <button type="button" className="btn btn-sm" onClick={onRefreshAll}>
                  <RefreshCw size={12} /> Refresh
                </button>
              </div>

              <div className="feed-item">
                <div className="row" style={{ justifyContent: 'space-between' }}>
                  <strong>Eye (sight-server :48721)</strong>
                  <span className={`badge ${status?.eye?.ok ? 'badge-strict' : 'badge-risky'}`}>
                    {status?.eye?.ok ? 'Healthy' : 'Offline'}
                  </span>
                </div>
                {status?.eye?.health && (
                  <pre className="code-block" style={{ maxHeight: 120 }}>
                    {JSON.stringify(status.eye.health, null, 2)}
                  </pre>
                )}
              </div>

              <div className="feed-item">
                <div className="row" style={{ justifyContent: 'space-between' }}>
                  <strong>Hand (sight-hand :48722)</strong>
                  <span className={`badge ${status?.hand?.ok ? 'badge-strict' : 'badge-risky'}`}>
                    {status?.hand?.ok ? 'Healthy' : 'Offline'}
                  </span>
                </div>
                {status?.hand?.health && (
                  <pre className="code-block" style={{ maxHeight: 120 }}>
                    {JSON.stringify(status.hand.health, null, 2)}
                  </pre>
                )}
              </div>

              <div className="feed-item">
                <div className="row" style={{ justifyContent: 'space-between' }}>
                  <strong>LM Studio ({status?.llm?.url ?? '127.0.0.1:1234'})</strong>
                  <span className="badge badge-violet">
                    {status?.llm?.models?.length ?? 0} models
                  </span>
                </div>
                <div className="row-wrap">
                  {(status?.llm?.models ?? []).map((m) => (
                    <span key={m} className="badge mono">
                      {m}
                    </span>
                  ))}
                </div>
              </div>

              <div className="feed-item">
                <div className="field-label">Tailscale & Access URLs</div>
                <div className="stack" style={{ gap: 6 }}>
                  {(status?.tailscale_urls?.length
                    ? status.tailscale_urls
                    : [typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:48720']
                  ).map((url) => (
                    <div key={url} className="row" style={{ justifyContent: 'space-between' }}>
                      <span className="mono" style={{ fontSize: 12, wordBreak: 'break-all' }}>
                        {url}
                      </span>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={async () => {
                          const ok = await copyToClipboard(url);
                          onNotify(ok ? `Copied ${url}` : 'Copy failed');
                        }}
                      >
                        <Copy size={12} /> Copy
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
