import { useState } from 'react';
import * as api from './api';
import { useAction } from './hooks';
import { Notices } from './parts';
import { describeTokenProblem, ERROR } from './text';
import type { AppState, Auth } from './types';

export function TokenPage({ state, auth }: { state: AppState; auth: Exclude<Auth, { state: 'valid' }> }) {
  return (
    <main className="token-page">
      <h1>PR Monitor</h1>
      <Notices state={state} />
      {auth.state === 'invalid' && (
        <p className="notice error" role="alert">GitHub 拒绝了这个 Token：它无效或已过期。请输入新的 Token。</p>
      )}
      {auth.state === 'verifying' && (auth.error
        ? <p className="notice warning" role="alert">{ERROR[auth.error]}，暂时无法验证 Token，稍后会自动重试。</p>
        : <p className="notice" role="status">正在验证 Token…</p>)}
      {state.token_problem && (
        <p className="notice error" role="alert">{describeTokenProblem(state.token_problem)}。</p>
      )}
      <p>输入 GitHub Token，开始监控 Pull Request 和 CI。</p>
      <TokenForm />
      <TokenHelp />
    </main>
  );
}

export function TokenForm() {
  const [token, setToken] = useState('');
  const { busy, error, run } = useAction();
  return (
    <form
      onSubmit={async (event) => {
        event.preventDefault();
        if (await run(() => api.setToken(token))) setToken('');
      }}
    >
      <label htmlFor="token">GitHub Token</label>
      <div className="field">
        <input
          id="token" type="password" autoComplete="off" spellCheck={false}
          value={token} onChange={(event) => setToken(event.target.value)}
        />
        <button type="submit" className="primary" disabled={busy || token.trim() === ''}>
          {busy ? '正在保存…' : '保存并验证'}
        </button>
      </div>
      {error && <p className="field-error" role="alert">{error}</p>}
    </form>
  );
}

export function TokenHelp() {
  return (
    <div className="help">
      <p>
        建议使用细粒度 Token：在 GitHub 打开 Settings → Developer settings → Personal access tokens → Fine-grained
        tokens，选择要监控的仓库，并授予以下只读权限：
      </p>
      <ul>
        <li>Pull requests: Read-only</li>
        <li>Actions: Read-only</li>
      </ul>
      <p>Metadata: Read-only 会自动包含。Token 只保存在系统钥匙串中。</p>
    </div>
  );
}
