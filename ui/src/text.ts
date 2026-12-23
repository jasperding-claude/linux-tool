import type { AppError, ConfigProblem, ErrorKind, RepoId, Run, Status, TokenStoreError } from './types';

export const STATUS: Record<Status, { icon: string; label: string }> = {
  no_checks: { icon: '–', label: '无 CI' },
  failed: { icon: '✕', label: '失败' },
  needs_attention: { icon: '!', label: '需要处理' },
  running: { icon: '▶', label: '进行中' },
  queued: { icon: '…', label: '排队中' },
  cancelled: { icon: '⊘', label: '已取消' },
  passed: { icon: '✓', label: '通过' },
  unknown: { icon: '?', label: '未知' },
};

export const ERROR: Record<ErrorKind, string> = {
  unauthorized: 'Token 无效或已过期',
  forbidden: '没有权限，请检查 Token 的仓库和权限设置',
  not_found: '找不到，或 Token 无权访问',
  rate_limited: 'GitHub 请求次数已达上限',
  network: '无法连接 GitHub',
  server: 'GitHub 服务出错',
  decode: 'GitHub 返回了无法识别的数据',
  internal: '请求未能完成',
};

const TOKEN_STORE: Record<TokenStoreError, string> = {
  unavailable: '无法访问系统钥匙串。请解锁钥匙串并允许 PR Monitor 访问',
  failed: '系统钥匙串操作失败',
};

export const describeTokenProblem = (problem: TokenStoreError) => TOKEN_STORE[problem];

export function describeConfigProblem(problem: ConfigProblem): string {
  switch (problem.problem) {
    case 'damaged':
      return `设置文件已损坏，现使用默认设置。原文件备份在 ${problem.backup}`;
    case 'newer_version':
      return '设置文件来自更新版本的 PR Monitor。为避免覆盖它，本次的设置改动不会保存';
    case 'unreadable':
      return '无法读取设置文件。为避免覆盖它，本次的设置改动不会保存';
  }
}

export function describeError(error: unknown): string {
  const known = error as Partial<AppError> | null;
  switch (known?.code) {
    case 'invalid_repo':
      return '请输入 owner/repo 或 https://github.com/owner/repo';
    case 'duplicate_repo':
      return '该仓库已添加';
    case 'unknown_repo':
      return '该仓库已不在监控列表中';
    case 'invalid_token':
      return 'Token 为空或包含无效字符';
    case 'link_not_allowed':
      return '该链接不是 github.com 页面，未打开';
    case 'system':
      return '系统未能完成操作';
    case 'token_store':
      return TOKEN_STORE[(known as { reason: TokenStoreError }).reason];
    case 'github': {
      const { reason, retry_at } = known as { reason: ErrorKind; retry_at: string | null };
      return retry_at ? `${ERROR[reason]}，${formatClock(retry_at)} 后可重试` : ERROR[reason];
    }
    default:
      return '操作失败，请重试';
  }
}

export const repoKey = (repo: RepoId) => `${repo.owner}/${repo.name}`.toLowerCase();
export const repoName = (repo: RepoId) => `${repo.owner}/${repo.name}`;

export function formatClock(time: string): string {
  return new Date(time).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false });
}

export function formatAgo(time: string, now: number): string {
  const minutes = Math.floor((now - Date.parse(time)) / 60_000);
  if (minutes < 1) return '刚刚';
  if (minutes < 60) return `${minutes} 分钟前`;
  if (minutes < 24 * 60) return `${Math.floor(minutes / 60)} 小时前`;
  return `${Math.floor(minutes / (24 * 60))} 天前`;
}

export function formatDuration(milliseconds: number): string {
  const seconds = Math.max(0, Math.floor(milliseconds / 1000));
  const minutes = Math.floor(seconds / 60);
  if (minutes < 1) return `${seconds} 秒`;
  if (minutes < 60) return `${minutes} 分 ${seconds % 60} 秒`;
  return `${Math.floor(minutes / 60)} 小时 ${minutes % 60} 分`;
}

interface Timed { status: Status; started_at: string | null; completed_at: string | null }

/** Elapsed time, or `null` if it did not start or its end is unknown. */
export function elapsed(item: Timed, now: number): number | null {
  // GitHub gives waiting items a start time too.
  if (!item.started_at || item.status === 'queued') return null;
  if (item.completed_at) return Date.parse(item.completed_at) - Date.parse(item.started_at);
  return item.status === 'running' ? now - Date.parse(item.started_at) : null;
}

/** From the first start to the last end, or until now while something runs. */
export function totalElapsed(runs: Run[], now: number): number | null {
  const started = runs.filter((run) => elapsed(run, now) !== null);
  if (started.length === 0) return null;
  const first = Math.min(...started.map((run) => Date.parse(run.started_at!)));
  const last = Math.max(...started.map((run) => (run.completed_at ? Date.parse(run.completed_at) : now)));
  return last - first;
}

/** Removes terminal colour and cursor codes. */
export function plainLog(text: string): string {
  return text.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, '');
}
