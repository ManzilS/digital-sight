import { useEffect, useMemo, useState, type FormEvent } from 'react';
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  Clock,
  Expand,
  History,
  OctagonX,
  Pause,
  Play,
  Plus,
  RefreshCw,
  Send,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { api } from '../api';
import type {
  LiveFeedItem,
  PendingApproval,
  RunRecord,
  RunnerState,
  SystemStatus,
} from '../types';
import {
  formatDuration,
  formatRunnerStateLabel,
  formatTimeShort,
  normalizeRunnerState,
} from '../utils';

export type UserMobileTab = 'control' | 'feed' | 'history';

interface UserModeProps {
  status: SystemStatus | null;
  feed: LiveFeedItem[];
  runs: RunRecord[];
  approvals: PendingApproval[];
  frameNonce: number;
  mobileTab: UserMobileTab;
  onRefreshFrame: () => void;
  onRefreshAll: () => void;
  onNotify: (msg: string) => void;
}

const DEFAULT_PRESETS = [
  'Dismiss the popup dialog and click Continue',
  'Fill out the login form and click Sign In',
  'Open Settings and enable Dark Mode',
  'Close all open modal dialogs',
];

const PRESETS_KEY = 'cue.user.presets.v1';

function loadPresets(): string[] {
  try {
    const raw = localStorage.getItem(PRESETS_KEY);
    if (!raw) return DEFAULT_PRESETS;
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed) && parsed.length > 0) return parsed.map(String);
  } catch {
    // ignore
  }
  return DEFAULT_PRESETS;
}

