import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import * as api from './api';
import { App } from './App';
import { appState, history, job, machine, point, pull, repo, run } from './fixtures';
import type { Job, JobLink, MachineState } from './types';

vi.mock('./api');
const backend = vi.mocked(api);
const link: JobLink = {
  repo: repo('tools').repo, target: { pr: 7 }, job_id: 50, kind: 'matched', directory: '/srv/ci',
  machine_id: 'm1', reverse: true, stale: false,
};
let update: (m: MachineState) => void;
let links: (items: JobLink[]) => void;
const time = (ago: number) => new Date(Date.now() - ago).toISOString();

beforeEach(() => {
  vi.resetAllMocks();
  backend.onAlertsChanged.mockResolvedValue(vi.fn());
  backend.getAlerts.mockResolvedValue([]);
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-01-01T00:01:00Z'));
  backend.onStateChanged.mockResolvedValue(vi.fn());
  backend.onMachineChanged.mockImplementation(async (accept) => {
    update = accept;
    return vi.fn<() => void>();
  });
  backend.onJobLinksChanged.mockImplementation(async (accept) => {
    links = accept;
    return vi.fn<() => void>();
  });
  backend.getJobLinks.mockResolvedValue([link]);
  backend.getMachines.mockResolvedValue([machine({ clock_offset_ms: 43000 })]);
  const data = history([point(30000), point(20000), point(10000)]);
  const points = [30000, 10000].map((ago) => ({
    time: Date.now() - ago, cpu: { avg: ago / 10000, max: 4 }, memory_max: 2 ** 22, state: null,
  }));
  data.runners = [
    { directory: '/other', name: 'ci-1', points: [] },
    { directory: '/srv/ci', name: null, points },
  ];
  backend.getMachineHistory.mockResolvedValue(data);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

async function show(values: Partial<Job> = {}) {
  const pr = pull({ runs: [run({ jobs: [job(values)] })] });
  backend.getState.mockResolvedValue(appState([repo('tools', { prs: [pr] }), repo('second')]));
  await act(async () => { render(<App />); });
}

async function click(name: string | RegExp) {
  const button = screen.getByRole('button', { name });
  await act(async () => { fireEvent.click(button); });
  return button;
}

it('pads both ends on desktop time and follows running jobs', async () => {
  await show({ started_at: '2026-01-01T08:00:00+08:00' });
  expect(backend.getMachineHistory).not.toHaveBeenCalled();
  await click(/Fix login/);
  const now = Date.now();
  expect(backend.getMachineHistory).toHaveBeenCalledWith('m1', now - 70000, now + 10000, 360);
  expect(screen.getByText(/当前 CPU 1.0 核/)).toBeVisible();
  await act(async () => vi.advanceTimersByTimeAsync(10000));
  expect(backend.getMachineHistory).toHaveBeenLastCalledWith('m1', now - 70000, now + 20000, 360);
});

it('draws at exactly thirty seconds using completion and the linked directory', async () => {
  await show({ started_at: time(40000), completed_at: time(10000), status: 'passed' });
  await click(/Fix login/);
  expect(backend.getMachineHistory).not.toHaveBeenCalled();
  await click(/build/);
  expect(backend.getMachineHistory).toHaveBeenCalledWith('m1', Date.now() - 50000, Date.now(), 360);
  expect(screen.getAllByRole('img')).toHaveLength(4);
  const cpu = screen.getByRole('img', { name: 'job CPU 历史曲线' });
  expect(cpu).toHaveAccessibleDescription(/平均 2.0 核.*最高 4.0 核/);
  expect(cpu.querySelectorAll('circle')).toHaveLength(2);
  expect(cpu.querySelector('polyline')).toBeNull();
  expect(screen.getByRole('img', { name: '整机 CPU 历史曲线' })).toHaveAccessibleDescription(/平均 1.0 核.*最高 3.0 核/);
  expect(screen.getByRole('img', { name: '整机内存 历史曲线' })).toHaveAccessibleDescription(/最高 2 GiB/);
  const memory = screen.getByRole('img', { name: /job 内存/ });
  expect(memory).toHaveAccessibleDescription(/最高 4 MiB/);
  expect(memory).not.toHaveAccessibleDescription(/平均/);
  fireEvent.focus(memory);
  expect(screen.getByText('内存 最高 4 MiB')).toBeVisible();
  fireEvent.focus(cpu);
  fireEvent.keyDown(cpu, { key: 'ArrowLeft' });
  expect(screen.getByText('CPU 平均 3.0 核 · 最高 4.0 核')).toBeVisible();
});

it('shows only summaries below thirty seconds before padding', async () => {
  await show({ started_at: time(29999) });
  await click(/Fix login/);
  expect(screen.queryByRole('img')).toBeNull();
  expect(screen.getByText('最高 4 MiB')).toBeVisible();
  expect(screen.getByText('平均 2.0 核')).toBeVisible();
});

it('explains the retention limit and keeps partial data', async () => {
  await show({ started_at: time(86400001) });
  await click(/Fix login/);
  expect(screen.getByText(/超出 24 小时/)).toBeVisible();
  expect(screen.getByText('最高 4 MiB')).toBeVisible();
});

it('reports a missing prefix online without guessing a restart', async () => {
  await show();
  await click(/Fix login/);
  expect(screen.getByText(/开始早于.*最早/)).toBeVisible();
  expect(screen.queryByText(/重启/)).toBeNull();
  expect(screen.getByText('最高 4 MiB')).toBeVisible();
});

it('labels disconnected matches and retains cached history', async () => {
  await show();
  act(() => {
    update(machine({ revision: 2, connection: { status: 'connecting' } }));
    links([{ ...link, stale: true }]);
  });
  expect(screen.getByRole('button', { name: /Linux CI · 数据已过期/ })).toBeVisible();
  await click(/Fix login/);
  expect(screen.getByText(/机器已断线/)).toBeVisible();
  expect(screen.getByText('最高 4 MiB')).toBeVisible();
});

it('jumps both ways and returns to the original list, runner and disclosure', async () => {
  await show();
  await click(/octo\/tools(?! #)/);
  const row = await click('build · Linux CI');
  await click('6 小时');
  const runner = await click('octo/tools #7 · build');
  expect(screen.getByRole('heading', { name: 'Fix login' })).toBeVisible();
  await click(/返回机器/);
  expect(runner).toHaveFocus();
  expect(screen.getByRole('button', { name: '6 小时' })).toHaveAttribute('aria-pressed', 'true');
  await click(/返回 PR/);
  expect(row).toHaveFocus();
  expect(screen.getByRole('button', { name: /octo\/tools(?! #)/ })).toHaveAttribute('aria-current', 'true');
  await click(/Fix login/);
  await click(/build/);
  const detail = await click('Linux CI');
  expect(screen.getByRole('heading', { name: 'Linux CI' })).toBeVisible();
  await click(/返回 PR/);
  expect(detail).toHaveFocus();
  expect(screen.getByRole('button', { name: /build/ })).toHaveAttribute('aria-expanded', 'false');
});

it('drops removed destinations even before links refresh', async () => {
  await show();
  await click(/Fix login/);
  await click('Linux CI');
  act(() => update(machine({ revision: 2, removed: true })));
  expect(screen.getByText('还没有监控任何机器')).toBeVisible();
  await click(/返回 PR/);
  expect(screen.queryByRole('button', { name: 'Linux CI' })).toBeNull();
  expect(screen.queryByRole('img')).toBeNull();
  expect(screen.getByRole('heading', { name: 'Fix login' })).toBeVisible();
});

it('shows ambiguity without a link and clears it when unmatched', async () => {
  await show();
  act(() => links([{ ...link, kind: 'ambiguous', count: 2 }]));
  expect(screen.getByText(/无法确定（2 个候选）/)).toBeVisible();
  await click(/Fix login/);
  expect(screen.getByText(/无法确定/)).toBeVisible();
  expect(backend.getMachineHistory).not.toHaveBeenCalled();
  act(() => links([]));
  expect(screen.queryByText(/无法确定|Linux CI/)).toBeNull();
});

it('navigates from Actions to a machine and back through the running job', async () => {
  backend.getJobLinks.mockResolvedValue([{ ...link, target: { action: 5 } }]);
  const action = run({ display_title: 'Nightly', event: 'schedule', run_number: 12, jobs: [job()] });
  backend.getState.mockResolvedValue(appState([repo('tools', { actions: [action] })]));
  await act(async () => { render(<App />); });
  await click('Actions');
  await click(/Nightly.*定时任务/);
  expect(screen.getByText(/当前 CPU 1.0 核/)).toBeVisible();
  const machineButton = await click('Linux CI');
  const jobButton = await click('octo/tools Actions #12 · build');
  expect(screen.getByRole('heading', { name: 'Nightly' })).toBeVisible();
  expect(backend.openDetail).toHaveBeenLastCalledWith(link.repo, { action: 5 });
  await click(/返回机器/);
  expect(jobButton).toHaveFocus();
  await click(/返回 Actions/);
  expect(machineButton).toHaveFocus();
});
