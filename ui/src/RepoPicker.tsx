import { useEffect, useState } from 'react';
import * as api from './api';
import { useAction } from './hooks';
import { AddRepoForm } from './parts';
import { describeError, repoKey, repoName } from './text';
import type { AvailableRepos, Repo } from './types';

/** Manual entry stays available while GitHub loads the choices. */
export function RepoPicker({ watched }: { watched: Repo[] }) {
  const [attempt, setAttempt] = useState(0);
  const [list, setList] = useState<AvailableRepos>();
  const [error, setError] = useState<string>();
  useEffect(() => {
    let active = true;
    setError(undefined);
    setList(undefined);
    // StrictMode can clean up the first effect before the request starts.
    queueMicrotask(async () => {
      if (!active) return;
      try {
        const result = await api.listAvailableRepos();
        if (active) setList(result);
      } catch (reason) {
        if (active) setError(describeError(reason));
      }
    });
    return () => { active = false; };
  }, [attempt]);

  return (
    <>
      <AddRepoForm />
      <h3>可选择的仓库</h3>
      {error ? (
        <div className="field">
          <span className="field-error" role="alert">{error}</span>
          <button type="button" onClick={() => setAttempt(attempt + 1)}>重试</button>
        </div>
      ) : list ? (
        <>
          {list.truncated && <p>只显示最近更新的 300 个仓库，其他仓库请手动输入。</p>}
          {list.repos.length === 0
            ? <p>没有找到可访问的仓库，请检查 Token 的仓库权限，或手动输入。</p>
            : <Choices list={list} watched={watched} />}
        </>
      ) : <p role="status">正在加载仓库…</p>}
    </>
  );
}

function Choices({ list, watched }: { list: AvailableRepos; watched: Repo[] }) {
  const [filter, setFilter] = useState('');
  const [selected, setSelected] = useState<string[]>([]);
  const { busy, error, run } = useAction();
  const added = new Set(watched.map(({ repo }) => repoKey(repo)));
  const pending = list.repos.map(({ repo }) => repo)
    .filter((repo) => selected.includes(repoKey(repo)) && !added.has(repoKey(repo)));
  const visible = list.repos.filter(({ repo }) => repoKey(repo).includes(filter.trim().toLowerCase()));
  const choices = visible.map(({ repo }) => repoKey(repo)).filter((key) => !added.has(key));
  const allSelected = choices.length > 0 && choices.every((key) => selected.includes(key));
  const toggleAll = () => setSelected(allSelected
    ? selected.filter((key) => !choices.includes(key))
    : [...new Set([...selected, ...choices])]);
  const submit = async () => {
    if (await run(() => api.addRepos(pending))) setSelected([]);
  };
  return (
    <>
      <label className="field">
        筛选
        <input value={filter} onChange={(event) => setFilter(event.target.value)} />
      </label>
      <button type="button" disabled={busy || !choices.length} onClick={toggleAll}>
        {allSelected ? '取消全选' : '全选'}
      </button>
      <div className="repo-choices">
        {visible.length === 0 && <p>没有匹配的仓库。</p>}
        {visible.map(({ repo, private: isPrivate }) => {
          const key = repoKey(repo);
          const known = added.has(key);
          return (
            <label key={key} className="check">
              <input
                type="checkbox" disabled={known || busy} checked={known || selected.includes(key)}
                onChange={(event) => setSelected(event.target.checked
                  ? [...selected, key] : selected.filter((item) => item !== key))}
              />
              <span className="name">{repoName(repo)}</span>
              {isPrivate && <> <span>私有</span></>}
              {known && <> <span>已添加</span></>}
            </label>
          );
        })}
      </div>
      <button type="button" className="primary" disabled={busy || !pending.length} onClick={submit}>
        添加所选（{pending.length}）
      </button>
      {error && <p className="field-error" role="alert">{error}</p>}
    </>
  );
}
