import type { AppState, History, HostPoint, MachineState, RunnerSample, Sample, Job, PullRequest, Repo, Run } from './types';

export const job = (values: Partial<Job> = {}): Job => ({
  id: 50, name: 'build', status: 'running', runner_name: 'ci-1', html_url: null,
  started_at: '2026-01-01T00:00:00Z', completed_at: null, steps: [], ...values,
});

export const run = (values: Partial<Run> = {}): Run => ({
  display_title: null, head_branch: null, actor: null, run_number: null,
  id: 5, name: 'CI', event: 'pull_request', attempt: 1, status: 'running', html_url: null,
  started_at: '2026-01-01T00:00:00Z', completed_at: null, jobs: null, jobs_error: null, ...values,
});

export const pull = (values: Partial<PullRequest> = {}): PullRequest => ({
  number: 7, title: 'Fix login', author: 'alice', draft: false, html_url: null, head_ref: 'fix-login',
  head_sha: 'abcdef1234', created_at: null, updated_at: '2026-01-01T00:00:00Z', status: 'running',
  loaded: true, error: null, runs: [], ...values,
});

export const repo = (name: string, values: Partial<Repo> = {}): Repo => ({
  repo: { owner: 'octo', name }, loaded: true, error: null, prs: [], actions: [], actions_loaded: true, actions_error: null, ...values,
});

export const appState = (repos: Repo[] = [], values: Partial<AppState> = {}): AppState => ({
  revision: 1,
  starting: false,
  monitor: {
    revision: 1, auth: { state: 'valid', login: 'alice' }, only_mine: false, overall: 'no_checks',
    auto_add_error: null, rate_limited_until: null, repos,
  },
  settings: {
    only_mine: false,
    auto_add: true,
    notifications: { new_pr: true, ci_started: true, needs_attention: true, ci_failed: true, ci_passed: true, action_failed: true, action_passed: false },
    alerts: { disk_full: true, disk_percent: 90, memory_low: true, runner_stopped: true, offline: true },
  },
  config_problem: null,
  settings_unsaved: false,
  token_problem: null,
  ...values,
});

export const runner = (values: Partial<RunnerSample> = {}): RunnerSample => ({
  directory: '/srv/ci', name: 'builder', github_url: null, registered: true, state: 'busy',
  job: { started_at: Date.now() - 3000, cpu: 1, memory: 2 ** 30, processes: 4 }, ...values,
});

export const sample = (values: Partial<Sample> = {}): Sample => ({
  time: Date.now(), runners: [runner()], processes_restricted: false,
  host: {
    cpu: { busy: 2.3, iowait: 0, steal: 0 },
    memory: { used: 2 ** 31, total: 2 ** 34, swap_used: null, swap_total: null },
    load: null, network: { received: 2 ** 20, sent: 1024 }, disk_io: { read: 100, written: 200 },
    disks: [{ mount: '/', space: { used: 1, available: 4 } }, { mount: '/ci', space: { used: 3, available: 1 } }],
  }, ...values,
});

export const machine = (values: Partial<MachineState> = {}): MachineState => ({
  id: 'm1', name: 'Linux CI', target: 'ci@linux', connection: { status: 'connected' },
  revision: 1, removed: false, stale: false, last_sample_at: Date.now(), history_available: true,
  clock_offset_ms: 0, clock_skewed: false, sample: sample(),
  hello: {
    hostname: 'linux', start_id: 'abc', agent_version: '1', protocol: 1, time: Date.now(),
    cpu_cores: 8, memory_total: 2 ** 34, sample_interval: 2000,
  },
  ...values,
});

export const point = (ago: number, values: Partial<HostPoint> = {}): HostPoint => ({
  time: Date.now() - ago, cpu: { avg: 1, max: 3 }, memory: { avg: 2 ** 30, max: 2 ** 31 },
  received: { avg: 100, max: 200 }, sent: { avg: 10, max: 20 },
  read: { avg: 300, max: 400 }, written: { avg: 50, max: 60 }, ...values,
});

export const history = (host = [point(20000), point(10000)]): History => ({
  request_id: 0, interval: 10000, host, disks: [], runners: [],
});
