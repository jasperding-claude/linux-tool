import { useId, useState, type ReactNode } from 'react';
import * as api from './api';
import { useAction } from './hooks';
import { describeConfigProblem, formatClock, STATUS } from './text';
import type { AppState, Status } from './types';

/** Status as icon and text, so that it never depends on colour alone. */
export function StatusBadge({ status }: { status: Status }) {
  const { icon, label } = STATUS[status];
  return <span className={`status ${status}`}><span aria-hidden="true">{icon}</span> {label}</span>;
}

/** Problems that concern the whole application. */
export function Notices({ state }: { state: AppState }) {
  const until = state.monitor.rate_limited_until;
  return (
    <>
      {until && (
        <p className="notice warning" role="alert">
          GitHub 请求次数已达上限，已暂停刷新，{formatClock(until)} 后自动恢复。
        </p>
      )}
      {state.config_problem && (
        <p className="notice warning" role="alert">{describeConfigProblem(state.config_problem)}。</p>
      )}
      {state.settings_unsaved && (
        <p className="notice warning" role="alert">设置无法写入磁盘，重启后会丢失最近的改动。</p>
      )}
    </>
  );
}

export function Disclosure({ summary, initiallyOpen, children, action }: {
  summary: ReactNode; action?: ReactNode; initiallyOpen: boolean; children: ReactNode;
}) {
  const [open, setOpen] = useState(initiallyOpen);
  const id = useId();
  return (
    <div className="disclosure">
      <button type="button" className="summary" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
        <span className="arrow" aria-hidden="true">{open ? '▾' : '▸'}</span>
        {summary}
      </button>
      {action}
      <div id={id} className="content" hidden={!open}>{open && children}</div>
    </div>
  );
}

export function AddRepoForm() {
  const [input, setInput] = useState('');
  const { busy, error, run } = useAction();
  return (
    <form
      onSubmit={async (event) => {
        event.preventDefault();
        if (await run(() => api.addRepo(input))) setInput('');
      }}
    >
      <label htmlFor="repo">添加仓库</label>
      <div className="field">
        <input
          id="repo" placeholder="owner/repo 或 GitHub 链接" autoComplete="off" autoCapitalize="off" spellCheck={false}
          value={input} onChange={(event) => setInput(event.target.value)}
        />
        <button type="submit" className="primary" disabled={busy || input.trim() === ''}>添加</button>
      </div>
      {error && <p className="field-error" role="alert">{error}</p>}
    </form>
  );
}

export function GitHubLink({ url, label }: { url: string | null; label: string }) {
  const { error, run } = useAction();
  if (!url) return null;
  return (
    <>
      <button type="button" className="link" aria-label={`在 GitHub 打开${label}`} onClick={() => void run(() => api.openOnGitHub(url))}>
        在 GitHub 打开
      </button>
      {error && <span className="field-error" role="alert">{error}</span>}
    </>
  );
}
