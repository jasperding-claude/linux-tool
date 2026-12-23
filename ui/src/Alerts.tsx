import * as api from './api';
import { useNavigation } from './JobLinks';
import { formatClock } from './text';
import type { Alert, AlertSettings, Settings } from './types';

function describe(alert: Alert) {
  switch (alert.kind) {
    case 'disk_full': return `磁盘将满：${alert.mount}`;
    case 'memory_low': return '内存不足';
    case 'runner_stopped': return `runner 已停止：${alert.name ?? alert.directory}`;
    case 'offline': return '机器失联';
  }
}

const day = (time: number) => new Date(time).toDateString();

/** Unresolved problems of one machine. Uses spans, because it also appears inside a button. */
export function MachineAlerts({ id, now }: { id: string; now: number }) {
  const alerts = useNavigation().alerts.filter((alert) => alert.machine_id === id);
  return alerts.map((alert) => (
    <span className="alert" key={JSON.stringify(alert)}>
      ⚠ {describe(alert)} · {day(alert.since) === day(now)
        ? '' : new Date(alert.since).toLocaleDateString('zh-CN') + ' '}{formatClock(alert.since)} 开始
    </span>
  ));
}

const KINDS: [Exclude<keyof AlertSettings, 'disk_percent'>, string][] = [
  ['disk_full', '磁盘将满'],
  ['memory_low', '内存不足（已用 95% 以上超过 2 分钟）'],
  ['runner_stopped', 'runner 停止超过 1 分钟'],
  ['offline', '机器失联超过 5 分钟'],
];

export function AlertOptions({ settings }: { settings: Settings }) {
  const { alerts } = settings;
  const change = (values: Partial<AlertSettings>) =>
    void api.updateSettings({ ...settings, alerts: { ...alerts, ...values } });
  return (
    <section aria-label="机器告警">
      <h2>机器告警</h2>
      {KINDS.map(([key, label]) => (
        <label className="check" key={key}>
          <input type="checkbox" checked={alerts[key]} onChange={(event) => change({ [key]: event.target.checked })} />
          {label}
        </label>
      ))}
      <label className="check">
        磁盘使用率达到
        <select value={alerts.disk_percent} disabled={!alerts.disk_full}
          onChange={(event) => change({ disk_percent: Number(event.target.value) })}>
          {Array.from({ length: 50 }, (_, i) => i + 50).map((n) => <option key={n} value={n}>{n}%</option>)}
        </select>
        时告警
      </label>
      <p className="help">PR Monitor 运行时才会检查和通知，关闭窗口不影响，退出后不会告警。</p>
    </section>
  );
}
