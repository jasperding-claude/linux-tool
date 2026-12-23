import { useState } from 'react';
import { useAppState } from './hooks';
import { Dashboard } from './Dashboard';
import { SettingsPage } from './SettingsPage';
import { TokenPage } from './TokenPage';

export function App() {
  const { state, failed } = useAppState();
  const [settingsOpen, setSettingsOpen] = useState(false);

  if (failed) return <p className="center" role="alert">界面无法连接到后台，请重新启动应用。</p>;
  if (!state) return <p className="center" role="status">正在加载…</p>;
  if (state.starting) return <p className="center" role="status">正在读取系统钥匙串…</p>;
  if (state.monitor.auth.state !== 'valid') return <TokenPage state={state} auth={state.monitor.auth} />;
  return settingsOpen
    ? <SettingsPage state={state} login={state.monitor.auth.login} onClose={() => setSettingsOpen(false)} />
    : <Dashboard state={state} onOpenSettings={() => setSettingsOpen(true)} />;
}
