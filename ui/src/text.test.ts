import { describe, expect, it } from 'vitest';
import { elapsed, formatAgo, formatDuration, plainLog, totalElapsed } from './text';
import { run } from './fixtures';

const start = Date.parse('2026-01-01T00:00:00Z');

describe('times', () => {
  it('formats durations', () => {
    expect([-5, 0, 59_999, 60_000, 3_599_000, 3_600_000, 90_000_000].map(formatDuration)).toEqual([
      '0 秒', '0 秒', '59 秒', '1 分 0 秒', '59 分 59 秒', '1 小时 0 分', '25 小时 0 分',
    ]);
  });

  it('formats ages', () => {
    const ages = [-60, 0, 59, 60, 3600, 86_400].map((s) => formatAgo('2026-01-01T00:00:00Z', start + s * 1000));
    expect(ages).toEqual(['刚刚', '刚刚', '刚刚', '1 分钟前', '1 小时前', '1 天前']);
  });

  it('only counts what really ran', () => {
    expect(elapsed(run({ status: 'running' }), start + 5000)).toBe(5000);
    expect(elapsed(run({ status: 'queued' }), start + 5000)).toBeNull();
    expect(elapsed(run({ started_at: null }), start)).toBeNull();
    expect(elapsed(run({ status: 'passed' }), start + 5000)).toBeNull();
  });

  it('adds up overlapping runs by the clock', () => {
    const done = run({ status: 'passed', completed_at: '2026-01-01T00:00:10Z' });
    expect(totalElapsed([], start)).toBeNull();
    expect(totalElapsed([done, run({ status: 'queued' })], start + 60_000)).toBe(10_000);
    expect(totalElapsed([done, run()], start + 60_000)).toBe(60_000);
  });
});

it('removes terminal codes only', () => {
  expect(plainLog('\u001b[1;31mred\u001b[0m [0m kept\u001b[2K')).toBe('red [0m kept');
});