export function UserMode({
  status,
  feed,
  runs,
  approvals,
  frameNonce,
  mobileTab,
  onRefreshFrame,
  onRefreshAll,
  onNotify,
}: UserModeProps) {
  const [goal, setGoal] = useState('');
  const [selectedModel, setSelectedModel] = useState('');
  const [maxSteps, setMaxSteps] = useState(12);
  const [presets, setPresets] = useState<string[]>(loadPresets);
  const [editingPresets, setEditingPresets] = useState(false);
  const [newPreset, setNewPreset] = useState('');
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [lightboxOpen, setLightboxOpen] = useState(false);
  const [inspectedRun, setInspectedRun] = useState<RunRecord | null>(null);
  const [loadingRunDetail, setLoadingRunDetail] = useState(false);

  const models = useMemo(() => {
    const list = status?.llm?.models ?? [];
    return list.length > 0 ? list : ['local-model'];
  }, [status?.llm?.models]);

  useEffect(() => {
    if (!selectedModel || !models.includes(selectedModel)) {
      setSelectedModel(models[0]);
    }
  }, [models, selectedModel]);

  useEffect(() => {
    try {
      localStorage.setItem(PRESETS_KEY, JSON.stringify(presets));
    } catch {
      // ignore
    }
  }, [presets]);

  const runnerState: RunnerState = normalizeRunnerState(status?.runner?.state);
  const isRunning = runnerState === 'running';
  const isPaused = runnerState === 'paused';
  const isActive = isRunning || isPaused || runnerState === 'needs_approval';
  const effectiveState: RunnerState =
    approvals.length > 0 && isActive ? 'needs_approval' : runnerState;
  const waitingFor = status?.runner?.approval?.id ?? null;
  const [answering, setAnswering] = useState(false);

  const answerApproval = async (id: string, approve: boolean) => {
    setAnswering(true);
    try {
      await api.answerApproval(id, approve);
      onNotify(approve ? 'Allowed once' : 'Refused, the run ends here');
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'The answer did not get through');
    } finally {
      setAnswering(false);
      await onRefreshAll();
    }
  };

  const frameSrc = api.frameUrl(status?.active_session, frameNonce);

  async function handleStartRun(e?: FormEvent) {
    e?.preventDefault();
    const trimmed = goal.trim();
    if (!trimmed) {
      onNotify('Enter a goal first');
      return;
    }
    setBusyAction('run');
    try {
      await api.startRun({
        goal: trimmed,
        model: selectedModel || models[0],
        max_steps: maxSteps,
      });
      onNotify('Goal started');
      onRefreshAll();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Failed to start run');
    } finally {
      setBusyAction(null);
    }
  }

  async function handlePauseResume() {
    setBusyAction('pause');
    try {
      if (isPaused) {
        await api.resumeRun();
        onNotify('Run resumed');
      } else {
        await api.pauseRun();
        onNotify('Run paused');
      }
      onRefreshAll();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Pause/Resume failed');
    } finally {
      setBusyAction(null);
    }
  }

  async function handleStop() {
    setBusyAction('stop');
    try {
      await api.stopRun();
      onNotify('Emergency stop sent');
      onRefreshAll();
    } catch (err) {
      onNotify(err instanceof Error ? err.message : 'Stop failed');
    } finally {
      setBusyAction(null);
    }
  }

  async function handleInspectRun(run: RunRecord) {
    setInspectedRun(run);
    setLoadingRunDetail(true);
    try {
      const full = await api.getRun(run.run_id);
      setInspectedRun(full);
    } catch {
      // keep summary record
    } finally {
      setLoadingRunDetail(false);
    }
  }

  function handleAddPreset() {
    const val = newPreset.trim();
    if (!val) return;
    setPresets((prev) => [val, ...prev.filter((p) => p !== val)]);
    setNewPreset('');
  }

  function handleRemovePreset(val: string) {
    setPresets((prev) => prev.filter((p) => p !== val));
  }

  const showControl = mobileTab === 'control';
  const showFeed = mobileTab === 'feed';
  const showHistory = mobileTab === 'history';

  return (
    <div className="user-grid" data-testid="user-mode-view">
      {/* Left Column: Composer + Emergency + Approvals + History (Desktop) */}
      <div className="stack">
        {/* Goal Composer */}
        <section className={`card ${showControl ? '' : 'desktop-only'}`}>
          <div className="card-header">
            <div className="card-title">
              <Sparkles size={15} color="var(--accent)" />
              <span>Goal Composer</span>
            </div>
            <span className={`status-pill ${effectiveState}`} data-testid="runner-status-pill">
              <span
                className={`status-dot ${
                  effectiveState === 'running'
                    ? 'ok pulse'
                    : effectiveState === 'done'
                      ? 'ok'
                      : effectiveState === 'paused' || effectiveState === 'needs_approval'
                        ? 'warn'
                        : effectiveState === 'error' || effectiveState === 'stopped'
                          ? 'err'
                          : ''
                }`}
                style={effectiveState === 'idle' ? { background: 'var(--text-muted)' } : undefined}
              />
              {formatRunnerStateLabel(effectiveState)}
              {typeof status?.runner?.step === 'number' && isActive && (
                <span className="mono" style={{ opacity: 0.85 }}>
                  · {status.runner.step}/{status.runner.max_steps ?? maxSteps}
                </span>
              )}
            </span>
          </div>

          <form className="card-body stack" onSubmit={handleStartRun}>
            <div>
              <label className="field-label" htmlFor="goal-input">
                What should Cue do?
              </label>
              <textarea
                id="goal-input"
                className="textarea"
                placeholder="Describe your task in plain English… e.g. Dismiss the confirmation popup and save the document"
                value={goal}
                onChange={(e) => setGoal(e.target.value)}
                rows={3}
                data-testid="goal-input"
              />
            </div>

            {/* Quick Preset Chips */}
            <div className="stack" style={{ gap: 6 }}>
              <div className="row" style={{ justifyContent: 'space-between' }}>
                <span className="field-label" style={{ marginBottom: 0 }}>
                  Quick Presets
                </span>
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  onClick={() => setEditingPresets((v) => !v)}
                >
                  {editingPresets ? 'Done' : 'Edit'}
                </button>
              </div>
              <div className="row-wrap">
                {presets.map((p) => (
                  <span key={p} className="chip" style={{ paddingRight: editingPresets ? 6 : 10 }}>
                    <button
                      type="button"
                      style={{
                        border: 'none',
                        background: 'transparent',
                        padding: 0,
                        textAlign: 'left',
                        color: 'inherit',
                      }}
                      onClick={() => setGoal(p)}
                    >
                      {p}
                    </button>
                    {editingPresets && (
                      <button
                        type="button"
                        aria-label={`Remove preset ${p}`}
                        style={{
                          border: 'none',
                          background: 'transparent',
                          padding: 2,
                          color: 'var(--red)',
                          display: 'inline-flex',
                        }}
                        onClick={() => handleRemovePreset(p)}
                      >
                        <Trash2 size={12} />
                      </button>
                    )}
                  </span>
                ))}
              </div>
              {editingPresets && (
                <div className="row">
                  <input
                    className="input"
                    placeholder="Add custom preset…"
                    value={newPreset}
                    onChange={(e) => setNewPreset(e.target.value)}
                  />
                  <button type="button" className="btn btn-sm" onClick={handleAddPreset}>
                    <Plus size={14} /> Add
                  </button>
                </div>
              )}
            </div>

            {/* Model Selector + Max Steps */}
            <div className="grid-2">
              <div>
                <label className="field-label" htmlFor="model-select">
                  LM Studio Model
                </label>
                <select
                  id="model-select"
                  className="select"
                  value={selectedModel}
                  onChange={(e) => setSelectedModel(e.target.value)}
                  data-testid="model-select"
                >
                  {models.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>
              </div>
              <div>
                <label className="field-label" htmlFor="max-steps-input">
                  Max Steps
                </label>
                <input
                  id="max-steps-input"
                  className="input mono"
                  type="number"
                  min={1}
                  max={50}
                  value={maxSteps}
                  onChange={(e) => setMaxSteps(Math.max(1, Number(e.target.value) || 12))}
                />
              </div>
            </div>

            <button
              type="submit"
              className="btn btn-primary"
              style={{ minHeight: 44, fontSize: 14 }}
              disabled={busyAction === 'run' || isRunning}
              data-testid="run-goal-btn"
            >
              <Send size={15} />
              <span>{busyAction === 'run' ? 'Starting…' : 'Run Goal'}</span>
            </button>
          </form>
        </section>

        {/* Emergency & Pause Controls */}
        <section className={`card ${showControl ? '' : 'desktop-only'}`}>
          <div className="card-header">
            <div className="card-title">
              <AlertTriangle size={15} color="var(--amber)" />
              <span>Operator Controls</span>
            </div>
            {status?.runner?.goal && isActive && (
              <span
                style={{
                  fontSize: 11,
                  color: 'var(--text-secondary)',
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                  maxWidth: 180,
                }}
                title={status.runner.goal}
              >
                {status.runner.goal}
              </span>
            )}
          </div>
          <div className="card-body">
            <div className="emergency-bar">
              <button
                type="button"
                className="btn btn-amber"
                onClick={handlePauseResume}
                disabled={busyAction === 'pause' || (!isRunning && !isPaused)}
                data-testid="pause-resume-btn"
              >
                {isPaused ? <Play size={16} /> : <Pause size={16} />}
                <span>{isPaused ? 'Resume' : 'Pause'}</span>
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={handleStop}
                disabled={busyAction === 'stop'}
                data-testid="emergency-stop-btn"
              >
                <OctagonX size={16} />
                <span>STOP</span>
              </button>
            </div>
          </div>
        </section>

        {/* Pending Approvals */}
        {(approvals.length > 0 || effectiveState === 'needs_approval') && (
          <section className={`card ${showControl || showFeed ? '' : 'desktop-only'}`}>
            <div className="card-header">
              <div className="card-title">
                <AlertTriangle size={15} color="var(--amber)" />
                <span>Pending Approvals ({approvals.length})</span>
              </div>
              <span className="badge badge-guarded">NeedsUser</span>
            </div>
            <div className="card-body stack">
              {approvals.length === 0 ? (
                <div style={{ color: 'var(--text-secondary)', fontSize: 12 }}>
                  {status?.runner?.approval?.detail ?? 'A step needs your yes.'}
                </div>
              ) : (
                approvals.map((a, idx) => (
                  <div className="approval-card" key={a.approval_id ?? a.id ?? idx}>
                    <div className="row" style={{ justifyContent: 'space-between' }}>
                      <strong style={{ fontSize: 13 }}>
                        {a.action ? `${a.action} → ` : ''}
                        {a.target ?? a.element ?? 'Protected action'}
                      </strong>
                      <span className="mono" style={{ fontSize: 11, color: 'var(--amber)' }}>
                        {a.approval_id ?? a.id ?? `#${idx + 1}`}
                      </span>
                    </div>
                    {(a.reason ?? a.summary) && (
                      <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>{a.reason ?? a.summary}</div>
                    )}
                    {waitingFor && waitingFor === (a.approval_id ?? a.id) ? (
                      <div className="row" style={{ gap: 8, marginTop: 4 }}>
                        <button
                          type="button"
                          className="btn btn-primary"
                          style={{ flex: 1, minHeight: 44 }}
                          disabled={answering}
                          onClick={() => void answerApproval(waitingFor, true)}
                          data-testid="approval-allow-btn"
                        >
                          Allow once
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger"
                          style={{ flex: 1, minHeight: 44 }}
                          disabled={answering}
                          onClick={() => void answerApproval(waitingFor, false)}
                          data-testid="approval-refuse-btn"
                        >
                          Refuse
                        </button>
                      </div>
                    ) : (
                      <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                        Not from a run started here. Answer it at the hand&apos;s console.
                      </div>
                    )}
                  </div>
                ))
              )}
            </div>
          </section>
        )}

        {/* Run History */}
        <section className={`card ${showHistory ? '' : 'desktop-only'}`} data-testid="run-history-card">
          <div className="card-header">
            <div className="card-title">
              <History size={15} color="var(--violet)" />
              <span>Run History</span>
            </div>
            <span className="badge">{runs.length}</span>
          </div>
          <div className="card-body stack" style={{ maxHeight: 340, overflowY: 'auto' }}>
            {runs.length === 0 ? (
              <div style={{ color: 'var(--text-muted)', fontSize: 12.5 }}>
                No runs recorded yet. Submit a goal above to begin.
              </div>
            ) : (
              runs.map((r) => {
                const st = normalizeRunnerState(r.status);
                const stepCount = r.step_count ?? r.steps?.length ?? 0;
                return (
                  <button
                    key={r.run_id}
                    type="button"
                    className="feed-item"
                    style={{ textAlign: 'left', width: '100%' }}
                    onClick={() => handleInspectRun(r)}
                    data-testid="run-history-item"
                  >
                    <div className="row" style={{ justifyContent: 'space-between', width: '100%' }}>
                      <strong
                        style={{
                          fontSize: 13,
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                        }}
                      >
                        {r.goal}
                      </strong>
                      <span className={`status-pill ${st}`} style={{ fontSize: 10.5, padding: '2px 7px' }}>
                        {formatRunnerStateLabel(st)}
                      </span>
                    </div>
                    <div
                      className="row"
                      style={{
                        justifyContent: 'space-between',
                        fontSize: 11.5,
                        color: 'var(--text-muted)',
                        width: '100%',
                      }}
                    >
                      <span>
                        {stepCount} step{stepCount === 1 ? '' : 's'} ·{' '}
                        {formatDuration(r.duration_ms, r.duration_s)}
                      </span>
                      <span className="mono">{formatTimeShort(r.started_at)}</span>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </section>
      </div>

      {/* Right Column: Live Screen Preview + Real-Time Step Feed */}
      <div className="stack">
        {/* Live Screen Preview */}
        <section className={`card ${showControl ? '' : 'desktop-only'}`}>
          <div className="card-header">
            <div className="card-title">
              <Activity size={15} color="var(--accent)" />
              <span>Live Screen</span>
            </div>
            <div className="row">
              <button
                type="button"
                className="btn btn-sm"
                onClick={onRefreshFrame}
                title="Refresh screen frame"
              >
                <RefreshCw size={13} />
                <span>Refresh</span>
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => setLightboxOpen(true)}
                title="Expand fullscreen"
              >
                <Expand size={13} />
              </button>
            </div>
          </div>
          <div className="card-body">
            <div
              className="preview-frame-wrap"
              onClick={() => setLightboxOpen(true)}
              role="button"
              tabIndex={0}
              onKeyDown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') setLightboxOpen(true);
              }}
              aria-label="Expand live screen preview"
            >
              <img src={frameSrc} alt="Live target screen" />
              <span className="preview-overlay-btn">
                <Expand size={12} /> Tap to expand
              </span>
            </div>
          </div>
        </section>

        {/* Real-time SSE Step Feed */}
        <section className={`card ${showFeed ? '' : 'desktop-only'}`} data-testid="step-feed-card">
          <div className="card-header">
            <div className="card-title">
              <CheckCircle2 size={15} color="var(--green)" />
              <span>Live Step Feed</span>
            </div>
            <span className="badge mono">{feed.length} events</span>
          </div>
          <div className="card-body">
            {feed.length === 0 ? (
              <div style={{ color: 'var(--text-muted)', fontSize: 12.5 }}>
                Real-time step updates from <code className="mono">/api/events</code> will appear
                here as soon as Cue runs a goal.
              </div>
            ) : (
              <div className="feed-list">
                {feed.map((item) => (
                  <div
                    key={item.id}
                    className={`feed-item ${
                      item.type === 'error' ? 'error' : item.type === 'done' ? 'done' : ''
                    }`}
                    data-testid="step-feed-item"
                  >
                    <div className="row" style={{ justifyContent: 'space-between' }}>
                      <strong style={{ fontSize: 13 }}>
                        {item.step !== undefined ? `Step ${item.step}: ` : ''}
                        {item.title}
                      </strong>
                      <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        {formatTimeShort(item.timestamp)}
                      </span>
                    </div>
                    {item.detail && (
                      <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                        {item.detail}
                      </div>
                    )}
                    {item.timings && (
                      <div className="row-wrap mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        {item.timings.eye_ms !== undefined && <span>eye {Math.round(item.timings.eye_ms)}ms</span>}
                        {item.timings.llm_ms !== undefined && <span>llm {Math.round(item.timings.llm_ms)}ms</span>}
                        {item.timings.hand_ms !== undefined && <span>hand {Math.round(item.timings.hand_ms)}ms</span>}
                      </div>
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>
        </section>
      </div>

      {/* Fullscreen Preview Lightbox */}
      {lightboxOpen && (
        <div
          className="modal-backdrop"
          onClick={() => setLightboxOpen(false)}
          role="dialog"
          aria-modal="true"
          aria-label="Fullscreen screen preview"
        >
          <div className="stack" style={{ alignItems: 'center' }} onClick={(e) => e.stopPropagation()}>
            <div className="row" style={{ justifyContent: 'flex-end', width: '100%' }}>
              <button type="button" className="btn btn-sm" onClick={onRefreshFrame}>
                <RefreshCw size={13} /> Refresh
              </button>
              <button type="button" className="btn btn-sm" onClick={() => setLightboxOpen(false)}>
                <X size={14} /> Close
              </button>
            </div>
            <img className="lightbox-img" src={frameSrc} alt="Fullscreen live screen" />
          </div>
        </div>
      )}

      {/* Run History Detail Modal */}
      {inspectedRun && (
        <div
          className="modal-backdrop"
          onClick={() => setInspectedRun(null)}
          role="dialog"
          aria-modal="true"
          aria-label="Run summary"
        >
          <div className="modal-card wide" onClick={(e) => e.stopPropagation()}>
            <div className="card-header">
              <div className="card-title">
                <Clock size={15} color="var(--accent)" />
                <span>Run Summary · {inspectedRun.run_id}</span>
              </div>
              <button type="button" className="btn btn-icon btn-sm" onClick={() => setInspectedRun(null)}>
                <X size={14} />
              </button>
            </div>
            <div className="card-body stack">
              <div>
                <div className="field-label">Goal</div>
                <div style={{ fontWeight: 600 }}>{inspectedRun.goal}</div>
              </div>
              <div className="row-wrap">
                <span className={`status-pill ${normalizeRunnerState(inspectedRun.status)}`}>
                  {formatRunnerStateLabel(normalizeRunnerState(inspectedRun.status))}
                </span>
                {inspectedRun.model && <span className="badge mono">{inspectedRun.model}</span>}
                <span className="badge">
                  {formatDuration(inspectedRun.duration_ms, inspectedRun.duration_s)}
                </span>
              </div>
              {inspectedRun.error && (
                <div style={{ color: 'var(--red)', fontSize: 12.5 }}>{inspectedRun.error}</div>
              )}
              <div>
                <div className="field-label">
                  Steps ({inspectedRun.steps?.length ?? inspectedRun.step_count ?? 0})
                </div>
                {loadingRunDetail ? (
                  <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>Loading full trace…</div>
                ) : inspectedRun.steps && inspectedRun.steps.length > 0 ? (
                  <div className="stack">
                    {inspectedRun.steps.map((s) => (
                      <div key={s.step} className="feed-item">
                        <div className="row" style={{ justifyContent: 'space-between' }}>
                          <strong>
                            Step {s.step}: {s.summary || s.thought?.slice(0, 80) || 'Action executed'}
                          </strong>
                          {s.status && <span className="badge">{s.status}</span>}
                        </div>
                        {s.actions && s.actions.length > 0 && (
                          <pre className="code-block" style={{ maxHeight: 120 }}>
                            {JSON.stringify(s.actions, null, 2)}
                          </pre>
                        )}
                      </div>
                    ))}
                  </div>
                ) : (
                  <div style={{ color: 'var(--text-muted)', fontSize: 12 }}>
                    No step details recorded for this run.
                  </div>
                )}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
