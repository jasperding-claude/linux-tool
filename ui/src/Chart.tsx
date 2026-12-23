import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { bytes, cores, formatClock, METRIC } from './text';
import type { Metric, Stat } from './types';

type Value = { max: number; avg?: number };
type Point = { time: number } & Partial<Record<Metric, Value | null>>;

interface Reading extends Value { time: number }

function segments(points: Point[], metric: Metric, interval: number) {
  const runs: Reading[][] = [];
  let last: Reading | undefined;
  for (const point of points) {
    const stat = point[metric];
    if (!stat) {
      last = undefined;
      continue;
    }
    if (!last || point.time - last.time !== interval) runs.push([]);
    last = { time: point.time, ...stat };
    runs[runs.length - 1].push(last);
  }
  return runs;
}

function scale(max: number, cpu: boolean, total?: number | null) {
  const top = total || Math.max(max, 1);
  const unit = cpu ? 1 : 1024 ** Math.max(0, Math.floor(Math.log2(top) / 10));
  const rough = top / unit / 4;
  const base = 10 ** Math.floor(Math.log10(rough));
  const step = ([1, 2, 2.5, 5, 10].find((n) => n * base >= rough) ?? 10) * base * unit;
  const ceiling = total || Math.ceil(top / step) * step;
  const ticks = [0];
  for (let n = step; n < ceiling - step * 0.4; n += step) ticks.push(n);
  return { ceiling, ticks: [...ticks, ceiling] };
}

const left = 85;
const bottom = 152;

/** A missing average means that the series records peaks only. */
export function Chart({ title, metrics, current, total, points, interval, from, to, peaksOnly, summaryOnly }: {
  title: string; metrics: Metric[]; current?: Record<Metric, number | undefined>; total?: number | null;
  points: Point[]; interval: number; from: number; to: number;
  peaksOnly?: boolean; summaryOnly?: boolean;
}) {
  const ref = useRef<SVGSVGElement>(null);
  const [width, setWidth] = useState(520);
  const [cursor, setCursor] = useState<number | null>(null);
  const summary = useId();
  useEffect(() => {
    if (!ref.current || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(210, entry.contentRect.width)));
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, [summaryOnly]);
  const lines = useMemo(() => metrics.map((key) => {
    const runs = segments(points, key, interval);
    const values = runs.flat();
    const averages = values.flatMap((p) => p.avg ?? []);
    return {
      key, runs, end: values[values.length - 1],
      avg: averages.length ? averages.reduce((sum, n) => sum + n, 0) / averages.length : null,
      max: values.length ? Math.max(...values.map((p) => p.max)) : null,
    };
  }), [metrics, points, interval]);
  const cpu = metrics[0] === 'cpu' || metrics[0] === 'container_cpu';
  const format = (n?: number | null) => cpu ? cores(n) : bytes(n, metrics.length === 2);
  const { ticks, ceiling } = scale(Math.max(...lines.map((l) => l.max ?? 0)), cpu, total);
  const right = width - (metrics.length === 2 ? 40 : 20);
  const x = (t: number) => left + (t - from) / (to - from) * (right - left);
  const y = (v: number) => bottom - Math.min(1, Math.max(0, v / ceiling)) * (bottom - 15);
  const labels = lines.map(({ end }) => end ? y(end.avg ?? end.max) : 0);
  if (labels.length === 2 && Math.abs(labels[0] - labels[1]) < 16) {
    const upper = labels[0] <= labels[1] ? 0 : 1;
    labels[upper] = Math.max(10, labels[upper] - 9);
    labels[1 - upper] = labels[upper] + 16;
  }
  const divisions = width < 370 ? 2 : 4;
  const index = Math.min(cursor ?? points.length - 1, points.length - 1);
  const reading = cursor == null ? null : points[index];
  return (
    <section className="chart">
      <h3>{title}</h3>
      <div id={summary}>
        {lines.map(({ key, avg, max }, i) => (
          <div key={key} className="legend">
            <strong className={'line-' + i}>{METRIC[key]}</strong>
            {current && <span>当前 {format(current[key])}</span>}
            {!peaksOnly && <span>平均 {format(avg)}</span>}
            <span>最高 {format(max)}</span>
          </div>
        ))}
      </div>
      {!summaryOnly && <>
      <svg ref={ref} viewBox={`0 0 ${width} 185`} role="img" aria-label={title + ' 历史曲线'}
        aria-describedby={summary} tabIndex={0}
        onMouseMove={(event) => {
          const rect = event.currentTarget.getBoundingClientRect();
          const at = (event.clientX - rect.left) * width / (rect.width || width);
          setCursor(points.reduce((best, p, i) =>
            Math.abs(x(p.time) - at) < Math.abs(x(points[best].time) - at) ? i : best, 0));
        }}
        onMouseLeave={() => setCursor(null)}
        onFocus={() => setCursor(points.length - 1)} onBlur={() => setCursor(null)}
        onKeyDown={(event) => {
          if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
          event.preventDefault();
          setCursor(Math.min(points.length - 1, Math.max(0, index + (event.key === 'ArrowLeft' ? -1 : 1))));
        }}>
        {ticks.map((v) => (
          <g key={v}>
            <line className="grid" x1={left} x2={right} y1={y(v)} y2={y(v)} />
            <text x={left - 6} y={y(v) + 4} textAnchor="end">{format(v)}</text>
          </g>
        ))}
        {Array.from({ length: divisions + 1 }, (_, i) => {
          const time = from + i * (to - from) / divisions;
          return <text key={i} textAnchor="middle" x={x(time)} y={179}>{to - from < 240_000
            ? new Date(time).toLocaleTimeString('zh-CN', { hour12: false }) : formatClock(time)}</text>;
        })}
        {lines.map(({ key, runs, end }, i) => (
          <g key={key} className={'line-' + i}>
            {runs.map((run) => {
              const first = x(run[0].time);
              const last = x(run[run.length - 1].time);
              const path = (field: keyof Stat) => run.map((p) => x(p.time) + ',' + y(p[field] ?? p.max)).join(' ');
              const edge = run.length === 1 ? 3 : 0;
              return (
                <g key={run[0].time}>
                  <polygon points={`${first - edge},${bottom} ${path('max')} ${last + edge},${bottom}`} opacity=".13" />
                  {run.length === 1
                    ? <circle cx={first} cy={y(run[0].avg ?? run[0].max)} r="3" />
                    : <polyline points={path(peaksOnly ? 'max' : 'avg')} fill="none" stroke="currentColor" strokeWidth="2" />}
                </g>
              );
            })}
            {end && lines.length > 1 && <text x={x(end.time) + 5} y={labels[i] + 4}>{METRIC[key]}</text>}
          </g>
        ))}
        {reading && <line x1={x(reading.time)} x2={x(reading.time)} y1={10} y2={bottom} stroke="currentColor" />}
      </svg>
      <div className="reading" aria-live="polite">
        {reading && <>
          {new Date(reading.time).toLocaleTimeString('zh-CN', { hour12: false })}
          {metrics.map((key) => (
            <span key={key}>{METRIC[key]} {!peaksOnly && <>平均 {format(reading[key]?.avg)} · </>}最高 {format(reading[key]?.max)}</span>
          ))}
        </>}
      </div>
      </>}
    </section>
  );
}
