import { useEffect, useState } from 'react';
import * as api from './api';
import { describeError } from './text';
import type { AppState, History, MachineState } from './types';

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

/** Keep deletion markers so late events and the initial snapshot cannot revive a machine. */
export function useMachines() {
  const [known, setKnown] = useState(new Map<string, MachineState>());
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    const accept = (next: MachineState) => {
      if (active) setKnown((all) => {
        const old = all.get(next.id);
        if (old && (old.removed || old.revision >= next.revision)) return all;
        return new Map(all).set(next.id, next);
      });
    };
    const start = async () => {
      stop = await api.onMachineChanged(accept);
      if (!active) return stop();
      (await api.getMachines()).forEach(accept);
      if (active) setLoading(false);
    };
    start().catch(() => { if (active) setFailed(true); });
    return () => {
      active = false;
      stop?.();
    };
  }, []);
  return { loading, failed, machines: [...known.values()].filter((m) => !m.removed) };
}

/** Refresh only while this range is visible. */
export function useHistory(id: string, hours: number) {
  const [data, setData] = useState<{ history: History; from: number; to: number } | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let latest = 0;
    const refresh = async () => {
      const sequence = ++latest;
      const to = Date.now();
      const from = to - hours * 3600_000;
      try {
        const history = await api.getMachineHistory(id, from, to, 360);
        if (latest !== sequence) return;
        setData({ history, from, to });
        setFailed(false);
      } catch {
        if (latest === sequence) setFailed(true);
      }
    };
    setData(null);
    setFailed(false);
    void refresh();
    const timer = setInterval(refresh, 10_000);
    return () => {
      latest++;
      clearInterval(timer);
    };
  }, [id, hours]);
  return { data, failed };
}
