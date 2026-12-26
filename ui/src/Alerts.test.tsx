import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import * as api from './api';
import { App } from './App';
import { appState, history, machine } from './fixtures';
import type { Alert } from './types';

vi.mock('./api');
const backend = vi.mocked(api);
let push: (alerts: Alert[]) => void;
const since = new Date(2026, 0, 1, 9, 5).getTime();
const disk: Alert = { machine_id: 'm1', kind: 'disk_full', mount: '/<b>', since };

beforeEach(() => {
  vi.resetAllMocks();
  backend.listAvailableRepos.mockResolvedValue({ repos: [], truncated: false });
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 0, 1, 10, 0));
  backend.getState.mockResolvedValue(appState());
  backend.onStateChanged.mockResolvedValue(vi.fn());
  backend.onMachineChanged.mockResolvedValue(vi.fn());
  backend.getMachines.mockResolvedValue([machine(), machine({ id: 'm2', name: 'Other' })]);
  backend.getMachineHistory.mockResolvedValue(history());
  backend.onJobLinksChanged.mockResolvedValue(vi.fn());
  backend.getJobLinks.mockResolvedValue([]);
  backend.getAlerts.mockResolvedValue([disk]);
  backend.onAlertsChanged.mockImplementation(async (listener) => {
    push = listener;
    return vi.fn<() => void>();
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const click = async (name: string | RegExp) => {
  await act(async () => { fireEvent.click(screen.getByRole('button', { name })); });
};

async function show() {
  await act(async () => { render(<App />); });
  await click('机器');
}

it('shows current problems and when they began, in the list and in the details', async () => {
  await show();
  const card = screen.getByRole('button', { name: /Linux CI/ });
  expect(card).toHaveTextContent('磁盘将满：/<b> · 09:05 开始');
  expect(screen.getByRole('button', { name: /Other/ })).not.toHaveTextContent('⚠');
  await click(/Linux CI/);
  expect(screen.getByText(/磁盘将满/)).toBeVisible();

  act(() => push([
    { machine_id: 'm1', kind: 'memory_low', since },
    { machine_id: 'm1', kind: 'offline', since: since - 86_400_000 },
    { machine_id: 'm1', kind: 'runner_stopped', directory: '/ci', name: null, since },
    { machine_id: 'm2', kind: 'runner_stopped', directory: '/ci', name: 'other', since },
  ]));
  expect(screen.queryByText(/磁盘将满/)).toBeNull();
  expect(screen.getByText(/内存不足/)).toBeVisible();
  expect(screen.getByText(/机器失联 · 2025\/12\/31 09:05 开始/)).toBeVisible();
  expect(screen.getByText(/runner 已停止：\/ci/)).toBeVisible();
  expect(screen.queryByText(/other/)).toBeNull();
  act(() => push([]));
  expect(screen.queryByText(/⚠/)).toBeNull();
});

it('keeps an event that arrives before the initial list', async () => {
  let answer!: (alerts: Alert[]) => void;
  backend.getAlerts.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
  await show();
  await act(async () => { push([]); answer([disk]); });
  expect(screen.queryByText(/⚠/)).toBeNull();
});

it('changes one alert setting at a time, with or without a token', async () => {
  const state = appState();
  state.monitor.auth = { state: 'missing' };
  backend.getState.mockResolvedValue(state);
  await show();
  const options = within(screen.getByRole('region', { name: '机器告警' }));
  expect(options.getByText(/退出后不会告警/)).toBeVisible();
  fireEvent.click(options.getByRole('checkbox', { name: /机器失联/ }));
  expect(backend.updateSettings).toHaveBeenLastCalledWith({
    ...state.settings, alerts: { ...state.settings.alerts, offline: false },
  });
  const percent = options.getByRole('combobox', { name: /磁盘使用率/ });
  expect(percent).toHaveValue('90');
  expect(within(percent).getAllByRole('option').map((o) => o.textContent)).toEqual(
    Array.from({ length: 50 }, (_, i) => `${i + 50}%`),
  );
  fireEvent.change(percent, { target: { value: '80' } });
  expect(backend.updateSettings).toHaveBeenLastCalledWith({
    ...state.settings, alerts: { ...state.settings.alerts, disk_percent: 80 },
  });
});
