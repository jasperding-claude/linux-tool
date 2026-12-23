import { useEffect, useState } from 'react';
import * as api from './api';
import { describeError } from './text';
import type { AppState } from './types';

/** Follows the backend. Older revisions that arrive late are ignored. */
export function useAppState(): { state: AppState | null; failed: boolean } {
  const [state, setState] = useState<AppState | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    const accept = (next: AppState) => {
      if (active) setState((known) => (known && known.revision >= next.revision ? known : next));
    };
    const start = async () => {
      // Subscribe first, so that no change is missed in between.
      stop = await api.onStateChanged(accept);
      if (!active) return stop();
      accept(await api.getState());
    };
    start().catch(() => { if (active) setFailed(true); });
    return () => {
      active = false;
      stop?.();
    };
  }, []);
  return { state, failed };
}

/** The current time, updated every second or, when nothing runs, every half minute. */
export function useNow(fast: boolean): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), fast ? 1000 : 30_000);
    return () => clearInterval(timer);
  }, [fast]);
  return now;
}

/** Runs an action, keeping track of whether it is under way and why it failed. */
export function useAction() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (action: () => Promise<void>): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      await action();
      return true;
    } catch (reason) {
      setError(describeError(reason));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}
