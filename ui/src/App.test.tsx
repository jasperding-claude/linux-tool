import '@testing-library/jest-dom/vitest';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import * as api from './api';
import { App } from './App';
import { appState, job, pull, repo, run } from './fixtures';
import type { AppState, Auth, ErrorKind, Repo, Status } from './types';

vi.mock('./api');
const backend = vi.mocked(api);
let push: (state: AppState) => void;
const stop = vi.fn();

beforeEach(() => {
  vi.resetAllMocks();
  backend.listAvailableRepos.mockResolvedValue({ repos: [], truncated: false });
  backend.onAlertsChanged.mockResolvedValue(vi.fn());
  backend.getAlerts.mockResolvedValue([]);
  backend.onJobLinksChanged.mockResolvedValue(vi.fn());
  backend.getJobLinks.mockResolvedValue([]);
  backend.appVersion.mockResolvedValue('1.2.3');
  backend.onStateChanged.mockImplementation(async (listener) => {
    push = listener;
    return stop;
  });
  for (const action of [
    backend.setToken, backend.clearToken, backend.addRepo, backend.removeRepo, backend.updateSettings,
    backend.refresh, backend.openDetail, backend.closeDetail, backend.openOnGitHub, backend.sendTestNotification,
  ]) action.mockResolvedValue(undefined);
});
afterEach(cleanup);

async function show(state: AppState) {
  backend.getState.mockResolvedValue(state);
  const view = render(<App />);
  await waitFor(() => expect(screen.queryByText('正在加载…')).not.toBeInTheDocument());
  return view;
}

const withAuth = (auth: Auth, values: Partial<AppState> = {}) => {
  const state = appState([], values);
  return { ...state, monitor: { ...state.monitor, auth } };
};

const click = (name: string | RegExp) => userEvent.click(screen.getByRole('button', { name }));
const rows = () => within(screen.getByRole('list', { name: 'PR 列表' })).queryAllByRole('listitem');

describe('state', () => {
  it('ignores older revisions, whichever way they arrive', async () => {
    let answer!: (state: AppState) => void;
    backend.getState.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    render(<App />);
    await waitFor(() => expect(backend.getState).toHaveBeenCalled());
    act(() => push(appState([repo('new')], { revision: 5 })));
    await act(async () => answer(appState([repo('old')], { revision: 4 })));
    expect(screen.getByRole('button', { name: /octo\/new/ })).toBeInTheDocument();
    act(() => push(appState([repo('older')], { revision: 3 })));
    expect(screen.getByRole('button', { name: /octo\/new/ })).toBeInTheDocument();
    act(() => push(appState([repo('newest')], { revision: 6 })));
    expect(screen.getByRole('button', { name: /octo\/newest/ })).toBeInTheDocument();
  });

  it('says so when the backend cannot be reached', async () => {
    backend.getState.mockRejectedValue(new Error('gone'));
    render(<App />);
    expect(await screen.findByRole('alert')).toHaveTextContent('无法连接到后台');
  });

  it('stops listening when removed', async () => {
    const view = await show(appState());
    view.unmount();
    expect(stop).toHaveBeenCalled();
  });

  it('waits for the keychain before asking for a token', async () => {
    await show(withAuth({ state: 'missing' }, { starting: true }));
    expect(screen.getByRole('status')).toHaveTextContent('钥匙串');
    expect(screen.queryByLabelText('GitHub Token')).not.toBeInTheDocument();
  });
});

