// The banner's desktop-capture controls: the "Whole desktop" switch and, with more than one
// screen and the switch on, the screen picker beside it. Both save at once; the backend
// restarts the recording and says so (the "Recording restarted" toast).

import { useCallback, useEffect, useState } from "react";
import { listMonitors, updateSettings } from "../api";
import { errorMessage } from "../lib/errors";
import { monitorLabel } from "../lib/desktop";
import type { Monitor, Settings } from "../types";

interface Props {
  settings: Settings;
  onSettingsChange: (settings: Settings) => void;
}

/** The picker's value while the stored screen is not connected. */
const MISSING = "__missing__";

export default function DesktopControls({ settings, onSettingsChange }: Props) {
  const on = settings.desktopCapture ?? false;
  const chosen = settings.desktopMonitor ?? null;
  const [monitors, setMonitors] = useState<Monitor[] | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(() => {
    listMonitors().then(
      (m) => setMonitors(m),
      // Without the list there is no picker; the primary screen is recorded.
      () => setMonitors(null),
    );
  }, []);

  // Asked only while the switch is on, and again when the window comes back to the front
  // (a screen may have been plugged in meanwhile).
  useEffect(() => {
    if (!on) return;
    reload();
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [on, reload]);

  async function save(change: Partial<Settings>) {
    setSaving(true);
    setError(null);
    try {
      onSettingsChange(await updateSettings({ ...settings, ...change }));
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  }

  const showPicker = on && monitors !== null && monitors.length > 1;
  const primary = monitors?.find((m) => m.primary) ?? monitors?.[0];
  const chosenConnected = chosen === null || (monitors?.some((m) => m.id === chosen) ?? false);
  const pickerValue = chosen === null ? (primary?.id ?? "") : chosenConnected ? chosen : MISSING;

  return (
    <div className="ow-desktop">
      <label className="ow-desktop-switch" data-tip="Record a whole screen, game or no game">
        <input
          type="checkbox"
          role="switch"
          className="ow-switch"
          checked={on}
          disabled={saving}
          aria-busy={saving || undefined}
          onChange={(e) => void save({ desktopCapture: e.target.checked })}
        />
        <span>Whole desktop</span>
      </label>
      {showPicker && (
        <select
          className="ow-input ow-desktop-screen"
          aria-label="Screen to record"
          value={pickerValue}
          disabled={saving}
          onChange={(e) => {
            if (e.target.value !== MISSING) void save({ desktopMonitor: e.target.value });
          }}
        >
          {!chosenConnected && (
            <option value={MISSING} disabled>
              Chosen screen (not connected)
            </option>
          )}
          {monitors.map((m) => (
            <option key={m.id} value={m.id}>
              {monitorLabel(m)}
            </option>
          ))}
        </select>
      )}
      {error && (
        <p className="ow-error ow-desktop-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
