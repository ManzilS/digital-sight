import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Activity,
  Brain,
  Eye,
  Hand,
  History,
  Layers,
  SlidersHorizontal,
} from 'lucide-react';
import { api, setUnauthorizedHandler } from './api';
import { DevMode, type DevMobileTab } from './components/DevMode';
import { PinModal } from './components/PinModal';
import { TopBar } from './components/TopBar';
import { UserMode, type UserMobileTab } from './components/UserMode';
import type {
  AppMode,
  LiveFeedItem,
  PendingApproval,
  RunRecord,
  SystemStatus,
  ThemeMode,
} from './types';
import { normalizeGateMode } from './utils';

const MODE_KEY = 'cue.ui.mode';
const THEME_KEY = 'cue.ui.theme';

function loadInitialMode(): AppMode {
  try {
    const v = localStorage.getItem(MODE_KEY);
    if (v === 'dev' || v === 'user') return v;
  } catch {
    // ignore
  }
  return 'user';
}

function loadInitialTheme(): ThemeMode {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === 'light' || v === 'dark') return v;
  } catch {
    // ignore
  }
  return 'dark';
}

export function App() {
  const [mode, setMode] = useState<AppMode>(loadInitialMode);
  const [theme, setTheme] = useState<ThemeMode>(loadInitialTheme);
  const [userMobileTab, setUserMobileTab] = useState<UserMobileTab>('control');
  const [devMobileTab, setDevMobileTab] = useState<DevMobileTab>('canvas');

  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [runs, setRuns] = useState<RunRecord[]>([]);
  const [approvals, setApprovals] = useState<PendingApproval[]>([]);
  const [feed, setFeed] = useState<LiveFeedItem[]>([]);
  const [frameNonce, setFrameNonce] = useState(() => Date.now());
  const [sseConnected, setSseConnected] = useState(false);
  const [pinModalOpen, setPinModalOpen] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef<number | null>(null);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 2600);
  }, []);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    try {
      localStorage.setItem(THEME_KEY, theme);
    } catch {
      // ignore
    }
  }, [theme]);

  const handleModeChange = useCallback((next: AppMode) => {
    setMode(next);
    try {
      localStorage.setItem(MODE_KEY, next);
    } catch {
      // ignore
    }
  }, []);

  const refreshFrame = useCallback(() => {
    setFrameNonce(Date.now());
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const st = await api.getStatus();
      setStatus(st);
      if (st.pin_required && st.authenticated === false) {
        setPinModalOpen(true);
        return;
      }
      const [runsRes, appRes] = await Promise.allSettled([
        api.listRuns(),
        api.getHandApprovals(),
      ]);
      if (runsRes.status === 'fulfilled') {
        setRuns(runsRes.value.runs ?? []);
      }
      if (appRes.status === 'fulfilled') {
        const raw = appRes.value;
        if (Array.isArray(raw)) {
          setApprovals(raw);
        } else {
          setApprovals(raw.approvals ?? raw.pending ?? []);
        }
      }
    } catch {
      // handled via unauthorized handler or offline state
    }
  }, []);

  useEffect(() => {
    setUnauthorizedHandler(() => setPinModalOpen(true));
    return () => setUnauthorizedHandler(null);
  }, []);

  useEffect(() => {
    void refreshAll();
    const id = window.setInterval(() => {
      void refreshAll();
    }, 5000);
    return () => window.clearInterval(id);
  }, [refreshAll]);

  // SSE subscription to /api/events
  useEffect(() => {
    if (pinModalOpen) return;
    let es: EventSource | null = null;
    try {
      es = new EventSource('/api/events', { withCredentials: true });
    } catch {
      return;
    }

    const pushFeed = (item: Omit<LiveFeedItem, 'id' | 'timestamp'> & { timestamp?: string }) => {
      setFeed((prev) =>
        [
          {
            ...item,
            id: `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
            timestamp: item.timestamp ?? new Date().toISOString(),
          },
          ...prev,
        ].slice(0, 80)
      );
    };

    const parseData = (ev: MessageEvent): Record<string, unknown> => {
      try {
        return JSON.parse(ev.data) as Record<string, unknown>;
      } catch {
        return { message: String(ev.data) };
      }
    };

    es.onopen = () => setSseConnected(true);
    es.onerror = () => setSseConnected(false);

    es.addEventListener('status', (ev) => {
      const data = parseData(ev as MessageEvent);
      setStatus((prev) =>
        prev
          ? {
              ...prev,
              runner: {
                ...prev.runner,
                state: String(data.state ?? data.status ?? prev.runner?.state ?? 'idle'),
                run_id: (data.run_id as string | undefined) ?? prev.runner?.run_id,
                goal: (data.goal as string | undefined) ?? prev.runner?.goal,
                step: (data.step as number | undefined) ?? prev.runner?.step,
                max_steps: (data.max_steps as number | undefined) ?? prev.runner?.max_steps,
              },
            }
          : prev
      );
    });

    es.addEventListener('step', (ev) => {
      const data = parseData(ev as MessageEvent);
      const summary =
        String(data.summary ?? data.message ?? data.thought ?? 'Executed step').slice(0, 140);
      pushFeed({
        type: 'step',
        step: typeof data.step === 'number' ? data.step : undefined,
        title: summary,
        detail:
          Array.isArray(data.actions) && data.actions.length > 0
            ? data.actions
                .map((a) => {
                  const obj = a as Record<string, unknown>;
                  return `${obj.action ?? obj.type ?? 'act'}${obj.target ? `(${obj.target})` : ''}`;
                })
                .join(' · ')
            : undefined,
        status: data.status ? String(data.status) : undefined,
        timings: data.timings as LiveFeedItem['timings'],
        raw: data,
      });
      refreshFrame();
      void refreshAll();
    });

    es.addEventListener('log', (ev) => {
      const data = parseData(ev as MessageEvent);
      pushFeed({
        type: 'log',
        title: String(data.message ?? data.text ?? 'Log update'),
        detail: data.detail ? String(data.detail) : undefined,
        raw: data,
      });
    });

    es.addEventListener('done', (ev) => {
      const data = parseData(ev as MessageEvent);
      pushFeed({
        type: 'done',
        title: String(data.summary ?? data.message ?? 'Run completed'),
        detail: data.status ? `Final status: ${data.status}` : undefined,
        raw: data,
      });
      refreshFrame();
      void refreshAll();
    });

    es.addEventListener('error', (ev) => {
      if (!(ev instanceof MessageEvent) || !ev.data) return;
      const data = parseData(ev);
      pushFeed({
        type: 'error',
        title: String(data.error ?? data.message ?? 'Run error'),
        raw: data,
      });
      void refreshAll();
    });

    return () => {
      es?.close();
    };
  }, [pinModalOpen, refreshAll, refreshFrame]);

  const gateMode = normalizeGateMode(status?.hand?.health);

  return (
    <div className="app-shell">
      <TopBar
        mode={mode}
        onModeChange={handleModeChange}
        theme={theme}
        onToggleTheme={() => setTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
        status={status}
        gateMode={gateMode}
        sseConnected={sseConnected}
        onNotify={notify}
      />

      <main className="main-content">
        {mode === 'user' ? (
          <UserMode
            status={status}
            feed={feed}
            runs={runs}
            approvals={approvals}
            frameNonce={frameNonce}
            mobileTab={userMobileTab}
            onRefreshFrame={refreshFrame}
            onRefreshAll={refreshAll}
            onNotify={notify}
          />
        ) : (
          <DevMode
            status={status}
            runs={runs}
            frameNonce={frameNonce}
            mobileTab={devMobileTab}
            onRefreshFrame={refreshFrame}
            onRefreshAll={refreshAll}
            onNotify={notify}
            onSwitchMobileTab={setDevMobileTab}
          />
        )}
      </main>

      {/* Mobile Bottom Navigation Bar */}
      <nav className="bottom-nav" aria-label="Mobile Navigation" data-testid="mobile-bottom-nav">
        {mode === 'user' ? (
          <>
            <button
              type="button"
              className={userMobileTab === 'control' ? 'active' : ''}
              onClick={() => setUserMobileTab('control')}
            >
              <SlidersHorizontal size={18} />
              <span>Control</span>
            </button>
            <button
              type="button"
              className={userMobileTab === 'feed' ? 'active' : ''}
              onClick={() => setUserMobileTab('feed')}
            >
              <Activity size={18} />
              <span>Feed{feed.length > 0 ? ` (${feed.length})` : ''}</span>
            </button>
            <button
              type="button"
              className={userMobileTab === 'history' ? 'active' : ''}
              onClick={() => setUserMobileTab('history')}
            >
              <History size={18} />
              <span>History</span>
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className={devMobileTab === 'canvas' ? 'active' : ''}
              onClick={() => setDevMobileTab('canvas')}
            >
              <Layers size={18} />
              <span>Canvas</span>
            </button>
            <button
              type="button"
              className={devMobileTab === 'eye' ? 'active' : ''}
              onClick={() => setDevMobileTab('eye')}
            >
              <Eye size={18} />
              <span>Eye</span>
            </button>
            <button
              type="button"
              className={devMobileTab === 'hand' ? 'active' : ''}
              onClick={() => setDevMobileTab('hand')}
            >
              <Hand size={18} />
              <span>Hand</span>
            </button>
            <button
              type="button"
              className={devMobileTab === 'llm' ? 'active' : ''}
              onClick={() => setDevMobileTab('llm')}
            >
              <Brain size={18} />
              <span>LLM</span>
            </button>
          </>
        )}
      </nav>

      <PinModal
        open={pinModalOpen}
        onUnlocked={() => {
          setPinModalOpen(false);
          notify('Unlocked');
          void refreshAll();
        }}
      />

      {toast && (
        <div className="toast" role="status" aria-live="polite">
          {toast}
        </div>
      )}
    </div>
  );
}
export default App;
