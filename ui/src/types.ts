// Mirrors the JSON produced by `AppState` and its parts in `crates/core`.

export type Status =
  | 'no_checks' | 'failed' | 'needs_attention' | 'running'
  | 'queued' | 'cancelled' | 'passed' | 'unknown';

export type ErrorKind =
  | 'unauthorized' | 'forbidden' | 'not_found' | 'rate_limited'
  | 'network' | 'server' | 'decode' | 'internal';

export type TokenStoreError = 'unavailable' | 'failed';

export interface RepoId { owner: string; name: string }

export interface Step {
  number: number | null;
  name: string | null;
  status: Status;
  started_at: string | null;
  completed_at: string | null;
}

export interface Job {
  id: number;
  name: string | null;
  status: Status;
  runner_name: string | null;
  html_url: string | null;
  started_at: string | null;
  completed_at: string | null;
  steps: Step[];
}

export interface Run {
  id: number;
  name: string | null;
  event: string | null;
  attempt: number | null;
  status: Status;
  html_url: string | null;
  started_at: string | null;
  completed_at: string | null;
  jobs: Job[] | null;
  jobs_error: ErrorKind | null;
}

export interface PullRequest {
  number: number;
  title: string;
  author: string;
  draft: boolean;
  html_url: string | null;
  head_ref: string | null;
  head_sha: string;
  created_at: string | null;
  updated_at: string | null;
  status: Status;
  loaded: boolean;
  error: ErrorKind | null;
  runs: Run[];
}

export interface Repo {
  repo: RepoId;
  loaded: boolean;
  error: ErrorKind | null;
  prs: PullRequest[];
}

export type Auth =
  | { state: 'missing' }
  | { state: 'verifying'; error: ErrorKind | null }
  | { state: 'valid'; login: string }
  | { state: 'invalid' };

export interface NotificationSettings {
  new_pr: boolean;
  ci_started: boolean;
  needs_attention: boolean;
  ci_failed: boolean;
  ci_passed: boolean;
}

export interface Settings { only_mine: boolean; notifications: NotificationSettings }

export type ConfigProblem =
  | { problem: 'damaged'; backup: string }
  | { problem: 'newer_version' }
  | { problem: 'unreadable' };

export interface AppState {
  revision: number;
  starting: boolean;
  monitor: {
    revision: number;
    auth: Auth;
    only_mine: boolean;
    overall: Status;
    rate_limited_until: string | null;
    repos: Repo[];
  };
  settings: Settings;
  config_problem: ConfigProblem | null;
  settings_unsaved: boolean;
  token_problem: TokenStoreError | null;
}

export interface JobLog { text: string; truncated: boolean }

export type AppError =
  | { code: 'invalid_repo' | 'duplicate_repo' | 'unknown_repo' | 'invalid_token' | 'link_not_allowed' | 'system' }
  | { code: 'token_store'; reason: TokenStoreError }
  | { code: 'github'; reason: ErrorKind; retry_at: string | null };
