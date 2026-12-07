import {
  Copy,
  Eye,
  Moon,
  Shield,
  SlidersHorizontal,
  Sun,
  Terminal,
  Wifi,
  WifiOff,
} from 'lucide-react';
import type { AppMode, GateMode, SystemStatus, ThemeMode } from '../types';
import { copyToClipboard } from '../utils';

interface TopBarProps {
  mode: AppMode;
  onModeChange: (mode: AppMode) => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
  status: SystemStatus | null;
  gateMode: GateMode;
  sseConnected: boolean;
  onNotify: (msg: string) => void;
}

export function TopBar({
  mode,
  onModeChange,
  theme,
  onToggleTheme,
  status,
  gateMode,
  sseConnected,
  onNotify,
}: TopBarProps) {
  const healthy = Boolean(status?.ok && (status.eye?.ok ?? true) && (status.hand?.ok ?? true));
  const degraded = Boolean(status?.ok && !healthy);
  const dotClass = !status ? 'err' : healthy ? 'ok' : degraded ? 'warn' : 'err';
  const tailscaleUrl =
    status?.tailscale_urls?.[0] ||
    (typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:48720');

  async function handleCopyUrl() {
    const ok = await copyToClipboard(tailscaleUrl);
    onNotify(ok ? `Copied ${tailscaleUrl}` : 'Could not copy URL');
  }

  return (
    <header className="topbar">
      <div className="topbar-left">
        <div className="brand">
          <div className="brand-mark" aria-hidden="true">
            <Eye size={16} strokeWidth={2.5} />
          </div>
          <div>
            <div className="brand-title">Cue</div>
            <div className="brand-sub hide-xs">AgentDigitalSight</div>
          </div>
        </div>

        <div className="segmented" role="tablist" aria-label="Interface Mode">
          <button
            type="button"
            role="tab"
            aria-selected={mode === 'user'}
            className={mode === 'user' ? 'active' : ''}
            onClick={() => onModeChange('user')}
            data-testid="mode-user-btn"
          >
            <SlidersHorizontal size={13} />
            <span>User</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={mode === 'dev'}
            className={mode === 'dev' ? 'active' : ''}
            onClick={() => onModeChange('dev')}
            data-testid="mode-dev-btn"
          >
            <Terminal size={13} />
            <span>Dev</span>
          </button>
        </div>
      </div>

      <div className="topbar-right">
        {status?.mock_mode && (
          <span className="badge badge-violet hide-xs" title="Running in CUE_MOCK=1 simulator">
            MOCK
          </span>
        )}

        <span
          className={`badge ${
            gateMode === 'strict'
              ? 'badge-strict'
              : gateMode === 'guarded'
                ? 'badge-guarded'
                : gateMode === 'risky'
                  ? 'badge-risky'
                  : ''
          }`}
          title={`Hand Gate Mode: ${gateMode}`}
          data-testid="gate-mode-badge"
        >
          <Shield size={11} />
          <span>{gateMode}</span>
        </span>

        <span
          className="badge"
          title={`Backend: ${status?.ok ? 'Online' : 'Offline'} · SSE: ${sseConnected ? 'Connected' : 'Reconnecting'}`}
          data-testid="connection-health"
        >
          <span className={`status-dot ${dotClass}`} />
          {sseConnected ? <Wifi size={11} className="hide-xs" /> : <WifiOff size={11} className="hide-xs" />}
          <span className="hide-xs">{status?.ok ? 'Live' : 'Offline'}</span>
        </span>

        <button
          type="button"
          className="btn btn-sm"
          onClick={handleCopyUrl}
          title={`Copy Tailscale URL (${tailscaleUrl})`}
          aria-label="Copy Tailscale URL"
          data-testid="copy-tailscale-btn"
        >
          <Copy size={13} />
          <span className="hide-xs">Tailscale</span>
        </button>

        <button
          type="button"
          className="btn btn-icon btn-sm"
          onClick={onToggleTheme}
          title={`Switch to ${theme === 'dark' ? 'light' : 'dark'} theme`}
          aria-label="Toggle theme"
        >
          {theme === 'dark' ? <Sun size={14} /> : <Moon size={14} />}
        </button>
      </div>
    </header>
  );
}
