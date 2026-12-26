import { useEffect, useState } from 'react';
import * as api from './api';
import { useNavigation } from './JobLinks';
import { RunItem } from './PrDetail';
import { StatusBadge } from './parts';
import { elapsed, ERROR, formatDuration, repoKey, repoName } from './text';
import type { Repo, RepoId, Run } from './types';

const events = new Map(Object.entries({
  push: '推送', workflow_dispatch: '手动触发', schedule: '定时任务', release: '发布',
  pull_request: 'PR', pull_request_target: 'PR（目标分支）', merge_group: '合并队列',
  workflow_run: '其他 workflow 触发', workflow_call: 'workflow 调用', repository_dispatch: '外部触发',
  create: '创建分支或标签', delete: '删除分支或标签', issue_comment: 'Issue 评论', issues: 'Issue',
  pull_request_review: 'PR 审查', pull_request_review_comment: 'PR 审查评论',
  deployment: '部署', deployment_status: '部署状态', fork: '派生仓库', check_run: '检查运行',
  check_suite: '检查套件', milestone: '里程碑', discussion: '讨论', discussion_comment: '讨论评论',
  branch_protection_rule: '分支保护规则', page_build: '页面构建', public: '仓库公开',
  registry_package: '软件包更新', status: '提交状态', watch: '收藏', gollum: '维基更新', label: '标签',
}));

const filters = ['全部', '进行中', '失败'] as const;
interface Target { repo: RepoId; id: number }

function Metadata({ run, repo }: { run: Run; repo: RepoId }) {
  return (
    <span className="meta">
      <span>{run.name ?? '未命名 workflow'}{run.run_number !== null && ` #${run.run_number}`}</span>
      <span>{repoName(repo)}</span>
      {run.head_branch && <span className="branch">{run.head_branch}</span>}
      {run.event && <span>{events.get(run.event) ?? run.event}</span>}
      {run.actor && <span>{run.actor}</span>}
    </span>
  );
}

function ActionRow({ repo, run, now, onOpen }: {
  repo: RepoId; run: Run; now: number; onOpen: () => void;
}) {
  const duration = elapsed(run, now);
  return (
    <li>
      <button onClick={onOpen}>
        <span className="row-status"><StatusBadge status={run.status} /></span>
        <span className="row-main">
          <span className="title">{run.display_title ?? run.name ?? '未命名运行'}</span>
          <Metadata run={run} repo={repo} />
        </span>
        <span className="row-times">
          {duration !== null && <span>耗时 {formatDuration(duration)}</span>}
          {run.started_at && <time className="meta" dateTime={run.started_at}>
            {new Date(run.started_at).toLocaleString('zh-CN', { dateStyle: 'short', timeStyle: 'short' })}
          </time>}
        </span>
      </button>
    </li>
  );
}

function ActionDetail({ target, run, now, onBack }: {
  target: Target; run?: Run; now: number; onBack: () => void;
}) {
  const { back } = useNavigation();
  const { repo, id } = target;
  useEffect(() => {
    void api.openDetail(repo, { action: id });
    return () => void api.closeDetail();
  }, [repo, id]);
  return (
    <section>
      <button onClick={back ?? onBack}>← {back ? '返回机器' : '返回列表'}</button>
      {run ? (
        <>
          <h2>{run.display_title ?? run.name ?? '未命名运行'}</h2>
          <Metadata run={run} repo={repo} />
          <RunItem key={run.attempt} run={run} repo={repo} now={now} expand />
        </>
      ) : <p className="empty">这次运行已不在最近 30 条记录中。</p>}
    </section>
  );
}

/** All recent runs, including those unrelated to visible pull requests. */
export function Actions({ repos, now, target, setTarget }: {
  repos: Repo[]; now: number; target: Target | null; setTarget: (target: Target | null) => void;
}) {
  const [filter, setFilter] = useState<typeof filters[number]>('全部');
  const selected = target ? repos.filter(({ repo }) => repoKey(repo) === repoKey(target.repo)) : repos;
  const loading = selected.filter((r) => !r.actions_loaded && !r.actions_error);
  const rows = selected.flatMap(({ repo, actions }) => actions.map((run) => ({
    repo, run, start: run.started_at ? Date.parse(run.started_at) : 0,
  })));
  const visible = rows.filter(({ run }) => {
    if (filter === '失败') return run.status === 'failed';
    if (filter === '进行中') return ['running', 'queued', 'needs_attention'].includes(run.status);
    return true;
  }).sort((a, b) => b.start - a.start);

  const empty = !visible.length && !loading.length && (rows.length > 0 || selected.every((r) => !r.actions_error));
  if (!target && !repos.length) return <p className="empty">还没有监控任何仓库，请在设置中添加仓库。</p>;
  return (
    <>
      {selected.map((r) => r.actions_error && (
        <p key={repoKey(r.repo)} className="notice warning" role="alert">
          {repoName(r.repo)}：{ERROR[r.actions_error]}。{r.actions_loaded && '以下运行数据可能已过期。'}
        </p>
      ))}
      {loading.length > 0 && <p role="status">正在加载 Actions 运行：{loading.map((r) => repoName(r.repo)).join('、')}…</p>}
      {target ? (
        <ActionDetail target={target} run={selected[0]?.actions.find((run) => run.id === target.id)}
          now={now} onBack={() => setTarget(null)} />
      ) : (
        <>
          <div role="group" aria-label="运行状态" className="toolbar filters">
            {filters.map((value) => (
              <button key={value} aria-pressed={filter === value} onClick={() => setFilter(value)}>{value}</button>
            ))}
          </div>
          {empty && (
            <p className="empty">{rows.length ? '没有符合筛选条件的运行。' : '没有 Actions 运行记录。'}</p>
          )}
          <ul className="prs" aria-label="Actions 运行列表">
            {visible.map(({ repo, run }) => (
              <ActionRow key={`${repoKey(repo)}#${run.id}`} repo={repo} run={run} now={now}
                onOpen={() => setTarget({ repo, id: run.id })} />
            ))}
          </ul>
        </>
      )}
    </>
  );
}
