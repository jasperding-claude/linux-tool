import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Alert, AppState, AvailableRepos, DetailTarget, History, JobLink, MachineState, JobLog, RepoId, Settings } from './types';

export const appVersion = () => invoke<string>('app_version');
export const getState = () => invoke<AppState>('get_state');
export const setToken = (token: string) => invoke<void>('set_token', { token });
export const clearToken = () => invoke<void>('clear_token');
export const addRepo = (input: string) => invoke<void>('add_repo', { input });
export const listAvailableRepos = () => invoke<AvailableRepos>('list_available_repos');
export const addRepos = (repos: RepoId[]) => invoke<void>('add_repos', { repos });
export const removeRepo = (repo: RepoId) => invoke<void>('remove_repo', { repo });
export const updateSettings = (settings: Settings) => invoke<void>('update_settings', { settings });
export const refresh = () => invoke<void>('refresh');
export const openDetail = (repo: RepoId, target: DetailTarget) => invoke<void>('open_detail', { repo, target });
export const closeDetail = () => invoke<void>('open_detail', {});
export const getJobLog = (repo: RepoId, jobId: number) => invoke<JobLog>('get_job_log', { repo, jobId });
export const openOnGitHub = (url: string) => invoke<void>('open_on_github', { url });
export const sendTestNotification = () => invoke<void>('send_test_notification');

/** Calls `listener` with every new state. Resolves to a function that stops it. */
export const onStateChanged = (listener: (state: AppState) => void) =>
  listen<AppState>('state_changed', (event) => listener(event.payload));

export const getMachines = () => invoke<MachineState[]>('get_machines');
export const addMachine = (name: string, target: string) => invoke<string>('add_machine', { name, target });
export const updateMachine = (id: string, name: string, target: string) =>
  invoke<void>('update_machine', { id, name, target });
export const removeMachine = (id: string) => invoke<void>('remove_machine', { id });
export const retryMachine = (id: string) => invoke<void>('retry_machine', { id });
export const getMachineHistory = (id: string, from: number, to: number, maxPoints: number) =>
  invoke<History>('get_machine_history', { id, from, to, maxPoints });
export const onMachineChanged = (listener: (state: MachineState) => void) =>
  listen<MachineState>('machine_changed', (event) => listener(event.payload));

export const getJobLinks = () => invoke<JobLink[]>('get_job_links');
export const onJobLinksChanged = (listener: (links: JobLink[]) => void) =>
  listen<JobLink[]>('job_links_changed', (event) => listener(event.payload));

export const getAlerts = () => invoke<Alert[]>('get_alerts');
export const onAlertsChanged = (listener: (alerts: Alert[]) => void) =>
  listen<Alert[]>('alerts_changed', (event) => listener(event.payload));
