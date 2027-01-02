import type {
  ActRequest,
  ActResult,
  AuditEntry,
  EyeQueryResponse,
  ObserveResponse,
  PendingApproval,
  RunRecord,
  SystemStatus,
  VisualMemoryEntry,
} from './types';

export class ApiError extends Error {
  status: number;
  body: unknown;

  constructor(message: string, status: number, body?: unknown) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.body = body;
  }
}

let onUnauthorized: (() => void) | null = null;

export function setUnauthorizedHandler(fn: (() => void) | null) {
  onUnauthorized = fn;
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  if (init?.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }

  const res = await fetch(path, {
    credentials: 'include',
    ...init,
    headers,
  });

  // A wrong PIN on the unlock call itself is reported below with the server's message.
  if (res.status === 401 && path !== '/api/auth/unlock') {
    onUnauthorized?.();
    throw new ApiError('PIN unlock required', 401);
  }

  const text = await res.text();
  let data: unknown = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = text;
    }
  }

  if (!res.ok) {
    const msg =
      typeof data === 'object' && data !== null && 'detail' in data
        ? String((data as { detail: unknown }).detail)
        : typeof data === 'object' && data !== null && 'error' in data
          ? String((data as { error: unknown }).error)
          : `HTTP ${res.status}`;
    throw new ApiError(msg, res.status, data);
  }

  return data as T;
}

export const api = {
  getStatus: () => request<SystemStatus>('/api/status'),

  unlockPin: (pin: string) =>
    request<{ ok: boolean }>('/api/auth/unlock', {
      method: 'POST',
      body: JSON.stringify({ pin }),
    }),

  logout: () => request<{ ok: boolean }>('/api/auth/logout', { method: 'POST' }),

  // Eye
  getEyeSources: () => request<unknown>('/api/eye/sources'),
  getEyeTestSet: () => request<unknown>('/api/eye/test-set'),
  getEyeSessions: () => request<unknown>('/api/eye/sessions'),

  createEyeSession: (payload: { mode: string; target?: string; monitor_id?: number | string }) =>
    request<unknown>('/api/eye/sessions', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  selectEyeSession: (session_id: string) =>
    request<unknown>('/api/eye/session/select', {
      method: 'POST',
      body: JSON.stringify({ session_id }),
    }),

  deleteEyeSession: (sessionId: string) =>
    request<unknown>(`/api/eye/sessions/${encodeURIComponent(sessionId)}`, {
      method: 'DELETE',
    }),

  observeEye: (opts?: { session_id?: string | null; include_coords?: boolean }) => {
    const params = new URLSearchParams();
    if (opts?.session_id) params.set('session_id', opts.session_id);
    if (opts?.include_coords !== undefined) {
      params.set('include_coords', opts.include_coords ? '1' : '0');
    }
    const qs = params.toString();
    return request<ObserveResponse>(`/api/eye/observe${qs ? `?${qs}` : ''}`);
  },

  frameUrl: (sessionId?: string | null, cacheBust?: number) => {
    const params = new URLSearchParams();
    if (sessionId) params.set('session_id', sessionId);
    if (cacheBust !== undefined) params.set('t', String(cacheBust));
    const qs = params.toString();
    return `/api/eye/frame.jpg${qs ? `?${qs}` : ''}`;
  },

  queryEye: (payload: {
    target: string;
    role_hint?: string;
    max_tier?: number;
    min_confidence?: number;
    session_id?: string | null;
  }) =>
    request<EyeQueryResponse>('/api/eye/query', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  loadTestImage: (payload: { name: string; session_id?: string | null }) =>
    request<unknown>('/api/eye/test-image', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  getEyeMemory: () => request<{ entries?: VisualMemoryEntry[]; items?: VisualMemoryEntry[] } | VisualMemoryEntry[]>('/api/eye/memory'),

  teachEyeMemory: (payload: {
    label: string;
    bounds: { x: number; y: number; width: number; height: number };
    role?: string;
    session_id?: string | null;
  }) =>
    request<unknown>('/api/eye/memory/teach', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  deleteEyeMemory: (label: string) =>
    request<unknown>(`/api/eye/memory/${encodeURIComponent(label)}`, {
      method: 'DELETE',
    }),

  // Hand
  getHandHealth: () => request<Record<string, unknown>>('/api/hand/health'),
  getHandApprovals: () =>
    request<{ approvals?: PendingApproval[]; pending?: PendingApproval[] } | PendingApproval[]>(
      '/api/hand/approvals'
    ),
  answerApproval: (id: string, approve: boolean) =>
    request<{ id: string; approved: boolean }>(`/api/hand/approvals/${encodeURIComponent(id)}`, {
      method: 'POST',
      body: JSON.stringify({ approve }),
    }),
  actHand: (payload: ActRequest) =>
    request<ActResult>('/api/hand/act', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  getHandAudit: (limit = 100) =>
    request<{ entries: AuditEntry[] }>(`/api/hand/audit?limit=${limit}`),

  // Runs
  startRun: (payload: {
    goal: string;
    model: string;
    max_steps?: number;
    max_tokens?: number;
    window?: string;
  }) =>
    request<{ run_id: string; status: string }>('/api/runs', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  listRuns: () => request<{ runs: RunRecord[] }>('/api/runs'),
  getRun: (runId: string) => request<RunRecord>(`/api/runs/${encodeURIComponent(runId)}`),
  pauseRun: () => request<unknown>('/api/runs/pause', { method: 'POST' }),
  resumeRun: () => request<unknown>('/api/runs/resume', { method: 'POST' }),
  stopRun: () => request<unknown>('/api/runs/stop', { method: 'POST' }),
};
