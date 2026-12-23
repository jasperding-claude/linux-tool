import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { AppState, JobLog, RepoId, Settings } from './types';

export const getState = () => invoke<AppState>('get_state');
export const setToken = (token: string) => invoke<void>('set_token', { token });
export const clearToken = () => invoke<void>('clear_token');
export const addRepo = (input: string) => invoke<void>('add_repo', { input });
export const removeRepo = (repo: RepoId) => invoke<void>('remove_repo', { repo });
export const updateSettings = (settings: Settings) => invoke<void>('update_settings', { settings });
export const refresh = () => invoke<void>('refresh');
export const openPrDetail = (repo: RepoId, number: number) => invoke<void>('open_pr_detail', { repo, number });
export const closePrDetail = () => invoke<void>('open_pr_detail', {});
export const getJobLog = (repo: RepoId, jobId: number) => invoke<JobLog>('get_job_log', { repo, jobId });
export const openOnGitHub = (url: string) => invoke<void>('open_on_github', { url });
export const sendTestNotification = () => invoke<void>('send_test_notification');

/** Calls `listener` with every new state. Resolves to a function that stops it. */
export const onStateChanged = (listener: (state: AppState) => void) =>
  listen<AppState>('state_changed', (event) => listener(event.payload));
