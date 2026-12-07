import type { GateMode, ObserveResponse, QueryCandidate, Rect, RunnerState, UiElement, UiRegion } from './types';

export const ROLE_COLORS: Record<string, string> = {
  Button: '#22d3ee',
  TextBox: '#a78bfa',
  Dialog: '#f59e0b',
  Dropdown: '#34d399',
  Checkbox: '#fb7185',
  Radio: '#f472b6',
  Toggle: '#2dd4bf',
  Icon: '#60a5fa',
  Link: '#38bdf8',
  Tab: '#c084fc',
  MenuItem: '#fbbf24',
  Slider: '#f97316',
  Text: '#94a3b8',
  Window: '#e2e8f0',
};

export function getRoleColor(role?: string | null): string {
  if (!role) return '#94a3b8';
  return ROLE_COLORS[role] ?? '#38bdf8';
}

export function normalizeGateMode(health?: Record<string, unknown> | null): GateMode {
  const raw = String(health?.gate_mode ?? health?.gate ?? '').toLowerCase();
  if (raw === 'strict' || raw === 'guarded' || raw === 'risky') return raw;
  return 'unknown';
}

export function normalizeRunnerState(raw?: string | null): RunnerState {
  const s = (raw ?? 'idle').toLowerCase().replace(/[\s-]+/g, '_');
  switch (s) {
    case 'running':
    case 'active':
      return 'running';
    case 'paused':
      return 'paused';
    case 'needs_approval':
    case 'needs_user':
    case 'needsuser':
      return 'needs_approval';
    case 'done':
    case 'completed':
    case 'succeeded':
      return 'done';
    case 'stopped':
    case 'cancelled':
    case 'aborted':
      return 'stopped';
    case 'error':
    case 'failed':
      return 'error';
    default:
      return 'idle';
  }
}

export function formatRunnerStateLabel(state: RunnerState): string {
  switch (state) {
    case 'idle':
      return 'Idle';
    case 'running':
      return 'Running';
    case 'paused':
      return 'Paused';
    case 'needs_approval':
      return 'Needs Approval';
    case 'done':
      return 'Done';
    case 'stopped':
      return 'Stopped';
    case 'error':
      return 'Error';
  }
}

export function extractElements(obs?: ObserveResponse | null): UiElement[] {
  if (!obs) return [];
  if (Array.isArray(obs.elements) && obs.elements.length > 0) return obs.elements;
  if (Array.isArray(obs.observation?.elements)) return obs.observation.elements;
  return [];
}

export function extractRegions(obs?: ObserveResponse | null): UiRegion[] {
  const env = obs?.observation;
  if (!env) return [];
  const out: UiRegion[] = [];
  if (Array.isArray(env.regions)) out.push(...env.regions);
  if (Array.isArray(env.dialogs)) out.push(...env.dialogs);
  return out;
}

export function extractDirtyRegions(obs?: ObserveResponse | null): Rect[] {
  const env = obs?.observation;
  if (!env || !Array.isArray(env.dirty_regions)) return [];
  return env.dirty_regions;
}

export function extractFrameSize(
  obs?: ObserveResponse | null,
  fallback?: { width: number; height: number }
): { width: number; height: number } {
  const env = obs?.observation;
  if (env) {
    if (Array.isArray(env.frame_size) && env.frame_size.length >= 2) {
      const [w, h] = env.frame_size;
      if (w > 0 && h > 0) return { width: w, height: h };
    } else if (
      env.frame_size &&
      typeof env.frame_size === 'object' &&
      'width' in env.frame_size &&
      'height' in env.frame_size
    ) {
      const { width, height } = env.frame_size;
      if (width > 0 && height > 0) return { width, height };
    }
    if (env.width && env.height && env.width > 0 && env.height > 0) {
      return { width: env.width, height: env.height };
    }
  }
  if (fallback && fallback.width > 0 && fallback.height > 0) return fallback;
  return { width: 1180, height: 860 };
}

export function getCandidateBounds(c: QueryCandidate): Rect | null {
  if (c.bounds) return c.bounds;
  if (c.element?.bounds) return c.element.bounds;
  return null;
}

export function getCandidateLabel(c: QueryCandidate): string {
  return c.label || c.element?.label || c.id || c.element?.id || 'Candidate';
}

export function getCandidateRole(c: QueryCandidate): string {
  return c.role || c.element?.role || 'Unknown';
}

export function getCandidateScore(c: QueryCandidate): number | undefined {
  if (typeof c.score === 'number') return c.score;
  if (typeof c.confidence === 'number') return c.confidence;
  if (typeof c.element?.confidence === 'number') return c.element.confidence;
  return undefined;
}

export function formatDuration(ms?: number, sec?: number): string {
  const totalMs = typeof ms === 'number' ? ms : typeof sec === 'number' ? sec * 1000 : undefined;
  if (totalMs === undefined || Number.isNaN(totalMs)) return '—';
  if (totalMs < 1000) return `${Math.round(totalMs)}ms`;
  const s = totalMs / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  const m = Math.floor(s / 60);
  const rem = Math.round(s % 60);
  return `${m}m ${rem}s`;
}

export function formatTimeShort(ts?: string | number): string {
  if (!ts) return '';
  const d = typeof ts === 'number' ? new Date(ts > 1e12 ? ts : ts * 1000) : new Date(ts);
  if (Number.isNaN(d.getTime())) return String(ts);
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // fallback below
  }
  try {
    const el = document.createElement('textarea');
    el.value = text;
    el.style.position = 'fixed';
    el.style.opacity = '0';
    document.body.appendChild(el);
    el.focus();
    el.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}

export function splitThinkTags(raw?: string | null): { think: string; answer: string } {
  if (!raw) return { think: '', answer: '' };
  const match = raw.match(/<think>([\s\S]*?)<\/think>/i);
  if (!match) return { think: '', answer: raw };
  const think = match[1].trim();
  const answer = raw.replace(match[0], '').trim();
  return { think, answer };
}
