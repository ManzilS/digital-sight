export type AppMode = 'user' | 'dev';
export type ThemeMode = 'dark' | 'light';
export type GateMode = 'strict' | 'guarded' | 'risky' | 'unknown';

export type RunnerState =
  | 'idle'
  | 'running'
  | 'paused'
  | 'needs_approval'
  | 'done'
  | 'stopped'
  | 'error';

export interface ServiceStatus {
  ok: boolean;
  detail?: string;
  health?: Record<string, unknown> | null;
}

export interface LlmStatus {
  ok?: boolean;
  models: string[];
  url?: string;
  detail?: string;
}

export interface RunnerSummary {
  state: RunnerState | string;
  run_id?: string | null;
  goal?: string | null;
  step?: number;
  max_steps?: number;
  model?: string | null;
  error?: string | null;
  started_at?: string | null;
  /** The gated step this run stands still for; only this one can be answered here. */
  approval?: { id: string; detail: string } | null;
}

export interface SystemStatus {
  ok: boolean;
  mock_mode?: boolean;
  tailscale_urls?: string[];
  pin_required?: boolean;
  authenticated?: boolean;
  eye?: ServiceStatus;
  hand?: ServiceStatus;
  llm?: LlmStatus;
  active_session?: string | null;
  runner?: RunnerSummary;
}

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface UiElementState {
  enabled?: boolean;
  checked?: boolean | null;
  focused?: boolean;
  selected?: boolean;
  expanded?: boolean | null;
  [key: string]: unknown;
}

export interface UiElement {
  id: string;
  role: string;
  label?: string | null;
  confidence?: number;
  provenance?: string | string[] | Record<string, unknown>;
  bounds: Rect;
  safe_point?: Point | null;
  state?: UiElementState | null;
  region?: string | null;
  [key: string]: unknown;
}

export interface UiRegion {
  id?: string;
  kind?: string;
  role?: string;
  label?: string | null;
  bounds: Rect;
  [key: string]: unknown;
}

export interface ObservationEnvelope {
  session_id?: string;
  frame_id?: number | string;
  timestamp_ms?: number;
  frame_size?: { width: number; height: number } | [number, number];
  width?: number;
  height?: number;
  elements?: UiElement[];
  regions?: UiRegion[];
  dialogs?: UiRegion[];
  dirty_regions?: Rect[];
  [key: string]: unknown;
}

export interface ObserveResponse {
  observation?: ObservationEnvelope;
  elements?: UiElement[];
  scene_text?: string;
  token_estimate?: number;
  eye_ms?: number;
}

export interface QueryCandidate {
  element?: UiElement;
  id?: string;
  role?: string;
  label?: string;
  score?: number;
  confidence?: number;
  bounds?: Rect;
  safe_point?: Point;
  reason?: string;
  tier?: number | string;
  [key: string]: unknown;
}

export interface EyeQueryResponse {
  status?: string;
  query_status?: string;
  target?: string;
  tier_used?: number | string;
  route_trace?: Array<string | Record<string, unknown>>;
  candidates?: QueryCandidate[];
  matches?: QueryCandidate[];
  best?: QueryCandidate | null;
  elapsed_ms?: number;
  [key: string]: unknown;
}

export interface EyeSource {
  id?: string;
  mode?: string;
  name?: string;
  title?: string;
  monitor_id?: number | string;
  target?: string;
  width?: number;
  height?: number;
  [key: string]: unknown;
}

export interface EyeSession {
  id?: string;
  session_id?: string;
  mode?: string;
  target?: string;
  monitor_id?: number | string;
  created_at?: string;
  [key: string]: unknown;
}

export interface VisualMemoryEntry {
  label: string;
  role?: string;
  bounds?: Rect;
  created_at?: string;
  hits?: number;
  [key: string]: unknown;
}

export interface PendingApproval {
  approval_id?: string;
  id?: string;
  summary?: string;
  approved?: boolean;
  reason?: string;
  action?: string;
  target?: string;
  element?: string;
  created_at?: string;
  expires_at?: string;
  [key: string]: unknown;
}

export interface ActTarget {
  id?: string;
  label?: string;
  role?: string;
  x?: number;
  y?: number;
}

export interface ActRequest {
  do: string;
  target?: ActTarget;
  to_target?: ActTarget;
  text?: string;
  keys?: string;
  delta_y?: number;
  delta_x?: number;
  bypass_gate?: boolean;
  session_id?: string;
  [key: string]: unknown;
}

export interface ActResult {
  status?: string;
  ok?: boolean;
  elapsed_ms?: number;
  point?: Point | [number, number] | null;
  to_point?: Point | [number, number] | null;
  bypassed_gate?: boolean;
  changed_areas?: Rect[] | number;
  approval_id?: string;
  reason?: string;
  error?: string;
  [key: string]: unknown;
}

export interface AuditEntry {
  timestamp?: string;
  ts?: string | number;
  action?: string;
  target?: string;
  status?: string;
  gate_mode?: string;
  bypassed_gate?: boolean;
  elapsed_ms?: number;
  point?: Point | [number, number];
  reason?: string;
  [key: string]: unknown;
}

export interface RunStep {
  step: number;
  timestamp?: string;
  summary?: string;
  status?: string;
  prompt?: string;
  raw_llm?: string;
  thought?: string;
  actions?: Array<Record<string, unknown>>;
  results?: Array<Record<string, unknown>>;
  timings?: {
    eye_ms?: number;
    llm_ms?: number;
    hand_ms?: number;
    total_ms?: number;
  };
  scene_text?: string;
  error?: string;
  [key: string]: unknown;
}

export interface RunRecord {
  run_id: string;
  goal: string;
  model?: string;
  status: string;
  started_at?: string;
  ended_at?: string;
  duration_ms?: number;
  duration_s?: number;
  step_count?: number;
  steps?: RunStep[];
  summary?: string;
  error?: string;
  max_steps?: number;
  [key: string]: unknown;
}

export interface LiveFeedItem {
  id: string;
  type: 'status' | 'step' | 'log' | 'done' | 'error';
  timestamp: string;
  title: string;
  detail?: string;
  step?: number;
  status?: string;
  timings?: RunStep['timings'];
  raw?: Record<string, unknown>;
}