describe('token', () => {
  it('is asked for, sent once and then cleared from the page', async () => {
    await show(withAuth({ state: 'missing' }));
    expect(screen.getByText('Pull requests: Read-only')).toBeInTheDocument();
    expect(screen.getByText('Actions: Read-only')).toBeInTheDocument();
    const input = screen.getByLabelText('GitHub Token');
    expect(input).toHaveAttribute('type', 'password');
    await userEvent.type(input, 'secret{Enter}');
    expect(backend.setToken.mock.calls).toEqual([['secret']]);
    expect(input).toHaveValue('');
  });

  it('stays in the field when it could not be stored', async () => {
    backend.setToken.mockRejectedValue({ code: 'token_store', reason: 'unavailable' });
    await show(withAuth({ state: 'missing' }));
    await userEvent.type(screen.getByLabelText('GitHub Token'), 'secret{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('无法访问系统钥匙串');
    expect(screen.getByLabelText('GitHub Token')).toHaveValue('secret');
  });

  it.each<[string, AppState]>([
    ['无效或已过期', withAuth({ state: 'invalid' })],
    ['无法连接 GitHub', withAuth({ state: 'verifying', error: 'network' })],
    ['无法访问系统钥匙串', withAuth({ state: 'missing' }, { token_problem: 'unavailable' })],
  ])('explains: %s', async (text, state) => {
    await show(state);
    expect(screen.getByRole('alert')).toHaveTextContent(text);
    expect(screen.getByLabelText('GitHub Token')).toBeInTheDocument();
  });

  it('shows that it is being verified', async () => {
    await show(withAuth({ state: 'verifying', error: null }));
    expect(screen.getByRole('status')).toHaveTextContent('正在验证');
  });
});

describe('list', () => {
  it.each<[Status, string]>([
    ['no_checks', '无 CI'], ['failed', '失败'], ['needs_attention', '需要处理'], ['running', '进行中'],
    ['queued', '排队中'], ['cancelled', '已取消'], ['passed', '通过'], ['unknown', '未知'],
  ])('shows status %s as text', async (status, label) => {
    await show(appState([repo('a', { prs: [pull({ status })] })]));
    expect(rows()[0]).toHaveTextContent(label);
  });

  it('shows what identifies a pull request', async () => {
    await show(appState([repo('a', {
      prs: [pull({
        draft: true, status: 'passed',
        runs: [
          run({ status: 'passed', completed_at: '2026-01-01T00:01:00Z' }),
          run({ id: 6, status: 'passed', started_at: '2026-01-01T00:01:00Z', completed_at: '2026-01-01T00:03:05Z' }),
        ],
      })],
    })]));
    for (const text of ['Fix login', 'octo/a #7', 'alice', 'fix-login', '草稿', '耗时 3 分 5 秒', '更新']) {
      expect(rows()[0]).toHaveTextContent(text);
    }
  });

  it('renders markup in titles as plain text', async () => {
    const title = '<img src=x onerror=alert(1)><b>bold</b>';
    const { container } = await show(appState([repo('a', { prs: [pull({ title })] })]));
    expect(screen.getByText(title)).toBeInTheDocument();
    expect(container.querySelector('img, b')).toBeNull();
  });

  it('sorts across repositories by last update', async () => {
    await show(appState([
      repo('a', { prs: [pull({ title: 'old', updated_at: '2026-01-01T00:00:00Z' })] }),
      repo('b', { prs: [pull({ title: 'new', updated_at: '2026-01-02T00:00:00Z' })] }),
    ]));
    expect(rows().map((row) => row.textContent)).toEqual([
      expect.stringContaining('new'), expect.stringContaining('old'),
    ]);
  });

  it('can be limited to one repository', async () => {
    await show(appState([
      repo('a', { prs: [pull({ title: 'first' })] }), repo('b', { prs: [pull({ title: 'second' })] }),
    ]));
    expect(rows()).toHaveLength(2);
    await click(/^octo\/b/);
    expect(rows()).toHaveLength(1);
    expect(rows()[0]).toHaveTextContent('second');
    act(() => push(appState([repo('a', { prs: [pull({ title: 'first' })] })], { revision: 2 })));
    expect(rows()[0]).toHaveTextContent('first');
  });

  it('can be limited to my own pull requests', async () => {
    const state = appState([repo('a')]);
    await show(state);
    await userEvent.click(screen.getByRole('checkbox', { name: '仅看我的 PR' }));
    expect(backend.updateSettings).toHaveBeenCalledWith({ ...state.settings, only_mine: true });
    act(() => push({ ...state, revision: 2, settings: { ...state.settings, only_mine: true } }));
    expect(screen.getByRole('checkbox', { name: '仅看我的 PR' })).toBeChecked();
    expect(screen.getByText(/没有你提交的/)).toBeInTheDocument();
  });

  it('refreshes on request', async () => {
    await show(appState([repo('a')]));
    await click('刷新');
    expect(backend.refresh).toHaveBeenCalledOnce();
  });
});

describe('special situations', () => {
  it('offers to add the first repository', async () => {
    await show(appState());
    await userEvent.type(screen.getByLabelText('添加仓库'), 'octo/hello{Enter}');
    expect(backend.addRepo).toHaveBeenCalledWith('octo/hello');
  });

  it('explains why a repository was not added', async () => {
    backend.addRepo.mockRejectedValue({ code: 'invalid_repo' });
    await show(appState());
    await userEvent.type(screen.getByLabelText('添加仓库'), 'nope{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('owner/repo');
    expect(screen.getByLabelText('添加仓库')).toHaveValue('nope');
  });

  it('tells loading from empty', async () => {
    await show(appState([repo('a', { loaded: false })]));
    expect(screen.getByRole('status')).toHaveTextContent('正在加载 octo/a');
    expect(screen.queryByText(/没有处于打开状态/)).not.toBeInTheDocument();
    act(() => push(appState([repo('a')], { revision: 2 })));
    expect(screen.getByText(/没有处于打开状态/)).toBeInTheDocument();
  });

  it('does not claim "no CI" before CI was fetched', async () => {
    await show(appState([repo('a', { prs: [pull({ status: 'no_checks', loaded: false })] })]));
    expect(rows()[0]).toHaveTextContent('正在获取 CI');
    expect(rows()[0]).not.toHaveTextContent('无 CI');
  });

  it.each<[ErrorKind, string]>([['forbidden', '没有权限'], ['not_found', '无权访问'], ['network', '无法连接']])(
    'keeps old data and explains %s', async (error, text) => {
      await show(appState([repo('a', { error, prs: [pull()] })]));
      expect(screen.getByRole('alert')).toHaveTextContent(text);
      expect(screen.getByRole('alert')).toHaveTextContent('可能已过期');
      expect(rows()).toHaveLength(1);
    },
  );

  it('does not call data outdated that never arrived', async () => {
    await show(appState([repo('a', { error: 'forbidden', loaded: false })]));
    expect(screen.getByRole('alert')).not.toHaveTextContent('过期');
    expect(screen.queryByText(/没有处于打开状态/)).not.toBeInTheDocument();
  });

  it('marks pull requests with outdated CI', async () => {
    await show(appState([repo('a', { prs: [pull({ error: 'network' })] })]));
    expect(rows()[0]).toHaveTextContent('CI 数据可能已过期');
  });

  it('shows once when the rate limit ends', async () => {
    const until = new Date(2026, 0, 1, 14, 5).toISOString();
    const state = appState([repo('a', { error: 'rate_limited' }), repo('b', { error: 'rate_limited' })]);
    await show({ ...state, monitor: { ...state.monitor, rate_limited_until: until } });
    expect(screen.getAllByRole('alert')).toHaveLength(1);
    expect(screen.getByRole('alert')).toHaveTextContent('14:05');
  });

  it.each<[string, Partial<AppState>]>([
    ['/data/config.damaged-1.json', { config_problem: { problem: 'damaged', backup: '/data/config.damaged-1.json' } }],
    ['更新版本', { config_problem: { problem: 'newer_version' } }],
    ['无法读取', { config_problem: { problem: 'unreadable' } }],
    ['无法写入磁盘', { settings_unsaved: true }],
  ])('reports settings trouble: %s', async (text, values) => {
    await show(appState([repo('a')], values));
    expect(screen.getByRole('alert')).toHaveTextContent(text);
  });
});

describe('details', () => {
  const open = async (repos: Repo[]) => {
    const view = await show(appState(repos));
    await userEvent.click(within(rows()[0]).getByRole('button'));
    return view;
  };

  it('loads jobs while open and stops afterwards', async () => {
    await open([repo('a', { prs: [pull({ runs: [run()] })] })]);
    expect(backend.openDetail).toHaveBeenCalledWith({ owner: 'octo', name: 'a' }, { pr: 7 });
    expect(screen.getByText('正在加载 job…')).toBeInTheDocument();
    expect(backend.closeDetail).not.toHaveBeenCalled();
    act(() => push(appState([repo('a', { prs: [pull({ runs: [run()] })] })], { revision: 2 })));
    expect(backend.openDetail).toHaveBeenCalledOnce();
    await click('← 返回列表');
    expect(backend.closeDetail).toHaveBeenCalledOnce();
    expect(rows()).toHaveLength(1);
  });

  it('expands from workflow to job to step with the keyboard', async () => {
    const steps = [{ number: 1, name: 'Compile', status: 'passed' as const, started_at: null, completed_at: null }];
    const done = { status: 'passed' as const, completed_at: '2026-01-01T00:01:30Z' };
    await open([repo('a', { prs: [pull({ status: 'passed', runs: [run({ ...done, jobs: [job({ ...done, steps })] })] })] })]);
    const workflow = screen.getByRole('button', { name: /CI/ });
    expect(workflow).toHaveAttribute('aria-expanded', 'false');
    workflow.focus();
    await userEvent.keyboard('{Enter}');
    expect(workflow).toHaveAttribute('aria-expanded', 'true');
    const build = screen.getByRole('button', { name: /build/ });
    expect(build).toHaveTextContent('runner：ci-1');
    expect(build).toHaveTextContent('1 分 30 秒');
    expect(screen.queryByText('Compile')).not.toBeInTheDocument();
    build.focus();
    await userEvent.keyboard(' ');
    expect(screen.getByText('Compile')).toBeInTheDocument();
    await userEvent.keyboard(' ');
    expect(screen.queryByText('Compile')).not.toBeInTheDocument();
  });

  it('opens what needs a look and keeps it open when it finishes', async () => {
    await open([repo('a', { prs: [pull({ runs: [run({ jobs: [job()] })] })] })]);
    expect(screen.getByRole('button', { name: /build/ })).toHaveAttribute('aria-expanded', 'true');
    const done = { status: 'passed' as const, completed_at: '2026-01-01T00:01:30Z' };
    act(() => push(appState([repo('a', { prs: [pull({ runs: [run({ ...done, jobs: [job(done)] })] })] })], { revision: 2 })));
    expect(screen.getByRole('button', { name: /build/ })).toHaveAttribute('aria-expanded', 'true');
  });

  it('offers no log while the job runs', async () => {
    await open([repo('a', { prs: [pull({ runs: [run({ jobs: [job()] })] })] })]);
    expect(screen.getByText('日志在 job 完成后可用。')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '查看日志' })).not.toBeInTheDocument();
  });

  const failed = { status: 'failed' as const, completed_at: '2026-01-01T00:01:30Z' };
  const failedRepo = repo('a', { prs: [pull({ runs: [run({ ...failed, jobs: [job(failed)] })] })] });

  it('shows logs as plain text without terminal codes', async () => {
    backend.getJobLog.mockResolvedValue({ text: '\u001b[31merror\u001b[0m: <b>boom</b>', truncated: true });
    const { container } = await open([failedRepo]);
    await click('查看日志');
    expect(backend.getJobLog).toHaveBeenCalledWith({ owner: 'octo', name: 'a' }, 50);
    expect(await screen.findByLabelText('日志')).toHaveTextContent('error: <b>boom</b>');
    expect(container.querySelector('b')).toBeNull();
    expect(screen.getByText(/仅显示末尾/)).toBeInTheDocument();
    await click('收起日志');
    expect(screen.queryByLabelText('日志')).not.toBeInTheDocument();
  });

  it.each([
    [{ code: 'github', reason: 'not_found', retry_at: null }, '没有日志'],
    [{ code: 'github', reason: 'rate_limited', retry_at: new Date(2026, 0, 1, 14, 5).toISOString() }, '14:05'],
  ])('explains a missing log and allows another try', async (error, text) => {
    backend.getJobLog.mockRejectedValue(error);
    await open([failedRepo]);
    await click('查看日志');
    expect(await screen.findByRole('alert')).toHaveTextContent(text);
    expect(screen.getByRole('button', { name: '查看日志' })).toBeEnabled();
  });

  it('opens GitHub pages through the backend', async () => {
    const url = (path: string) => `https://github.com/octo/a/${path}`;
    const { container } = await open([repo('a', {
      prs: [pull({
        html_url: url('pull/7'),
        runs: [run({ html_url: url('actions/runs/5'), jobs: [job({ html_url: url('actions/runs/5/job/50') })] })],
      })],
    })]);
    await click('在 GitHub 打开 PR #7');
    await click('在 GitHub 打开 workflow CI');
    backend.openOnGitHub.mockRejectedValue({ code: 'link_not_allowed' });
    await click('在 GitHub 打开 job build');
    expect(backend.openOnGitHub.mock.calls.flat()).toEqual([
      url('pull/7'), url('actions/runs/5'), url('actions/runs/5/job/50'),
    ]);
    expect(await screen.findByRole('alert')).toHaveTextContent('未打开');
    expect(container.querySelector('a')).toBeNull();
  });

  it('explains missing jobs, missing runs and closed pull requests', async () => {
    await open([repo('a', { prs: [pull({ runs: [run({ jobs_error: 'network' })] })] })]);
    expect(screen.getByRole('alert')).toHaveTextContent('job 获取失败：无法连接 GitHub');
    act(() => push(appState([repo('a', { prs: [pull({ status: 'no_checks' })] })], { revision: 2 })));
    expect(screen.getByText(/没有 GitHub Actions 运行记录/)).toBeInTheDocument();
    act(() => push(appState([repo('a')], { revision: 3 })));
    expect(screen.getByText(/已关闭/)).toBeInTheDocument();
  });
});

