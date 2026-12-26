import { Activity, useLayoutEffect, useRef, useState } from 'react';
import type { AppState } from './types';
import { NavigationContext, useNavigation, type Page } from './JobLinks';
import { useAlerts, useAppState, useJobLinks, useMachines } from './hooks';
import { Machines } from './Machines';
import { Dashboard } from './Dashboard';
import { SettingsPage } from './SettingsPage';
import { TokenPage } from './TokenPage';

export function App() {
  const { state, failed } = useAppState();
  const fleet = useMachines();
  const links = useJobLinks();
  const alerts = useAlerts();
  const [pages, setPages] = useState<Page[]>([{ view: 'pr' }]);
  const current = pages[pages.length - 1].view;
  const sources = useRef<HTMLElement[]>([]);
  const restore = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    restore.current?.focus({ preventScroll: true });
    restore.current = null;
  }, [pages]);
  const switchTo = (view: Page['view']) => {
    sources.current = [];
    setPages([{ view }]);
  };
  const open = (page: Page, source: HTMLElement) => {
    sources.current.push(source);
    setPages([...pages, page]);
  };
  const back = () => {
    restore.current = sources.current.pop() ?? null;
    setPages(pages.slice(0, -1));
  };

  if (failed) return <p className="center" role="alert">界面无法连接到后台，请重新启动应用。</p>;
  if (!state) return <p className="center" role="status">正在加载…</p>;
  return (
    <div className="app">
      <div className="switcher" role="group" aria-label="视图">
        <button aria-pressed={current === 'pr'} onClick={() => switchTo('pr')}>PR</button>
        <button aria-pressed={current === 'actions'} onClick={() => switchTo('actions')}>Actions</button>
        <button aria-pressed={current === 'machine'} onClick={() => switchTo('machine')}>机器</button>
      </div>
      {pages.map((page, i) => (
        <Activity key={i} mode={i === pages.length - 1 ? 'visible' : 'hidden'}>
          <NavigationContext value={{ fleet, links, alerts, state, page, previous: pages[i - 1]?.view, open, back: i ? back : undefined }}>
            {page.view === 'machine' ? <Machines state={state} /> : <RepositoryPage state={state} />}
          </NavigationContext>
        </Activity>
      ))}
    </div>
  );
}

function RepositoryPage({ state }: { state: AppState }) {
  const { page } = useNavigation();
  const [settingsView, setSettingsView] = useState<Page['view']>();
  if (state.starting) return <p className="center" role="status">正在读取系统钥匙串…</p>;
  if (state.monitor.auth.state !== 'valid') return <TokenPage state={state} auth={state.monitor.auth} />;
  return settingsView === page.view
    ? <SettingsPage state={state} login={state.monitor.auth.login} onClose={() => setSettingsView(undefined)} />
    : <Dashboard state={state} onOpenSettings={() => setSettingsView(page.view)} />;
}
