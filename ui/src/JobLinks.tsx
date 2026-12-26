import { createContext, useContext } from 'react';
import type { useMachines } from './hooks';
import { repoKey, repoName } from './text';
import type { Alert, AppState, Job, JobLink, RepoId } from './types';

/** Direct links preserve their source page until Back. */
export type Page = { view: 'pr' | 'actions'; target?: JobLink } | { view: 'machine'; id?: string };

interface Navigation {
  fleet: ReturnType<typeof useMachines>;
  links: JobLink[];
  alerts: Alert[];
  state: AppState;
  page: Page;
  previous?: Page['view'];
  open: (page: Page, source: HTMLElement) => void;
  back?: () => void;
}

export const NavigationContext = createContext<Navigation | null>(null);

/** Shared by PR rows, job details and runner rows. */
export function useNavigation() {
  const navigation = useContext(NavigationContext);
  if (!navigation) throw new Error('Missing navigation context');
  return navigation;
}

/** Look up the core result, ignoring a removed destination even before the next links event. */
export function useJobMachine(repo: RepoId, job: Job) {
  const { links, fleet } = useNavigation();
  const link = links.find((l) => l.job_id === job.id && repoKey(l.repo) === repoKey(repo));
  if (link?.kind !== 'matched') return { link };
  return { link, machine: fleet.machines.find((m) => m.id === link.machine_id) };
}

/** A sibling of the disclosure button so both targets work with the keyboard. */
export function MachineLink({ repo, job, list }: { repo: RepoId; job: Job; list?: boolean }) {
  const { open } = useNavigation();
  const { link, machine } = useJobMachine(repo, job);
  const label = list ? (job.name ?? '未命名 job') + ' · ' : '';
  if (link?.kind === 'ambiguous') return <span className="meta">{label}无法确定（{link.count} 个候选）</span>;
  if (!link || !machine) return null;
  return (
    <button type="button" onClick={(e) => open({ view: 'machine', id: machine.id }, e.currentTarget)}>
      {label}{machine.name}{link.stale && ' · 数据已过期'}
    </button>
  );
}

/** Only core selects the current job. */
export function RunningJob({ id, directory }: { id: string; directory: string }) {
  const { links, state, open } = useNavigation();
  const link = links.find((l) => l.kind === 'matched' && l.reverse && l.machine_id === id && l.directory === directory);
  if (link?.kind !== 'matched') return null;
  const repo = state.monitor.repos.find((r) => repoKey(r.repo) === repoKey(link.repo));
  const { target } = link;
  const runs = 'pr' in target
    ? repo?.prs.find((pr) => pr.number === target.pr)?.runs
    : repo?.actions.filter((run) => run.id === target.action);
  const job = runs?.flatMap((run) => run.jobs ?? []).find((j) => j.id === link.job_id);
  if (!job) return null;
  const label = 'pr' in target ? `#${target.pr}` : `Actions #${runs?.[0]?.run_number ?? target.action}`;
  return (
    <button onClick={(e) => open({ view: 'pr' in target ? 'pr' : 'actions', target: link }, e.currentTarget)}>
      {repoName(link.repo)} {label} · {job.name ?? '未命名 job'}{link.stale && ' · 数据已过期'}
    </button>
  );
}
