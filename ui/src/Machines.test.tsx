import '@testing-library/jest-dom/vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { App } from './App';
import * as api from './api';
import { appState, history, machine, point, runner, sample } from './fixtures';
import type { Containers, History, MachineState, Reason } from './types';

vi.mock('./api');
const backend = vi.mocked(api);
let push: (m: MachineState) => void;

beforeEach(() => {
  vi.resetAllMocks();
  backend.listAvailableRepos.mockResolvedValue({ repos: [], truncated: false });
  backend.onAlertsChanged.mockResolvedValue(vi.fn());
  backend.getAlerts.mockResolvedValue([]);
  backend.onJobLinksChanged.mockResolvedValue(vi.fn());
  backend.getJobLinks.mockResolvedValue([]);
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-01-01T00:00:00Z'));
  backend.getState.mockResolvedValue(appState());
  backend.onStateChanged.mockResolvedValue(vi.fn());
  backend.onMachineChanged.mockImplementation(async (listener) => {
    push = listener;
    return vi.fn<() => void>();
  });
  backend.getMachines.mockResolvedValue([machine()]);
  backend.getMachineHistory.mockResolvedValue(history());
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const click = async (name: string | RegExp) => {
  await act(async () => { fireEvent.click(screen.getByRole('button', { name })); });
};

async function list() {
  await act(async () => { render(<App />); });
  await click('机器');
}

async function detail(values: Partial<MachineState> = {}) {
  backend.getMachines.mockResolvedValue([machine(values)]);
  await list();
  await click(/Linux CI/);
}

it('adds a machine without a token, shows connection progress and confirms removal', async () => {
  const state = appState();
  state.monitor.auth = { state: 'missing' };
  backend.getState.mockResolvedValue(state);
  backend.getMachines.mockResolvedValue([]);
  backend.addMachine.mockResolvedValue('m1');
  await list();
  expect(screen.getByText('还没有监控任何机器')).toBeVisible();
  await click('添加机器');
  expect(screen.getByText('sudo ./install.sh ./pr-monitor-agent --user <SSH 用户>')).toBeVisible();
  expect(screen.getByText('ssh <目标>')).toBeVisible();
  fireEvent.change(screen.getByLabelText('SSH 目标'), { target: { value: 'ci@linux' } });
  await click('保存');
  expect(backend.addMachine).toHaveBeenCalledWith('', 'ci@linux');
  act(() => push(machine({ connection: { status: 'connecting' }, hello: null, sample: null })));
  expect(screen.getByText('连接中')).toBeVisible();
  await click('修改');
  fireEvent.change(screen.getByLabelText(/名称/), { target: { value: 'new' } });
  await click('保存');
  expect(backend.updateMachine).toHaveBeenCalledWith('m1', 'new', 'ci@linux');
  await click('移除');
  await click('取消');
  expect(backend.removeMachine).not.toHaveBeenCalled();
  await click('移除');
  await click('确认移除');
  expect(backend.removeMachine).toHaveBeenCalledWith('m1');
});

it('shows connected resources, fullest disk and runner totals', async () => {
  await list();
  const row = screen.getByRole('button', { name: /Linux CI/ });
  for (const text of ['已连接', 'CPU 2.3 / 8 核', '内存 2 GiB / 16 GiB', '最满磁盘 /ci 75%', '1 个执行中']) {
    expect(row).toHaveTextContent(text);
  }
  await click(/Linux CI/);
  expect(screen.getByText(/接收 1 MiB\/s/)).toBeVisible();
  expect(screen.getByText(/\/ 20%/)).toBeVisible();
  expect(screen.getByText('内存合计 约 1 GiB')).toBeVisible();
  expect(screen.getByText(/job 占用不含 Docker/)).toHaveTextContent('只表示本机进程在运行');
});

it('keeps stale readings and updates both ages with clock skew', async () => {
  await detail({ stale: true, last_sample_at: Date.now() - 12000, clock_skewed: true, clock_offset_ms: -40000 });
  expect(screen.getByText(/机器时钟偏差 40 秒/)).toBeVisible();
  expect(screen.getByText(/数据已过期 · 12 秒前/)).toBeVisible();
  act(() => vi.advanceTimersByTime(1000));
  expect(screen.getByText(/数据已过期 · 13 秒前/)).toBeVisible();
  expect(screen.getByText('已运行 4 秒')).toBeVisible();
  expect(screen.getByText('CPU 2.3 / 8 核')).toBeVisible();
});

it('distinguishes no runners, hidepid, unregistered and stopped runners', async () => {
  await detail({ sample: sample({ runners: [] }) });
  expect(screen.getByText('没有 runner')).toBeVisible();
  act(() => push(machine({ revision: 2, sample: sample({ processes_restricted: true, runners: [] }) })));
  expect(screen.getByText(/hidepid/)).toBeVisible();
  const runners = [
    runner({ registered: false, name: null, state: 'idle', job: null }),
    runner({ directory: '/b', state: 'not_running', job: null }),
    runner({ directory: '/c', state: 'unknown', job: null }),
  ];
  act(() => push(machine({ revision: 3, sample: sample({ runners }) })));
  expect(screen.getByText(/未登记 · 空闲/)).toBeVisible();
  expect(screen.getByText(/· 未运行/)).toBeVisible();
  expect(screen.getByText(/· 未知/)).toBeVisible();
});

it('renders null as a dash while preserving zero and insufficient history', async () => {
  const host = { ...sample().host, cpu: null, memory: null, network: { received: 0, sent: 0 }, disks: [{ mount: '/data', space: null }] };
  backend.getMachineHistory.mockResolvedValue(history([]));
  await detail({ sample: sample({ host, runners: [runner({ job: null })] }) });
  expect(screen.getAllByText('CPU —')).toHaveLength(2);
  expect(screen.getByText('内存 —')).toBeVisible();
  expect(screen.getByText('最满磁盘 /data —')).toBeVisible();
  expect(screen.getByText('/data — · 可用 —')).toBeVisible();
  expect(screen.getByText('已运行 —')).toBeVisible();
  expect(screen.getByText(/接收 0 B\/s/)).toBeVisible();
  expect(screen.getByText(/历史数据不足/)).toBeVisible();
});

const failures: [Reason, string, string][] = [
  ['interrupted', '连接中断', '检查网络'],
  ['login_denied', '登录被拒绝', 'ssh-agent'],
  ['unknown_host_key', '主机密钥未知', '核对指纹'],
  ['changed_host_key', '主机密钥已改变', '中间人攻击'],
  ['agent_missing', '未找到 agent', '安装'],
  ['service_stopped', '服务未运行', '启动服务'],
  ['socket_denied', '无权访问', '套接字权限'],
  ['upgrade_agent', 'agent 版本过旧', '升级 agent'],
  ['upgrade_desktop', '桌面端版本过旧', '升级 PR Monitor'],
  ['invalid_output', '无法识别', '登录脚本'],
];

it.each(failures)('explains %s and offers immediate retry', async (reason, why, action) => {
  await detail({ connection: { status: 'waiting', reason, retry_at: Date.now(), stderr: 'failure' } });
  expect(screen.getByText('离线')).toBeVisible();
  const alert = screen.getByRole('alert');
  expect(alert).toHaveTextContent(why);
  expect(alert).toHaveTextContent(action);
  expect(alert).not.toHaveTextContent(/删除|ssh-keygen -R/);
  await click('立即重试');
  expect(backend.retryMachine).toHaveBeenCalledWith('m1');
});

it('shows hostname and collapsed SSH diagnostics as plain text', async () => {
  const hostname = '<b>host</b>';
  const stderr = '<i>failure</i>';
  await detail({
    hello: { ...machine().hello!, hostname },
    connection: { status: 'waiting', reason: 'interrupted', retry_at: Date.now(), stderr },
  });
  expect(screen.getByText(hostname)).toBeVisible();
  expect(screen.getByText(stderr)).not.toBeVisible();
  fireEvent.click(screen.getByText('SSH 原文'));
  expect(screen.getByText(stderr)).toBeVisible();
});

it('ignores late snapshots and old revisions per machine and treats removal as final', async () => {
  let answer!: (items: MachineState[]) => void;
  backend.getMachines.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
  await list();
  act(() => push(machine({ revision: 4, name: 'new' })));
  await act(async () => answer([machine(), machine({ id: 'other', name: 'other' })]));
  expect(screen.getByText('new')).toBeVisible();
  act(() => push(machine({ revision: 3 })));
  expect(screen.getByText('new')).toBeVisible();
  act(() => push(machine({ revision: 5, removed: true })));
  act(() => push(machine({ revision: 6 })));
  expect(screen.queryByText('new')).toBeNull();
  expect(screen.queryByText('Linux CI')).toBeNull();
  expect(screen.getByText('other')).toBeVisible();
});

it('breaks curves at missing times and null metrics and draws isolated points', async () => {
  backend.getMachineHistory.mockResolvedValue(history([
    point(80000), point(70000), point(50000), point(40000), point(30000, { cpu: null }), point(20000),
  ]));
  await detail();
  const cpu = screen.getByRole('img', { name: 'CPU 历史曲线' });
  expect(cpu.querySelectorAll('polyline')).toHaveLength(2);
  expect(cpu.querySelectorAll('circle')).toHaveLength(1);
  expect(cpu.querySelectorAll('polygon')).toHaveLength(3);
  expect(cpu).toHaveAccessibleDescription(/当前 2.3 核.*平均 1.0 核.*最高 3.0 核/);
  expect(within(cpu).getByText('8.0 核')).toBeInTheDocument();
  expect(within(screen.getByRole('img', { name: '内存 历史曲线' })).getByText('16 GiB')).toBeInTheDocument();
  for (const [name, a, b] of [['网络', '接收', '发送'], ['磁盘 IO', '读取', '写入']]) {
    const svg = screen.getByRole('img', { name: name + ' 历史曲线' });
    expect(within(svg).getByText(a)).toBeInTheDocument();
    expect(within(svg).getByText(b)).toBeInTheDocument();
  }
});

it('reads local time, averages and peaks with mouse and arrow keys', async () => {
  const first = point(20000, { cpu: { avg: 2, max: 5 } });
  backend.getMachineHistory.mockResolvedValue(history([first, point(10000)]));
  await detail();
  const svg = screen.getByRole('img', { name: 'CPU 历史曲线' });
  fireEvent.mouseMove(svg, { clientX: 0 });
  const reading = screen.getByText('CPU 平均 2.0 核 · 最高 5.0 核');
  expect(reading.parentElement).toHaveTextContent(new Date(first.time).toLocaleTimeString('zh-CN', { hour12: false }));
  fireEvent.keyDown(svg, { key: 'ArrowRight' });
  expect(screen.getByText('CPU 平均 1.0 核 · 最高 3.0 核')).toBeVisible();
  fireEvent.keyDown(svg, { key: 'ArrowLeft' });
  expect(screen.getByText('CPU 平均 2.0 核 · 最高 5.0 核')).toBeVisible();
});

it('loads each range, refreshes every ten seconds, ignores stale replies and stops on exit', async () => {
  let late!: (h: History) => void;
  backend.getMachineHistory.mockReturnValueOnce(new Promise((resolve) => { late = resolve; }));
  await detail();
  const now = Date.now();
  for (const hours of [1, 6, 24]) {
    if (hours > 1) await click(hours + ' 小时');
    expect(backend.getMachineHistory).toHaveBeenLastCalledWith('m1', now - hours * 3600000, now, 360);
  }
  await act(async () => late(history([])));
  expect(screen.getAllByRole('img')).toHaveLength(4);
  backend.getMachineHistory.mockReturnValueOnce(new Promise((resolve) => { late = resolve; }));
  await act(async () => vi.advanceTimersByTimeAsync(20000));
  expect(backend.getMachineHistory).toHaveBeenCalledTimes(5);
  await act(async () => late(history([])));
  expect(screen.getAllByRole('img')).toHaveLength(4);
  await click('PR');
  await act(async () => vi.advanceTimersByTimeAsync(30000));
  expect(backend.getMachineHistory).toHaveBeenCalledTimes(5);
});

it('explains rejected SSH targets and keeps the form editable', async () => {
  backend.addMachine.mockRejectedValue({ code: 'invalid_target' });
  await list();
  await click('添加机器');
  fireEvent.change(screen.getByLabelText('SSH 目标'), { target: { value: '-bad' } });
  await click('保存');
  expect(screen.getByRole('alert')).toHaveTextContent('以 - 开头');
  expect(screen.getByLabelText('SSH 目标')).toHaveValue('-bad');
});

it('recovers from a history error and stops refreshing back on the list', async () => {
  backend.getMachineHistory.mockRejectedValueOnce(new Error('offline'));
  await detail();
  expect(screen.getByRole('alert')).toHaveTextContent('历史读取失败');
  await act(async () => vi.advanceTimersByTimeAsync(10000));
  expect(screen.queryByRole('alert')).toBeNull();
  expect(screen.getAllByRole('img')).toHaveLength(4);
  await click(/返回列表/);
  await act(async () => vi.advanceTimersByTimeAsync(10000));
  expect(backend.getMachineHistory).toHaveBeenCalledTimes(2);
});

it('distinguishes old agents, unsupported, empty and failed container samples without empty charts', async () => {
  await detail();
  expect(screen.queryByText('机器上的容器')).toBeNull();
  const states: [Containers, string][] = [
    [{ status: 'unsupported' }, '不支持容器统计'],
    [{ status: 'ready', count: 0, cpu: 0, memory: 0, items: [] }, '没有容器'],
    [{ status: 'failed' }, '容器统计读取失败'],
  ];
  states.forEach(([containers, label], i) => {
    act(() => push(machine({ revision: i + 2, sample: sample({ host: { ...sample().host, containers } }) })));
    expect(screen.getByText(label)).toBeVisible();
    expect(screen.queryByRole('img', { name: /容器/ })).toBeNull();
  });
});

it('shows plain container IDs, tentative hints and separate totals with gaps and keyboard readings', async () => {
  const containers = {
    status: 'ready' as const, count: 53, cpu: 5, memory: 2 ** 30,
    items: Array.from({ length: 50 }, (_, i) => ({
      id: i ? String(i) : '<b>id</b>', cpu: null, memory: 2048, processes: 7, possible_job: i === 0,
    })),
  };
  const stats = { container_cpu: { avg: 1.5, max: 4 }, container_memory: { avg: 1024, max: 2048 } };
  backend.getMachineHistory.mockResolvedValue(history([point(30000, stats), point(20000), point(10000, stats)]));
  await detail({ sample: sample({ host: { ...sample().host, containers } }) });
  expect(screen.getByText('共 53 个容器（按内存列出前 50 个）')).toBeVisible();
  expect(screen.getByText('CPU 合计 5.0 核')).toBeVisible();
  expect(screen.getByText('内存合计 1 GiB')).toBeVisible();
  const row = screen.getByText('<b>id</b>').closest('li');
  expect(row).toHaveTextContent('CPU —内存 2 KiB进程 7可能属于当前 job');
  expect(screen.getByText('可能属于当前 job')).toBeVisible();
  const cpu = screen.getByRole('img', { name: '容器合计 CPU 历史曲线' });
  expect(cpu.querySelectorAll('circle')).toHaveLength(2);
  expect(cpu).toHaveAccessibleDescription(/当前 5.0 核.*平均 1.5 核.*最高 4.0 核/);
  fireEvent.keyDown(cpu, { key: 'ArrowLeft' });
  expect(screen.getByText('容器 CPU 平均 — · 最高 —')).toBeVisible();
  expect(screen.getByRole('img', { name: '容器合计内存 历史曲线' }))
    .toHaveAccessibleDescription(/当前 1 GiB.*平均 1 KiB.*最高 2 KiB/);
});
