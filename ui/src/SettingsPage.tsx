import { useEffect, useState } from 'react';
import * as api from './api';
import { AlertOptions } from './Alerts';
import { useAction } from './hooks';
import { RepoPicker } from './RepoPicker';
import { Notices } from './parts';
import { ERROR, repoKey, repoName } from './text';
import { TokenForm, TokenHelp } from './TokenPage';
import type { AppState, NotificationSettings } from './types';

const NOTIFICATIONS: [keyof NotificationSettings, string][] = [
  ['new_pr', '出现新 PR'],
  ['ci_started', 'CI 开始'],
  ['needs_attention', 'CI 需要处理'],
  ['ci_failed', 'CI 失败'],
  ['ci_passed', 'CI 通过'],
  ['action_failed', 'Action 失败'],
  ['action_passed', 'Action 通过'],
];

export function SettingsPage({ state, login, onClose }: { state: AppState; login: string; onClose: () => void }) {
  const { settings, monitor } = state;
  const [version, setVersion] = useState<string>();
  useEffect(() => {
    void api.appVersion().then(setVersion, () => setVersion(undefined));
  }, []);
  const token = useAction();
  const repos = useAction();
  return (
    <main className="settings">
      <button type="button" onClick={onClose}>← 返回</button>
      <h1>设置</h1>
      {version && <p>PR Monitor {version}</p>}
      <Notices state={state} />

      <section aria-labelledby="repos-title">
        <h2 id="repos-title">仓库</h2>
        <label className="check">
          <input
            type="checkbox" checked={settings.auto_add}
            onChange={(event) => void api.updateSettings({ ...settings, auto_add: event.target.checked })}
          />
          自动监控我新建的仓库
        </label>
        <p className="help">约 1 分钟内生效，只包含你自己名下的仓库。Token 需要能访问全部仓库（All repositories），否则新建的仓库可能不会出现。</p>
        {settings.auto_add && monitor.auto_add_error && (
          <p className="field-error" role="alert">{ERROR[monitor.auto_add_error]}</p>
        )}
        <ul>
          {monitor.repos.map(({ repo }) => (
            <li key={repoKey(repo)}>
              <span className="name">{repoName(repo)}</span>
              <button
                type="button" aria-label={`移除 ${repoName(repo)}`} disabled={repos.busy}
                onClick={() => void repos.run(() => api.removeRepo(repo))}
              >
                移除
              </button>
            </li>
          ))}
        </ul>
        {repos.error && <p className="field-error" role="alert">{repos.error}</p>}
        <RepoPicker watched={monitor.repos} />
      </section>

      <section aria-labelledby="notifications-title">
        <h2 id="notifications-title">通知</h2>
        {NOTIFICATIONS.map(([key, label]) => (
          <label className="check" key={key}>
            <input
              type="checkbox" checked={settings.notifications[key]}
              onChange={(event) => void api.updateSettings({
                ...settings,
                notifications: { ...settings.notifications, [key]: event.target.checked },
              })}
            />
            {label}
          </label>
        ))}
        <TestNotification />
      </section>

      <AlertOptions settings={settings} />

      <section aria-labelledby="token-title">
        <h2 id="token-title">Token</h2>
        <p>当前账号：{login}</p>
        <button type="button" disabled={token.busy} onClick={() => void token.run(api.clearToken)}>移除 Token</button>
        {token.error && <p className="field-error" role="alert">{token.error}</p>}
        <h3>更换 Token</h3>
        <TokenForm />
        <TokenHelp />
      </section>
    </main>
  );
}

/** The system does not tell whether it shows notifications, so the user has to look. */
function TestNotification() {
  const [sent, setSent] = useState(false);
  const { busy, error, run } = useAction();
  return (
    <>
      <button
        type="button" disabled={busy}
        onClick={async () => setSent(await run(api.sendTestNotification))}
      >
        发送测试通知
      </button>
      {sent && (
        <p className="help" role="status">
          已发送。如果没有看到，请在系统设置的“通知”中允许 PR Monitor 发送通知，并检查是否开启了勿扰或专注模式。
        </p>
      )}
      {error && <p className="field-error" role="alert">{error}</p>}
    </>
  );
}
