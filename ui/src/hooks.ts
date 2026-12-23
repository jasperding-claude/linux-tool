import { useEffect, useState } from 'react';
import * as api from './api';
import { describeError } from './text';
import type { AppState, History, JobLink, MachineState } from './types';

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
export function useHistory(id: string, range: number | { start: number; end?: number }) {
  const hours = typeof range === 'number' ? range : undefined;
  const start = typeof range === 'number' ? undefined : range.start;
  const end = typeof range === 'number' ? undefined : range.end;
  const [data, setData] = useState<{ history: History; from: number; to: number } | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let latest = 0;
    const refresh = async () => {
      const sequence = ++latest;
      const now = Date.now();
      const to = start === undefined ? now : (end ?? now) + 10_000;
      const from = hours === undefined ? start! - 10_000 : now - hours * 3600_000;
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
  }, [id, hours, start, end]);
  return { data, failed };
}

/** Follows a list that is always replaced as a whole. Late initial data does not undo an event. */
function useList<T>(
  get: () => Promise<T[]>, subscribe: (listener: (items: T[]) => void) => Promise<() => void>,
) {
  const [items, setItems] = useState<T[]>([]);
  useEffect(() => {
    let active = true;
    let received = false;
    let stop: (() => void) | undefined;
    const start = async () => {
      stop = await subscribe((next) => {
        received = true;
        if (active) setItems(next);
      });
      if (!active) return stop();
      const initial = await get();
      if (active && !received) setItems(initial);
    };
    // Without the list the pages still work, they only show less.
    void start().catch(() => undefined);
    return () => {
      active = false;
      stop?.();
    };
  }, [get, subscribe]);
  return items;
}

export const useJobLinks = () => useList(api.getJobLinks, api.onJobLinksChanged);
export const useAlerts = () => useList(api.getAlerts, api.onAlertsChanged);
