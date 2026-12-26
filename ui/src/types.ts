// Mirrors the JSON produced by `AppState` and its parts in `crates/core`.

export type Status =
  | 'no_checks' | 'failed' | 'needs_attention' | 'running'
  | 'queued' | 'cancelled' | 'passed' | 'unknown';

export type ErrorKind =
  | 'unauthorized' | 'forbidden' | 'not_found' | 'rate_limited'
  | 'network' | 'server' | 'decode' | 'internal';

export type TokenStoreError = 'unavailable' | 'failed';

export interface RepoId { owner: string; name: string }
/** Repositories available for selection in GitHub order. */
export interface AvailableRepos { repos: { repo: RepoId; private: boolean }[]; truncated: boolean }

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
  display_title: string | null;
  head_branch: string | null;
  actor: string | null;
  run_number: number | null;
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
  actions: Run[];
  actions_loaded: boolean;
  actions_error: ErrorKind | null;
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
  action_passed: boolean;
  action_failed: boolean;
}

export interface AlertSettings {
  disk_full: boolean;
  disk_percent: number;
  memory_low: boolean;
  runner_stopped: boolean;
  offline: boolean;
}

export interface Settings { auto_add: boolean; only_mine: boolean; notifications: NotificationSettings; alerts: AlertSettings }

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
    auto_add_error: ErrorKind | null;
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
  | { code: 'invalid_target' | 'machine_limit' | 'unknown_machine' }
  | { code: 'invalid_repo' | 'duplicate_repo' | 'unknown_repo' | 'invalid_token' | 'link_not_allowed' | 'system' }
  | { code: 'token_store'; reason: TokenStoreError }
  | { code: 'github'; reason: ErrorKind; retry_at: string | null };

export type Reason =
  | 'interrupted' | 'login_denied' | 'unknown_host_key' | 'changed_host_key' | 'agent_missing'
  | 'service_stopped' | 'socket_denied' | 'upgrade_agent' | 'upgrade_desktop' | 'invalid_output';

export type Connection =
  | { status: 'connecting' }
  | { status: 'connected' }
  | { status: 'waiting'; reason: Reason; stderr: string; retry_at: number };

export interface Hello {
  protocol: number;
  agent_version: string;
  hostname: string;
  start_id: string;
  time: number;
  cpu_cores: number | null;
  memory_total: number | null;
  sample_interval: number;
}

export interface Disk { mount: string; space: { used: number; available: number } | null }

export type Containers =
  | { status: 'unsupported' }
  | { status: 'failed' }
  | {
    status: 'ready'; count: number; cpu: number | null; memory: number;
    items: { id: string; cpu: number | null; memory: number; processes: number; possible_job: boolean }[];
  };

export interface HostSample {
  containers?: Containers | null;
  cpu: { busy: number; iowait: number; steal: number } | null;
  memory: { used: number; total: number; swap_used: number | null; swap_total: number | null } | null;
  load: { one: number; five: number; fifteen: number } | null;
  network: { received: number; sent: number } | null;
  disks: Disk[] | null;
  disk_io: { read: number; written: number } | null;
}

export type RunnerState = 'not_running' | 'idle' | 'busy' | 'unknown';

export interface RunnerSample {
  directory: string;
  name: string | null;
  github_url: string | null;
  registered: boolean;
  state: RunnerState | null;
  job: { started_at: number | null; cpu: number | null; memory: number | null; processes: number } | null;
}

export interface Sample {
  time: number;
  host: HostSample;
  runners: RunnerSample[];
  processes_restricted: boolean;
}

export interface MachineState {
  id: string;
  name: string;
  target: string;
  revision: number;
  removed: boolean;
  connection: Connection;
  hello: Hello | null;
  sample: Sample | null;
  last_sample_at: number | null;
  stale: boolean;
  clock_offset_ms: number;
  clock_skewed: boolean;
  history_available: boolean;
}

export interface Stat { avg: number; max: number }
type HostMetric = 'cpu' | 'memory' | 'received' | 'sent' | 'read' | 'written';
type ContainerMetric = 'container_cpu' | 'container_memory';
export type Metric = HostMetric | ContainerMetric;
export type HostPoint = { time: number } & Record<HostMetric, Stat | null> & Partial<Record<ContainerMetric, Stat | null>>;

export interface History {
  request_id: number;
  interval: number;
  host: HostPoint[];
  disks: { mount: string; points: { time: number; used: number | null }[] }[];
  runners: {
    directory: string;
    name: string | null;
    points: { time: number; state: RunnerState | null; cpu: Stat | null; memory_max: number | null }[];
  }[];
}

export type DetailTarget = { pr: number } | { action: number };
export type JobLink = { repo: RepoId; target: DetailTarget; job_id: number } & (
  | { kind: 'ambiguous'; count: number }
  | { kind: 'matched'; machine_id: string; directory: string; stale: boolean; reverse: boolean }
);

export type Alert = { machine_id: string; since: number } & (
  | { kind: 'disk_full'; mount: string }
  | { kind: 'memory_low' }
  | { kind: 'runner_stopped'; directory: string; name: string | null }
  | { kind: 'offline' }
);
