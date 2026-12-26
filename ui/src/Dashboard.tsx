import { useState } from 'react';
import * as api from './api';
import { MachineLink, useNavigation } from './JobLinks';
import { useNow } from './hooks';
import { RepoPicker } from './RepoPicker';
import { Notices, StatusBadge } from './parts';
import { Actions } from './Actions';
import { PrDetail } from './PrDetail';
import { ERROR, formatAgo, formatDuration, repoKey, repoName, totalElapsed } from './text';
import type { AppState, PullRequest, Repo, RepoId } from './types';

interface Target { repo: RepoId; number: number }

export function Dashboard({ state, onOpenSettings }: { state: AppState; onOpenSettings: () => void }) {
  const { repos, overall } = state.monitor;
  const [selected, setSelected] = useState<string | null>(null);
  const { page, back } = useNavigation();
  const actions = page.view === 'actions';
  const link = page.view === 'pr' ? page.target : undefined;
  const [target, setTarget] = useState<Target | null>(link && 'pr' in link.target
    ? { repo: link.repo, number: link.target.pr } : null);
  const actionLink = page.view === 'actions' ? page.target : undefined;
  const [action, setAction] = useState(actionLink && 'action' in actionLink.target
    ? { repo: actionLink.repo, id: actionLink.target.action } : null);
  const now = useNow(repos.some((repo) => actions
    ? repo.actions.some((run) => run.status === 'running')
    : repo.prs.some((pr) => pr.runs.some((run) => run.status === 'running'))));

  // The selected repository may have been removed.
  const shown = repos.filter((repo) => repoKey(repo.repo) === selected);
  const visible = shown.length > 0 ? shown : repos;
  const select = (key: string | null) => {
    setSelected(key);
    setTarget(null);
    setAction(null);
  };

  return (
    <div className="dashboard">
      <header>
        <h1>PR Monitor</h1>
        {!actions && repos.some((repo) => repo.prs.length > 0) && <StatusBadge status={overall} />}
        <span className="spacer" />
        <button type="button" onClick={() => void api.refresh()}>刷新</button>
        <button type="button" onClick={onOpenSettings}>设置</button>
      </header>
      <nav aria-label="仓库">
        <button type="button" aria-current={shown.length === 0} onClick={() => select(null)}>全部仓库</button>
        {repos.map((repo) => {
          const key = repoKey(repo.repo);
          const error = actions ? repo.actions_error : repo.error;
          const loaded = actions ? repo.actions_loaded : repo.loaded;
          const count = actions ? repo.actions.length : repo.prs.length;
          return (
            <button type="button" key={key} aria-current={shown.length > 0 && key === selected} onClick={() => select(key)}>
              <span className="name">{repoName(repo.repo)}</span>
              {error
                ? <span className="count" title={ERROR[error]}>⚠<span className="hidden-text">有问题</span></span>
                : <span className="count">{loaded ? count : '…'}</span>}
            </button>
          );
        })}
        {!actions && <label className="check">
          <input
            type="checkbox" checked={state.settings.only_mine}
            onChange={(event) => void api.updateSettings({ ...state.settings, only_mine: event.target.checked })}
          />
          仅看我的 PR
        </label>}
      </nav>
      <main>
        <Notices state={state} />
        {actions && <Actions repos={visible} now={now} target={action} setTarget={setAction} />}
        {!actions && (target
          ? (
            <PrDetail
              key={`${repoKey(target.repo)}#${target.number}`}
              repo={target.repo} number={target.number} now={now} onBack={() => setTarget(null)} returnToSource={back}
              pr={repos.find((repo) => repoKey(repo.repo) === repoKey(target.repo))?.prs
                .find((pr) => pr.number === target.number)}
            />
          )
          : <PrList repos={visible} onlyMine={state.settings.only_mine} now={now} onOpen={setTarget} />)}
      </main>
    </div>
  );
}

function PrList({ repos, onlyMine, now, onOpen }: {
  repos: Repo[]; onlyMine: boolean; now: number; onOpen: (target: Target) => void;
}) {
  if (repos.length === 0) {
    return (
      <section className="empty">
        <h2>还没有监控任何仓库</h2>
        <RepoPicker watched={repos} />
      </section>
    );
  }
  const rows = repos
    .flatMap(({ repo, prs }) => prs.map((pr) => ({ repo, pr })))
    .sort((a, b) => (b.pr.updated_at ?? '').localeCompare(a.pr.updated_at ?? ''));
  const loading = repos.filter((repo) => !repo.loaded && !repo.error);
  return (
    <>
      {repos.filter((repo) => repo.error && repo.error !== 'rate_limited').map((repo) => (
        <p className="notice warning" role="alert" key={repoKey(repo.repo)}>
          {repoName(repo.repo)}：{ERROR[repo.error!]}。{repo.loaded && '以下数据可能已过期。'}
        </p>
      ))}
      {loading.length > 0 && <p role="status">正在加载 {loading.map((repo) => repoName(repo.repo)).join('、')}…</p>}
      {rows.length === 0 && repos.every((repo) => repo.loaded) && (
        <p className="empty">{onlyMine ? '没有你提交的、处于打开状态的 PR。' : '没有处于打开状态的 PR。'}</p>
      )}
      <ul className="prs" aria-label="PR 列表">
        {rows.map(({ repo, pr }) => (
          <li key={`${repoKey(repo)}#${pr.number}`}>
            <button type="button" onClick={() => onOpen({ repo, number: pr.number })}>
              <PrRow repo={repo} pr={pr} now={now} />
            </button>
            <div className="toolbar">
              {pr.runs.flatMap((run) => run.jobs ?? []).map((job) => (
                <MachineLink key={job.id} repo={repo} job={job} list />
              ))}
            </div>
          </li>
        ))}
      </ul>
    </>
  );
}

function PrRow({ repo, pr, now }: { repo: RepoId; pr: PullRequest; now: number }) {
  const duration = totalElapsed(pr.runs, now);
  return (
    <>
      <span className="row-status"><PrStatus pr={pr} /></span>
      <span className="row-main">
        <span className="title">{pr.title}</span>
        <span className="meta">
          <span>{repoName(repo)} #{pr.number}</span>
          <span>{pr.author}</span>
          {pr.head_ref && <span className="branch">{pr.head_ref}</span>}
          {pr.draft && <span>草稿</span>}
          {pr.error && pr.error !== 'rate_limited' && <span className="stale">CI 数据可能已过期</span>}
        </span>
      </span>
      <span className="row-times">
        {duration !== null && <span>耗时 {formatDuration(duration)}</span>}
        {pr.updated_at && <span className="meta">{formatAgo(pr.updated_at, now)}更新</span>}
      </span>
    </>
  );
}

export function PrStatus({ pr }: { pr: PullRequest }) {
  if (pr.loaded) return <StatusBadge status={pr.status} />;
  return <span className="status">{pr.error ? 'CI 获取失败' : '正在获取 CI'}</span>;
}
