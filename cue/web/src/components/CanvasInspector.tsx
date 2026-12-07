import { useState } from 'react';
import {
  BookmarkPlus,
  Crosshair,
  Hand,
  Layers,
  RefreshCw,
} from 'lucide-react';
import type {
  EyeQueryResponse,
  ObserveResponse,
  QueryCandidate,
  UiElement,
} from '../types';
import {
  extractDirtyRegions,
  extractElements,
  extractFrameSize,
  extractRegions,
  getCandidateBounds,
  getCandidateLabel,
  getRoleColor,
} from '../utils';

interface CanvasInspectorProps {
  frameUrl: string;
  observation: ObserveResponse | null;
  queryResult: EyeQueryResponse | null;
  selectedElement: UiElement | null;
  onSelectElement: (el: UiElement | null) => void;
  onRefreshObserve: () => void;
  onSendToHand: (el: UiElement) => void;
  onTeachMemory: (el: UiElement) => void;
  loading: boolean;
}

export function CanvasInspector({
  frameUrl,
  observation,
  queryResult,
  selectedElement,
  onSelectElement,
  onRefreshObserve,
  onSendToHand,
  onTeachMemory,
  loading,
}: CanvasInspectorProps) {
  const [showElements, setShowElements] = useState(true);
  const [showRegions, setShowRegions] = useState(true);
  const [showDirty, setShowDirty] = useState(true);
  const [showSafePoints, setShowSafePoints] = useState(true);
  const [showQueryMatches, setShowQueryMatches] = useState(true);
  const [naturalSize, setNaturalSize] = useState<{ width: number; height: number }>({
    width: 1180,
    height: 860,
  });

  const elements = extractElements(observation);
  const regions = extractRegions(observation);
  const dirtyRegions = extractDirtyRegions(observation);
  const frameSize = extractFrameSize(observation, naturalSize);

  const queryCandidates: QueryCandidate[] = [
    ...(queryResult?.candidates ?? []),
    ...(queryResult?.matches ?? []),
  ];
  if (queryCandidates.length === 0 && queryResult?.best) {
    queryCandidates.push(queryResult.best);
  }

  return (
    <div className="stack">
      <section className="card" data-testid="canvas-inspector-card">
        <div className="card-header">
          <div className="card-title">
            <Layers size={15} color="var(--accent)" />
            <span>Interactive Canvas Inspector</span>
          </div>
          <div className="row">
            <span className="badge mono">
              {elements.length} el · {frameSize.width}×{frameSize.height}
            </span>
            <button
              type="button"
              className="btn btn-sm"
              onClick={onRefreshObserve}
              disabled={loading}
              data-testid="refresh-observe-btn"
            >
              <RefreshCw size={13} />
              <span>Observe</span>
            </button>
          </div>
        </div>

        <div className="card-body stack">
          {/* Overlay Toggle Switches */}
          <div className="row-wrap" role="group" aria-label="Canvas Overlay Toggles">
            <button
              type="button"
              className={`chip ${showElements ? 'active' : ''}`}
              onClick={() => setShowElements((v) => !v)}
              data-testid="toggle-elements"
            >
              Elements ({elements.length})
            </button>
            <button
              type="button"
              className={`chip ${showRegions ? 'active' : ''}`}
              onClick={() => setShowRegions((v) => !v)}
              data-testid="toggle-regions"
            >
              Regions/Dialogs ({regions.length})
            </button>
            <button
              type="button"
              className={`chip ${showDirty ? 'active' : ''}`}
              onClick={() => setShowDirty((v) => !v)}
              data-testid="toggle-dirty"
            >
              Dirty ({dirtyRegions.length})
            </button>
            <button
              type="button"
              className={`chip ${showSafePoints ? 'active' : ''}`}
              onClick={() => setShowSafePoints((v) => !v)}
              data-testid="toggle-safe-points"
            >
              Safe Points
            </button>
            <button
              type="button"
              className={`chip ${showQueryMatches ? 'active' : ''}`}
              onClick={() => setShowQueryMatches((v) => !v)}
              data-testid="toggle-query-matches"
            >
              Query Matches ({queryCandidates.length})
            </button>
          </div>

          {/* Image + Synchronized SVG Overlay */}
          <div className="canvas-stage">
            <img
              src={frameUrl}
              alt="Eye live frame"
              onLoad={(e) => {
                const img = e.currentTarget;
                if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                  setNaturalSize({ width: img.naturalWidth, height: img.naturalHeight });
                }
              }}
            />

            <svg
              className="canvas-svg"
              viewBox={`0 0 ${frameSize.width} ${frameSize.height}`}
              preserveAspectRatio="none"
              data-testid="canvas-svg-overlay"
            >
              {/* Dirty Regions */}
              {showDirty &&
                dirtyRegions.map((r, i) => (
                  <rect
                    key={`dirty-${i}`}
                    x={r.x}
                    y={r.y}
                    width={r.width}
                    height={r.height}
                    fill="rgba(244, 63, 94, 0.08)"
                    stroke="#f43f5e"
                    strokeWidth={2}
                    strokeDasharray="6 4"
                  />
                ))}

              {/* Regions / Dialogs */}
              {showRegions &&
                regions.map((reg, i) => {
                  const b = reg.bounds;
                  if (!b) return null;
                  return (
                    <g key={`reg-${reg.id ?? i}`}>
                      <rect
                        x={b.x}
                        y={b.y}
                        width={b.width}
                        height={b.height}
                        fill="rgba(245, 158, 11, 0.06)"
                        stroke="#f59e0b"
                        strokeWidth={2.5}
                        strokeDasharray="8 4"
                      />
                      <text
                        x={b.x + 6}
                        y={Math.max(16, b.y + 16)}
                        fill="#fbbf24"
                        fontSize={13}
                        fontWeight={700}
                        fontFamily="monospace"
                      >
                        {reg.kind || reg.role || 'Region'}
                        {reg.label ? `: ${reg.label}` : ''}
                      </text>
                    </g>
                  );
                })}

              {/* Elements */}
              {showElements &&
                elements.map((el) => {
                  const b = el.bounds;
                  if (!b) return null;
                  const color = getRoleColor(el.role);
                  const isSel = selectedElement?.id === el.id;
                  return (
                    <g
                      key={el.id}
                      onClick={(e) => {
                        e.stopPropagation();
                        onSelectElement(el);
                      }}
                      data-testid="canvas-element-box"
                      data-element-id={el.id}
                    >
                      <rect
                        className="canvas-box"
                        x={b.x}
                        y={b.y}
                        width={b.width}
                        height={b.height}
                        fill={color}
                        fillOpacity={isSel ? 0.28 : 0.09}
                        stroke={isSel ? '#ffffff' : color}
                        strokeWidth={isSel ? 3.5 : 2}
                        rx={3}
                      />
                      {showSafePoints && el.safe_point && (
                        <circle
                          cx={el.safe_point.x}
                          cy={el.safe_point.y}
                          r={isSel ? 5 : 3.5}
                          fill="#ffffff"
                          stroke={color}
                          strokeWidth={2}
                        />
                      )}
                    </g>
                  );
                })}

              {/* Query Matches */}
              {showQueryMatches &&
                queryCandidates.map((cand, idx) => {
                  const b = getCandidateBounds(cand);
                  if (!b) return null;
                  return (
                    <g key={`qmatch-${idx}`}>
                      <rect
                        x={b.x - 2}
                        y={b.y - 2}
                        width={b.width + 4}
                        height={b.height + 4}
                        fill="rgba(16, 185, 129, 0.16)"
                        stroke="#10b981"
                        strokeWidth={3.5}
                        rx={4}
                      />
                      <text
                        x={b.x + 4}
                        y={Math.max(15, b.y - 6)}
                        fill="#34d399"
                        fontSize={13}
                        fontWeight={700}
                        fontFamily="monospace"
                      >
                        #{idx + 1} {getCandidateLabel(cand)}
                      </text>
                    </g>
                  );
                })}
            </svg>
          </div>

          {/* Role Color Legend */}
          <div className="row-wrap" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
            {['Button', 'TextBox', 'Dialog', 'Dropdown', 'Checkbox', 'Icon', 'Text'].map((role) => (
              <span key={role} className="row" style={{ gap: 4 }}>
                <span
                  style={{
                    width: 8,
                    height: 8,
                    borderRadius: 2,
                    background: getRoleColor(role),
                    display: 'inline-block',
                  }}
                />
                {role}
              </span>
            ))}
          </div>
        </div>
      </section>

      {/* Selected Element Inspector */}
      <section className="card" data-testid="element-inspector-card">
        <div className="card-header">
          <div className="card-title">
            <Crosshair size={15} color="var(--accent)" />
            <span>
              {selectedElement
                ? `${selectedElement.role}${selectedElement.label ? ` · "${selectedElement.label}"` : ''}`
                : 'Selected Element JSON'}
            </span>
          </div>
          {selectedElement && (
            <div className="row">
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => onSendToHand(selectedElement)}
              >
                <Hand size={12} /> Hand
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => onTeachMemory(selectedElement)}
              >
                <BookmarkPlus size={12} /> Teach
              </button>
            </div>
          )}
        </div>
        <div className="card-body">
          {selectedElement ? (
            <pre className="code-block" data-testid="selected-element-json">
              {JSON.stringify(selectedElement, null, 2)}
            </pre>
          ) : (
            <div style={{ color: 'var(--text-muted)', fontSize: 12.5 }}>
              Click or tap any bounding box on the canvas above to inspect its full{' '}
              <code className="mono">UiElement</code> JSON.
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
