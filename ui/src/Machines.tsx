import { useState } from 'react';
import * as api from './api';
import { AlertOptions, MachineAlerts } from './Alerts';
import { RunningJob, useNavigation } from './JobLinks';
import { useAction, useNow } from './hooks';
import { Notices } from './parts';
import { ContainerList } from './ContainerList';
import { MachineCharts } from './MachineCharts';
import { bytes, CONNECTION, cores, diskLabel, FAILURE, formatClock, formatDuration, INSTALL, RUNNER, runnerSummary, usage } from './text';
import type { AppState, MachineState, RunnerSample } from './types';

/** Machine monitoring is available without GitHub authentication. */
export function Machines({ state }: { state: AppState }) {
  const { fleet: { loading, failed, machines }, page, previous, back } = useNavigation();
  const [selected, setSelected] = useState<string | null>(page.view === 'machine' ? page.id ?? null : null);
  const [editing, setEditing] = useState(false);
  const now = useNow(machines.some((m) => m.stale || m.id === selected));
  const machine = machines.find((m) => m.id === selected);
  const open = (id: string | null) => {
    setSelected(id);
    setEditing(false);
  };
  if (failed) return <p className="center" role="alert">无法读取机器列表，请重新打开机器页面。</p>;
  if (loading && !machines.length) return <p role="status">正在加载机器…</p>;
  return (
    <main className="machines">
      <Notices state={state} />
      {back && !editing && <button onClick={back}>← 返回 {previous === 'actions' ? 'Actions' : 'PR'}</button>}
      {editing ? <MachineForm machine={machine} onClose={open} />
        : machine ? (
          <MachineDetail key={machine.id} machine={machine} now={now}
            onBack={() => open(null)} linked={!!back} onEdit={() => setEditing(true)} />
        ) : (
          <>
            <div className="toolbar">
              <h1 className="name">CI 机器</h1>
              <button className="primary" onClick={() => { open(null); setEditing(true); }}>添加机器</button>
            </div>
            {!machines.length && <p className="empty">还没有监控任何机器</p>}
            <ul aria-label="机器列表">
              {machines.map((m) => (
                <li key={m.id}>
                  <button className="machine-card" onClick={() => open(m.id)}>
                    <span className="toolbar"><strong className="name">{m.name}</strong><Status machine={m} now={now} /></span>
                    <MachineAlerts id={m.id} now={now} />
                    <Vitals machine={m} />
                    <span className="meta">{runnerSummary(m)}</span>
                  </button>
                </li>
              ))}
            </ul>
            <AlertOptions settings={state.settings} />
          </>
        )}
    </main>
  );
}

function MachineForm({ machine, onClose }: { machine?: MachineState; onClose: (id: string | null) => void }) {
  const [name, setName] = useState(machine?.name ?? '');
  const [target, setTarget] = useState(machine?.target ?? '');
  const { busy, error, run } = useAction();
  return (
    <form className="machine-form" onSubmit={(event) => {
      event.preventDefault();
      void run(async () => {
        if (machine) {
          await api.updateMachine(machine.id, name, target);
          onClose(machine.id);
        } else onClose(await api.addMachine(name, target));
      });
    }}>
      <h1>{machine ? '修改机器' : '添加机器'}</h1>
      <p>请先在 CI 机器上安装 agent，将占位符换成实际用户名。</p>
      <code>{INSTALL}</code>
      <p>SSH 目标可以是 ~/.ssh/config 中的别名、主机名或用户@主机。请先在终端执行一次 <code>ssh &lt;目标&gt;</code>，核对主机指纹并确认可以免密登录。</p>
      <label>名称（可空）<input value={name} onChange={(e) => setName(e.target.value)} /></label>
      <label>SSH 目标<input required spellCheck={false} value={target} onChange={(e) => setTarget(e.target.value)} /></label>
      {error && <p role="alert" className="field-error">{error}</p>}
      <div className="toolbar">
        <button className="primary" disabled={busy || !target.trim()}>保存</button>
        <button type="button" disabled={busy} onClick={() => onClose(machine?.id ?? null)}>取消</button>
      </div>
    </form>
  );
}

function Status({ machine, now }: { machine: MachineState; now: number }) {
  const { connection, stale, last_sample_at } = machine;
  return (
    <>
      <span className={connection.status === 'connected' ? 'online' : 'stale'}>{CONNECTION[connection.status]}</span>
      {stale && <span className="stale">数据已过期 · {last_sample_at == null ? '—' : formatDuration(now - last_sample_at) + '前'}</span>}
    </>
  );
}

