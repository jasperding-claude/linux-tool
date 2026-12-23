import { useState } from 'react';
import { useHistory } from './hooks';
import { Chart } from './Chart';
import type { MachineState, Metric } from './types';

const charts: { title: string; keys: Metric[] }[] = [
  { title: 'CPU', keys: ['cpu'] },
  { title: '内存', keys: ['memory'] },
  { title: '网络', keys: ['received', 'sent'] },
  { title: '磁盘 IO', keys: ['read', 'written'] },
];

/** History uses desktop timestamps, including the current machine's clock correction. */
export function MachineCharts({ machine }: { machine: MachineState }) {
  const [hours, setHours] = useState(1);
  const { data, failed } = useHistory(machine.id, hours);
  const host = machine.sample?.host;
  const current = {
    cpu: host?.cpu?.busy, memory: host?.memory?.used,
    received: host?.network?.received, sent: host?.network?.sent,
    read: host?.disk_io?.read, written: host?.disk_io?.written,
  };
  const capacity = (key: Metric) => {
    if (key === 'cpu') return machine.hello?.cpu_cores;
    if (key === 'memory') return host?.memory?.total ?? machine.hello?.memory_total;
  };
  return (
    <section>
      <div className="toolbar">
        <h2 className="name">资源历史</h2>
        {[1, 6, 24].map((n) => (
          <button key={n} aria-pressed={hours === n} onClick={() => setHours(n)}>{n} 小时</button>
        ))}
      </div>
      {failed && <p role="alert">历史读取失败，稍后自动重试。</p>}
      {!failed && !data && <p role="status">正在读取历史…</p>}
      {data && data.history.host.length * data.history.interval < data.to - data.from - data.history.interval &&
        <p className="stale">历史数据不足，缺失时段留空。</p>}
      {data && data.history.host.length > 0 && (
        <>
          <p className="help">实线为平均值，浅色区域为最高值。悬停或聚焦后按左右方向键读数。</p>
          <div className="charts">
            {charts.map(({ title, keys }) => (
              <Chart key={title} title={title} metrics={keys} current={current} total={capacity(keys[0])}
                points={data.history.host} interval={data.history.interval} from={data.from} to={data.to} />
            ))}
          </div>
        </>
      )}
    </section>
  );
}
