import type { AppState, Job, PullRequest, Repo, Run } from './types';

export const job = (values: Partial<Job> = {}): Job => ({
  id: 50, name: 'build', status: 'running', runner_name: 'ci-1', html_url: null,
  started_at: '2026-01-01T00:00:00Z', completed_at: null, steps: [], ...values,
});

export const run = (values: Partial<Run> = {}): Run => ({
  id: 5, name: 'CI', event: 'pull_request', attempt: 1, status: 'running', html_url: null,
  started_at: '2026-01-01T00:00:00Z', completed_at: null, jobs: null, jobs_error: null, ...values,
});

export const pull = (values: Partial<PullRequest> = {}): PullRequest => ({
  number: 7, title: 'Fix login', author: 'alice', draft: false, html_url: null, head_ref: 'fix-login',
  head_sha: 'abcdef1234', created_at: null, updated_at: '2026-01-01T00:00:00Z', status: 'running',
  loaded: true, error: null, runs: [], ...values,
});

export const repo = (name: string, values: Partial<Repo> = {}): Repo => ({
  repo: { owner: 'octo', name }, loaded: true, error: null, prs: [], ...values,
});

export const appState = (repos: Repo[] = [], values: Partial<AppState> = {}): AppState => ({
  revision: 1,
  starting: false,
  monitor: {
    revision: 1, auth: { state: 'valid', login: 'alice' }, only_mine: false, overall: 'no_checks',
    rate_limited_until: null, repos,
  },
  settings: {
    only_mine: false,
    notifications: { new_pr: true, ci_started: true, needs_attention: true, ci_failed: true, ci_passed: true },
  },
  config_problem: null,
  settings_unsaved: false,
  token_problem: null,
  ...values,
});