describe('settings', () => {
  it('shows the desktop version', async () => {
    await show(appState([repo('a')]));
    await click('设置');
    expect(await screen.findByText('PR Monitor 1.2.3')).toBeInTheDocument();
  });

  it('changes one notification at a time', async () => {
    const state = appState([repo('a')]);
    await show(state);
    await click('设置');
    await userEvent.click(screen.getByRole('checkbox', { name: 'CI 通过' }));
    expect(backend.updateSettings).toHaveBeenCalledWith({
      ...state.settings, notifications: { ...state.settings.notifications, ci_passed: false },
    });
  });

  it('helps to find out why notifications do not show', async () => {
    await show(appState([repo('a')]));
    await click('设置');
    await click('发送测试通知');
    expect(backend.sendTestNotification).toHaveBeenCalledOnce();
    expect(await screen.findByRole('status')).toHaveTextContent('系统设置');
    backend.sendTestNotification.mockRejectedValue({ code: 'system' });
    await click('发送测试通知');
    expect(await screen.findByRole('alert')).toHaveTextContent('系统未能完成');
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('removes repositories and the token', async () => {
    backend.clearToken.mockRejectedValue({ code: 'token_store', reason: 'failed' });
    await show(appState([repo('a'), repo('b')]));
    await click('设置');
    await click('移除 octo/b');
    expect(backend.removeRepo).toHaveBeenCalledWith({ owner: 'octo', name: 'b' });
    await click('移除 Token');
    expect(await screen.findByRole('alert')).toHaveTextContent('钥匙串操作失败');
    await click('← 返回');
    expect(screen.getByRole('button', { name: '全部仓库' })).toBeInTheDocument();
  });
});

describe('repository picker', () => {
  const tools = { owner: 'Octo', name: 'Tools' };
  const lib = { owner: 'Team', name: 'lib' };
  const list = {
    repos: [
      { repo: tools, private: true },
      { repo: lib, private: false },
      { repo: { owner: 'OCTO', name: 'old' }, private: false },
    ],
    truncated: true,
  };
  const box = (name: RegExp) => screen.getByRole('checkbox', { name });

  it('reads and writes automatic monitoring and clears the check error on success', async () => {
    const state = appState([repo('old')]);
    state.settings.auto_add = false;
    await show(state);
    await click('设置');
    const toggle = box(/自动监控我新建的仓库/);
    expect(toggle).not.toBeChecked();
    expect(screen.getByText(/All repositories/)).toBeVisible();
    await userEvent.click(toggle);
    const settings = { ...state.settings, auto_add: true };
    expect(backend.updateSettings).toHaveBeenCalledWith(settings);
    act(() => push({ ...state, revision: 2, settings, monitor: { ...state.monitor, auto_add_error: 'network' } }));
    expect(toggle).toBeChecked();
    expect(screen.getByRole('alert')).toHaveTextContent('无法连接 GitHub');
    act(() => push({ ...state, revision: 3, settings }));
    expect(screen.queryByText('无法连接 GitHub')).toBeNull();
    await userEvent.click(toggle);
    expect(backend.updateSettings).toHaveBeenLastCalledWith(state.settings);
  });

  it('selects and clears only filtered unwatched repositories', async () => {
    backend.listAvailableRepos.mockResolvedValue(list);
    await show(appState([repo('old')]));
    await click('设置');
    const filter = await screen.findByLabelText('筛选');
    await userEvent.type(filter, 'octo');
    await click('全选');
    expect(box(/Tools/)).toBeChecked();
    expect(box(/old/)).toBeDisabled();
    expect(screen.getByRole('button', { name: '添加所选（1）' })).toBeEnabled();
    await userEvent.clear(filter);
    expect(box(/lib/)).not.toBeChecked();
    await click('全选');
    await userEvent.type(filter, 'octo');
    await click('取消全选');
    await userEvent.clear(filter);
    expect(box(/Tools/)).not.toBeChecked();
    expect(box(/old/)).toBeChecked();
    expect(box(/lib/)).toBeChecked();
    await click('添加所选（1）');
    expect(backend.addRepos).toHaveBeenCalledWith([lib]);
  });

  it('loads once, keeps manual entry usable and retries a failed request', async () => {
    let fail!: (reason: unknown) => void;
    backend.listAvailableRepos.mockReturnValueOnce(new Promise((_, reject) => { fail = reject; }))
      .mockResolvedValueOnce(list);
    backend.getState.mockResolvedValue(appState());
    render(<App />, { reactStrictMode: true });
    expect(await screen.findByText('可选择的仓库')).toBeVisible();
    expect(screen.getByText('正在加载仓库…')).toBeVisible();
    await userEvent.type(screen.getByLabelText('添加仓库'), 'octo/direct{Enter}');
    expect(backend.addRepo).toHaveBeenCalledWith('octo/direct');
    expect(backend.listAvailableRepos).toHaveBeenCalledTimes(1);
    await act(async () => fail({ code: 'github', reason: 'network' }));
    expect(screen.getByRole('alert')).toHaveTextContent('无法连接 GitHub');
    await click('重试');
    expect(await screen.findByText('Octo/Tools')).toBeVisible();
    expect(backend.listAvailableRepos).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText('只显示最近更新的 300 个仓库，其他仓库请手动输入。')).toBeVisible();
  });

  it('locks watched repos and submits hidden selections again after failure', async () => {
    backend.listAvailableRepos.mockResolvedValue(list);
    backend.addRepos.mockRejectedValueOnce({ code: 'invalid_repo' }).mockResolvedValueOnce(undefined);
    await show(appState([repo('old')]));
    expect(backend.listAvailableRepos).not.toHaveBeenCalled();
    await click('设置');
    const filter = await screen.findByLabelText('筛选');
    expect(box(/OCTO\/old 已添加/)).toBeChecked();
    expect(box(/OCTO\/old/)).toBeDisabled();
    expect(screen.getByRole('button', { name: '添加所选（0）' })).toBeDisabled();
    await userEvent.click(box(/Octo\/Tools 私有/));
    await userEvent.type(filter, 'AM/L');
    expect(screen.queryByText('Octo/Tools')).toBeNull();
    expect(screen.getByRole('button', { name: '添加所选（1）' })).toBeEnabled();
    box(/Team\/lib/).focus();
    await userEvent.keyboard(' ');
    await click('添加所选（2）');
    expect(backend.addRepos).toHaveBeenCalledWith([tools, lib]);
    expect(await screen.findByRole('alert')).toHaveTextContent('owner/repo');
    await userEvent.clear(filter);
    expect(box(/Octo\/Tools/)).toBeChecked();
    expect(box(/Team\/lib/)).toBeChecked();
    await click('添加所选（2）');
    expect(backend.addRepos.mock.calls).toEqual([[[tools, lib]], [[tools, lib]]]);
    expect(box(/Octo\/Tools/)).not.toBeChecked();
    expect(box(/Team\/lib/)).not.toBeChecked();
    expect(screen.queryByRole('alert')).toBeNull();
    await userEvent.type(filter, 'missing');
    expect(screen.getByText('没有匹配的仓库。')).toBeVisible();
    expect(backend.listAvailableRepos).toHaveBeenCalledTimes(1);
  });

  it('explains an empty list and ignores late results from the previous page', async () => {
    let finish!: (value: typeof list) => void;
    backend.listAvailableRepos.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    await show(appState());
    await click('设置');
    expect(await screen.findByText('没有找到可访问的仓库，请检查 Token 的仓库权限，或手动输入。')).toBeVisible();
    await act(async () => finish(list));
    expect(screen.queryByText('Octo/Tools')).toBeNull();
  });

  it('renders names as text and excludes newly watched selections', async () => {
    const name = '<b>tools</b>';
    backend.listAvailableRepos.mockResolvedValue({
      repos: [{ repo: tools, private: false }, { repo: { owner: 'octo', name }, private: false }],
      truncated: false,
    });
    await show(appState([repo('old')]));
    await click('设置');
    expect(await screen.findByText('octo/' + name)).toBeVisible();
    await userEvent.click(box(/Octo\/Tools/));
    act(() => push(appState([repo('old'), repo('tools')], { revision: 2 })));
    expect(box(/Octo\/Tools/)).toBeDisabled();
    expect(screen.getByRole('button', { name: '添加所选（0）' })).toBeDisabled();
  });
});

describe('Actions', () => {
  const actionRows = () => within(screen.getByRole('list', { name: 'Actions 运行列表' })).queryAllByRole('listitem');
  const failed = run({
    display_title: '<b>release</b>', status: 'failed', head_branch: 'main', actor: 'alice',
    event: 'workflow_dispatch', run_number: 42, completed_at: '2026-01-01T00:01:02Z',
  });

  it('merges by start time, filters repositories and statuses and renders titles literally', async () => {
    const state = appState([
      repo('a', { actions: [failed, run({ id: 6, display_title: 'waiting', status: 'needs_attention', started_at: null })] }),
      repo('b', { actions: [
        run({ display_title: 'newer', started_at: '2025-12-31T23:00:00-02:00', event: 'custom_event' }),
        run({ id: 7, display_title: 'queue', status: 'queued', started_at: '2025-12-01T00:00:00Z' }),
      ] }),
    ]);
    state.settings.only_mine = true;
    await show(state);
    const nav = within(screen.getByRole('group', { name: '视图' }));
    expect(nav.getAllByRole('button').map((b) => b.textContent)).toEqual(['PR', 'Actions', '机器']);
    await click('Actions');
    expect(screen.queryByLabelText('仅看我的 PR')).toBeNull();
    const rows = actionRows();
    expect(rows).toHaveLength(4);
    expect(rows[0]).toHaveTextContent(/newer.*custom_event/);
    expect(rows[1]).toHaveTextContent(/失败.*<b>release<\/b>.*CI #42.*octo\/a.*main.*手动触发.*alice.*耗时 1 分 2 秒/);
    expect(rows[1].querySelector('b')).toBeNull();
    expect(rows[1].querySelector('time')).toHaveAttribute('datetime', failed.started_at);
    expect(rows[2]).toHaveTextContent('queue');
    expect(rows[3]).toHaveTextContent('waiting');
    await click('进行中');
    expect(actionRows()).toHaveLength(3);
    expect(screen.queryByText('<b>release</b>')).toBeNull();
    await click('失败');
    expect(actionRows()).toHaveLength(1);
    expect(actionRows()[0]).toHaveTextContent('release');
    await userEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: /octo\/b/ }));
    expect(screen.getByText('没有符合筛选条件的运行。')).toBeVisible();
    await click('全部');
    expect(actionRows()).toHaveLength(2);
    await click('全部仓库');
    expect(actionRows()).toHaveLength(4);
    await click('PR');
    expect(screen.getByLabelText('仅看我的 PR')).toBeChecked();
  });

  it('keeps the overall PR status off the Actions page', async () => {
    const state = appState([repo('a', { prs: [pull()] })]);
    state.monitor.overall = 'failed';
    await show(state);
    const header = () => within(screen.getByRole('banner'));
    expect(header().getByText('失败')).toBeVisible();
    await click('Actions');
    expect(header().queryByText('失败')).toBeNull();
  });

  it('shows loading, errors, stale rows, no runs and no repositories', async () => {
    await show(appState());
    await click('Actions');
    expect(screen.getByText(/还没有监控任何仓库/)).toBeVisible();
    const update = (revision: number, values: Partial<Repo>) =>
      act(() => push(appState([repo('a', values)], { revision })));
    update(2, { actions_loaded: false });
    expect(screen.getByRole('status')).toHaveTextContent(/正在加载 Actions.*octo\/a/);
    update(3, { actions_loaded: false, actions_error: 'network' });
    expect(screen.getByRole('alert')).toHaveTextContent(/octo\/a.*无法连接 GitHub/);
    expect(screen.queryByRole('status')).toBeNull();
    update(4, { actions: [failed], actions_error: 'forbidden' });
    expect(screen.getByRole('alert')).toHaveTextContent(/没有权限.*可能已过期/);
    expect(actionRows()).toHaveLength(1);
    update(5, { error: 'network' });
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText('没有 Actions 运行记录。')).toBeVisible();
  });

  it('opens run jobs, steps, logs and GitHub links and handles a vanished run', async () => {
    const url = 'https://github.com/octo/a/actions/runs/5';
    const build = job({
      status: 'failed', completed_at: failed.completed_at,
      steps: [{ name: 'compile', number: 1, status: 'failed', started_at: null, completed_at: null }],
    });
    backend.getJobLog.mockResolvedValue({ text: '<b>log</b>', truncated: false });
    await show(appState([repo('a', { actions: [{ ...failed, html_url: url, jobs: [build] }] })]));
    await click('Actions');
    await click(/release/);
    expect(backend.openDetail).toHaveBeenCalledWith(repo('a').repo, { action: 5 });
    expect(screen.getByRole('heading', { name: '<b>release</b>' })).toBeVisible();
    expect(screen.getByText('compile')).toBeVisible();
    await click('查看日志');
    expect(screen.getByText('<b>log</b>')).toBeVisible();
    await click(/在 GitHub 打开 workflow/);
    expect(backend.openOnGitHub).toHaveBeenCalledWith(url);
    act(() => push(appState([repo('a')], { revision: 2 })));
    expect(screen.getByText(/运行已不在/)).toBeVisible();
    await click(/返回列表/);
    expect(backend.closeDetail).toHaveBeenCalledOnce();
  });

  it('edits both Action switches independently', async () => {
    const state = appState();
    await show(state);
    await click('设置');
    for (const [label, key] of [['Action 通过', 'action_passed'], ['Action 失败', 'action_failed']] as const) {
      const field = screen.getByLabelText(label);
      expect(field).toHaveProperty('checked', state.settings.notifications[key]);
      await userEvent.click(field);
      expect(backend.updateSettings).toHaveBeenLastCalledWith({
        ...state.settings, notifications: { ...state.settings.notifications, [key]: !state.settings.notifications[key] },
      });
    }
  });
});