function Vitals({ machine }: { machine: MachineState }) {
  const host = machine.sample?.host;
  const disks = host?.disks?.slice().sort((a, b) => (usage(b) ?? -1) - (usage(a) ?? -1));
  return (
    <span className="vitals">
      <span>CPU {cores(host?.cpu?.busy, machine.hello?.cpu_cores)}</span>
      <span>内存 {host?.memory ? bytes(host.memory.used) + ' / ' + bytes(host.memory.total) : '—'}</span>
      <span>最满磁盘 {disks?.length ? diskLabel(disks[0]) : '—'}</span>
    </span>
  );
}

function MachineDetail({ machine, now, onBack, onEdit, linked }: {
  machine: MachineState; now: number; onBack: () => void; onEdit: () => void; linked: boolean;
}) {
  const { id, name, target, hello, sample, connection, clock_skewed, clock_offset_ms } = machine;
  const { busy, error, run } = useAction();
  const [confirm, setConfirm] = useState(false);
  const host = sample?.host;
  return (
    <>
      <div className="toolbar">
        {!linked && <button onClick={onBack}>← 返回列表</button>}
        <span className="spacer" />
        <button onClick={onEdit}>修改</button>
        <button onClick={() => setConfirm(true)}>移除</button>
      </div>
      {confirm && (
        <div className="toolbar notice warning">
          确定停止监控并移除 {name}？
          <button disabled={busy} onClick={() => void run(async () => { await api.removeMachine(id); onBack(); })}>确认移除</button>
          <button disabled={busy} onClick={() => setConfirm(false)}>取消</button>
        </div>
      )}
      {error && <p className="field-error" role="alert">{error}</p>}
      <div className="toolbar"><h1 className="name">{name}</h1><Status machine={machine} now={now} /></div>
      <p className="meta"><span>{target}</span><span>{hello?.hostname}</span></p>
      <div className="vitals"><MachineAlerts id={id} now={now} /></div>
      {connection.status === 'waiting' && (
        <div className="notice warning">
          <p role="alert">{FAILURE[connection.reason]}</p>
          {connection.reason === 'agent_missing' && <p><code>{INSTALL}</code></p>}
          {connection.stderr && <details className="log"><summary>SSH 原文</summary><pre>{connection.stderr}</pre></details>}
          <div className="toolbar">
            {formatClock(connection.retry_at)} 自动重试
            <button disabled={busy} onClick={() => void run(() => api.retryMachine(id))}>立即重试</button>
          </div>
        </div>
      )}
      {clock_skewed && <p className="notice warning">机器时钟偏差 {formatDuration(Math.abs(clock_offset_ms))}，已换算为本地时间。</p>}
      <Vitals machine={machine} />
      <div className="vitals">
        <span>接收 {bytes(host?.network?.received, true)} · 发送 {bytes(host?.network?.sent, true)}</span>
        <span>读取 {bytes(host?.disk_io?.read, true)} · 写入 {bytes(host?.disk_io?.written, true)}</span>
        <span>负载（1 / 5 / 15 分）{host?.load ? [host.load.one, host.load.five, host.load.fifteen].map((n) => n.toFixed(2)).join(' / ') : '—'}</span>
      </div>
      <h2>磁盘</h2>
      <div className="toolbar">{host?.disks?.length ? host.disks.map((d) => (
        <span key={d.mount}>{diskLabel(d)} · 可用 {bytes(d.space?.available)}</span>
      )) : '—'}</div>
      <h2>Runner</h2>
      {sample?.processes_restricted && <p className="notice warning">hidepid 限制进程可见性，无法判断 runner 状态。</p>}
      {!sample?.runners.length && !sample?.processes_restricted && <p>{runnerSummary(machine)}</p>}
      <ul>{sample?.runners.map((r) => <Runner id={id} key={r.directory} runner={r} now={now} />)}</ul>
      <p className="help">「空闲」只表示本机进程在运行，无法确认 GitHub 连接。job 占用不含 Docker 容器，内存合计为约数，共享内存可能重复计算。</p>
      {host?.containers && <ContainerList data={host.containers} />}
      <MachineCharts key={target + ':' + hello?.start_id} machine={machine} />
    </>
  );
}

function Runner({ id, runner, now }: { id: string; runner: RunnerSample; now: number }) {
  const { name, state, registered, directory, job } = runner;
  return (
    <li className="runner">
      <strong>{name ?? directory}</strong> {registered ? '' : '未登记'} · {state ? RUNNER[state] : '—'}
      {name && <>{' '}<span className="meta">{directory}</span></>}
      <RunningJob id={id} directory={directory} />
      {(job || state === 'busy') && (
        <div className="vitals">
          <span>已运行 {job?.started_at == null ? '—' : formatDuration(now - job.started_at)}</span>
          <span>CPU {cores(job?.cpu)}</span>
          <span>内存合计 {job?.memory == null ? '—' : '约 ' + bytes(job.memory)}</span>
          <span>进程 {job?.processes ?? '—'}</span>
        </div>
      )}
    </li>
  );
}
