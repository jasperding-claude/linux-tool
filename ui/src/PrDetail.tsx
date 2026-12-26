import { useEffect, useRef, useState } from 'react';
import * as api from './api';
import { JobCharts } from './JobCharts';
import { MachineLink } from './JobLinks';
import { PrStatus } from './Dashboard';
import { Disclosure, GitHubLink, StatusBadge } from './parts';
import { describeError, elapsed, ERROR, formatDuration, plainLog, repoName } from './text';
import type { Job, JobLog, PullRequest, RepoId, Run } from './types';

export function PrDetail({ repo, number, pr, now, onBack, returnToSource }: {
  repo: RepoId; number: number; pr: PullRequest | undefined; now: number; onBack: () => void; returnToSource?: () => void;
}) {
  const { owner, name } = repo;
  useEffect(() => {
    void api.openDetail({ owner, name }, { pr: number });
    return () => void api.closeDetail();
  }, [owner, name, number]);

  return (
    <section>
      <button type="button" onClick={returnToSource ?? onBack}>← {returnToSource ? '返回机器' : '返回列表'}</button>
      {pr ? (
        <>
          <h2>{pr.title}</h2>
          <p className="meta">
            <PrStatus pr={pr} />
            <span>{repoName(repo)} #{pr.number}</span>
            <span>{pr.author}</span>
            {pr.head_ref && <span className="branch">{pr.head_ref}</span>}
            <span>{pr.head_sha.slice(0, 7)}</span>
            <GitHubLink url={pr.html_url} label={` PR #${pr.number}`} />
          </p>
          {pr.error && <p className="notice warning" role="alert">{ERROR[pr.error]}，CI 数据可能已过期。</p>}
          {pr.loaded && pr.runs.length === 0 && <p className="empty">这个提交没有 GitHub Actions 运行记录。</p>}
          {pr.runs.map((run) => <RunItem key={`${run.id}-${run.attempt}`} repo={repo} run={run} now={now} />)}
        </>
      ) : <p className="empty">这个 PR 已关闭，或不在当前筛选范围内。</p>}
    </section>
  );
}

/** Finished successfully or not started: nothing to look at right away. */
const isQuiet = (item: { status: Run['status'] }) => item.status === 'passed' || item.status === 'queued';

/** Workflow disclosure shared by PR and Actions details. */
export function RunItem({ repo, run, now, expand }: { repo: RepoId; run: Run; now: number; expand?: boolean }) {
  return (
    <Disclosure
      initiallyOpen={expand || !isQuiet(run)}
      summary={(
        <>
          <StatusBadge status={run.status} />
          <span className="name">{run.name ?? '未命名 workflow'}</span>
          <span className="meta">
            {run.event && <span>{run.event}</span>}
            {run.attempt !== null && run.attempt > 1 && <span>第 {run.attempt} 次运行</span>}
            <Duration of={run} now={now} />
          </span>
        </>
      )}
    >
      <p className="meta"><GitHubLink url={run.html_url} label={` workflow ${run.name ?? ''}`} /></p>
      {run.jobs_error && <p className="stale" role="alert">job 获取失败：{ERROR[run.jobs_error]}。</p>}
      {!run.jobs && !run.jobs_error && <p role="status">正在加载 job…</p>}
      {run.jobs?.length === 0 && <p>还没有 job。</p>}
      {run.jobs?.map((job) => <JobItem key={job.id} repo={repo} job={job} now={now} />)}
    </Disclosure>
  );
}

function JobItem({ repo, job, now }: { repo: RepoId; job: Job; now: number }) {
  return (
    <Disclosure
      action={<MachineLink repo={repo} job={job} />}
      initiallyOpen={!isQuiet(job)}
      summary={(
        <>
          <StatusBadge status={job.status} />
          <span className="name">{job.name ?? '未命名 job'}</span>
          <span className="meta">
            {job.runner_name && <span>runner：{job.runner_name}</span>}
            <Duration of={job} now={now} />
          </span>
        </>
      )}
    >
      <JobCharts repo={repo} job={job} now={now} />
      <ol className="steps">
        {job.steps.map((step, index) => (
          <li key={step.number ?? `index-${index}`}>
            <StatusBadge status={step.status} />
            <span className="name">{step.name ?? '未命名步骤'}</span>
            <span className="meta"><Duration of={step} now={now} /></span>
          </li>
        ))}
      </ol>
      <p className="meta"><GitHubLink url={job.html_url} label={` job ${job.name ?? ''}`} /></p>
      {job.completed_at
        ? <LogViewer repo={repo} jobId={job.id} />
        : <p className="meta">日志在 job 完成后可用。</p>}
    </Disclosure>
  );
}

function Duration({ of, now }: { of: Parameters<typeof elapsed>[0]; now: number }) {
  const duration = elapsed(of, now);
  return duration === null ? null : <span>{formatDuration(duration)}</span>;
}

type LogState = { loading: true } | { log: JobLog } | { error: string } | null;

function LogViewer({ repo, jobId }: { repo: RepoId; jobId: number }) {
  const [state, setState] = useState<LogState>(null);
  const view = useRef<HTMLPreElement>(null);
  const log = state && 'log' in state ? state.log : null;

  useEffect(() => {
    // Failures are usually at the end.
    if (log && view.current) view.current.scrollTop = view.current.scrollHeight;
  }, [log]);

  const load = async () => {
    setState({ loading: true });
    try {
      setState({ log: await api.getJobLog(repo, jobId) });
    } catch (error) {
      const { code, reason } = (error ?? {}) as { code?: string; reason?: string };
      setState({
        error: code === 'github' && reason === 'not_found' ? '没有日志：可能已过期，或 job 未实际运行' : describeError(error),
      });
    }
  };

  if (log) {
    return (
      <div className="log">
        <button type="button" onClick={() => setState(null)}>收起日志</button>
        {log.truncated && <p className="meta">日志过长，仅显示末尾部分。</p>}
        {log.text === ''
          ? <p className="meta">日志为空。</p>
          : <pre ref={view} tabIndex={0} aria-label="日志">{plainLog(log.text)}</pre>}
      </div>
    );
  }
  const loading = state !== null && 'loading' in state;
  return (
    <div className="log">
      <button type="button" disabled={loading} onClick={() => void load()}>{loading ? '正在下载日志…' : '查看日志'}</button>
      {state && 'error' in state && <p className="field-error" role="alert">{state.error}。</p>}
    </div>
  );
}
