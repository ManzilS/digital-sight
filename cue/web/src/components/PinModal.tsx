import { useState, type FormEvent } from 'react';
import { Lock } from 'lucide-react';
import { api } from '../api';

interface PinModalProps {
  open: boolean;
  onUnlocked: () => void;
}

export function PinModal({ open, onUnlocked }: PinModalProps) {
  const [pin, setPin] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (!open) return null;

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (!pin.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await api.unlockPin(pin.trim());
      setPin('');
      onUnlocked();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Invalid PIN');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="pin-modal-title">
      <div className="modal-card">
        <div className="card-header">
          <div className="card-title" id="pin-modal-title">
            <Lock size={16} />
            <span>Unlock Cue Control Room</span>
          </div>
        </div>
        <form className="card-body stack" onSubmit={handleSubmit}>
          <p style={{ margin: 0, color: 'var(--text-secondary)', fontSize: 13 }}>
            This Cue server is protected with a PIN (shown in the window where Cue was started). Enter it to continue.
          </p>
          <div>
            <label className="field-label" htmlFor="cue-pin-input">
              Access PIN
            </label>
            <input
              id="cue-pin-input"
              className="input mono"
              type="password"
              autoComplete="off"
              autoFocus
              placeholder="Enter PIN"
              value={pin}
              onChange={(e) => setPin(e.target.value)}
            />
          </div>
          {error && (
            <div style={{ color: 'var(--red)', fontSize: 12, fontWeight: 600 }}>{error}</div>
          )}
          <button type="submit" className="btn btn-primary" disabled={busy || !pin.trim()}>
            {busy ? 'Unlocking…' : 'Unlock'}
          </button>
        </form>
      </div>
    </div>
  );
}
