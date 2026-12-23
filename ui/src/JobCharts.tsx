import { Chart } from './Chart';
import { useHistory } from './hooks';
import { useJobMachine } from './JobLinks';
import { bytes, cores } from './text';
import type { Job, MachineState, RepoId } from './types';

/** GitHub timestamps and the corrected machine history share the desktop timeline. */
export function JobCharts({ repo, job, now }: { repo: RepoId; job: Job; now: number }) {
  const { link, machine } = useJobMachine(repo, job);
  if (!machine || link?.kind !== 'matched') return null;
  const start = Date.parse(job.started_at ?? '');
  const end = job.completed_at ? Date.parse(job.completed_at) : undefined;
  if (!Number.isFinite(start) || (end === undefined ? job.status !== 'running' : !Number.isFinite(end) || end < start)) {
    return <p className="meta">缺少有效的 job 起止时间，无法读取历史。</p>;
  }
  return (
    <Resources key={JSON.stringify([machine.id, machine.target, machine.hello?.start_id, link.directory, start, end])}
      machine={machine} directory={link.directory} start={start} end={end} now={now} live={link.reverse} />
  );
}

function Resources({ machine, directory, start, end, now, live }: {
  machine: MachineState; directory: string; start: number; end?: number; now: number; live: boolean;
}) {
  const { data, failed } = useHistory(machine.id, { start, end });
  const expired = now - start > 86_400_000;
  const offline = machine.connection.status !== 'connected';
  const job = live && machine.sample?.runners.find((r) => r.directory === directory)?.job;
  const host = data?.history.host ?? [];
  const runner = data?.history.runners.find((r) => r.directory === directory)?.points ?? [];
  const memory = runner.map(({ time, memory_max }) => ({
    time, memory: memory_max == null ? null : { max: memory_max },
  }));
  const summaryOnly = (end ?? now) - start < 30_000;
  const range = data && { from: data.from, to: data.to, interval: data.history.interval, summaryOnly };
  return (
    <section aria-label="job 资源">
      {job && <p>当前 CPU {cores(job.cpu)} · 内存约 {bytes(job.memory)}</p>}
      {expired && <p className="stale">job 开始时间已超出 24 小时历史范围。</p>}
      {offline && <p className="stale">机器已断线，仅显示已缓存的历史。</p>}
      {failed && <p role="alert">历史读取失败，稍后自动重试。</p>}
      {!failed && !data && <p role="status">正在读取历史…</p>}
      {data && !host.length && !runner.length && <p>该时段暂无历史数据。</p>}
      {range && (host.length > 0 || runner.length > 0) && <>
        {!offline && !expired && host[0]?.time > start &&
          <p className="stale">job 开始早于该时段最早的整机历史点，开头数据缺失。</p>}
        {!runner.length && <p className="stale">该时段没有此 runner 的历史数据。</p>}
        {!summaryOnly && <p className="help">前后各含 10 秒，缺失时段留空。实线为平均值，浅色区域为最高值，job 内存仅记录最高值。悬停或聚焦后按左右方向键读数。</p>}
        <div className="charts">
          <Chart title="job CPU" points={runner} metrics={['cpu']} {...range} />
          <Chart title="job 内存最高值" points={memory} metrics={['memory']} peaksOnly {...range} />
          <Chart title="整机 CPU" points={host} metrics={['cpu']} {...range} />
          <Chart title="整机内存" points={host} metrics={['memory']} {...range} />
        </div>
      </>}
    </section>
  );
}
