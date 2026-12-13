<script lang="ts">
  import { stageClass, stageShortName } from './quartusStages';
  import { onDestroy, onMount } from 'svelte';
  import { Badge, Button, EmptyState, Icon, Tabs } from '@ui';
  import QuartusVmCard from './QuartusVmCard.svelte';
  import { errorMessage } from './backend';
  import {
    quartusNotifyPermission,
    quartusNotifySettingsGet,
    quartusNotifySettingsSet,
    quartusNotifyTakeFocus,
    quartusVmCancelJob,
    quartusVmJobEvents,
    quartusVmStartJobNow,
    quartusVmPauseJob,
    quartusVmReorderQueue,
    quartusVmConfigGet,
    quartusVmStatus,
  } from './tau-api';
  import { listen } from '@tauri-apps/api/event';
  import type {
    ActiveFitSummary,
    FitDetailItem,
    FitEventsResult,
    FitJobSummary,
    FitPhaseInfo,
    FitStatusResult,
    QuartusNotifySettings,
    QuartusVmConfig,
    VmConfigResult,
    VmFolderUsage,
    VmProcessInfo,
  } from './types';

  export let onStatusChange: (badge: 'idle' | 'busy' | 'warn' | 'err' | null) => void = () => {};

  type TabId = 'monitor' | 'queue' | 'history' | 'folders' | 'config';
  type AlertItem = {
    id: string;
    signature: string;
    tone: 'danger' | 'warn' | 'info' | 'accent';
    icon: string;
    title: string;
    detail: string;
  };
  type CustomFitDetail = FitDetailItem & { id: string };

  const REFRESH_OPTIONS = [
    { secs: 0, label: 'Off (Manual)', short: 'Off' },
    { secs: 5, label: 'Every 5s', short: '5s' },
    { secs: 10, label: 'Every 10s', short: '10s' },
    { secs: 30, label: 'Every 30s', short: '30s' },
    { secs: 60, label: 'Every 60s', short: '60s' },
  ] as const;

  const LS_REFRESH_KEY = 'apdt.qv.refreshSecs';
  const LS_DISMISSED_ALERTS_KEY = 'apdt.qv.dismissedAlerts';
  const LS_CUSTOM_DETAILS_KEY = 'apdt.qv.customDetails';

  let tab: TabId = 'monitor';
  let notify: QuartusNotifySettings | null = null;
  let notifyPermission = 'granted';
  let notifyBusy = false;
  let focusJobId = '';
  let unlistenNotified: (() => void) | null = null;
  let config: QuartusVmConfig | null = null;
  let status: FitStatusResult | null = null;
  let loading = false;
  let cancelingJobId = '';
  let startingJobId = '';
  let pausingJobId = '';
  let reordering = false;
  let notice: { tone: 'ok' | 'warn'; text: string } | null = null;
  let noticeTimer: ReturnType<typeof setTimeout> | null = null;
  function showNotice(tone: 'ok' | 'warn', text: string) {
    notice = { tone, text };
    if (noticeTimer) clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = null), tone === 'warn' ? 12000 : 6000);
  }
  const jobName = (id: string) => {
    const j = status?.recent_jobs?.find((x) => x.job_id === id);
    return j?.label || id;
  };
  let dragId = '';
  let dropIndex = -1;
  /** The order just chosen, shown until the VM answers so the list does not jump back. */
  let localOrder: string[] | null = null;
  type HistoryFilter = 'all' | 'succeeded' | 'failed' | 'canceled' | 'lost';
  const HISTORY_FILTERS: { id: HistoryFilter; label: string }[] = [
    { id: 'all', label: 'All' },
    { id: 'succeeded', label: 'Succeeded' },
    { id: 'failed', label: 'Failed' },
    { id: 'canceled', label: 'Canceled' },
    { id: 'lost', label: 'Lost' },
  ];
  let historyFilter: HistoryFilter = 'all';

  type PhaseRow = { id: string; secs: number | null; peak: string | null; done: boolean };
  type JobSummary = {
    phases: PhaseRow[];
    queueSecs: number | null;
    runSecs: number | null;
    totalSecs: number | null;
    firstError: string | null;
    failReason: string | null;
    phaseAtEnd: string | null;
    settings: 'confirmed' | 'mismatch' | null;
  };
  let detailOpen: Record<string, boolean> = {};
  let detailLoading: Record<string, boolean> = {};
  let detailError: Record<string, string> = {};
  let details: Record<string, JobSummary> = {};

  const TERMINAL_STATES = ['succeeded', 'failed', 'canceled', 'lost'];
  const isFinished = (job: FitJobSummary) => TERMINAL_STATES.includes(job.state);

  function secsBetween(a: string | null | undefined, b: string | null | undefined): number | null {
    if (!a || !b) return null;
    const x = Date.parse(a);
    const y = Date.parse(b);
    return Number.isFinite(x) && Number.isFinite(y) && y >= x ? Math.round((y - x) / 1000) : null;
  }

  /** `1h 12m 05s`, `4m 20s`, `38s`. */
  function fmtDur(secs: number | null | undefined): string {
    if (secs == null) return '—';
    const s = Math.max(0, Math.round(secs));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const r = s % 60;
    if (h > 0) return `${h}h ${String(m).padStart(2, '0')}m ${String(r).padStart(2, '0')}s`;
    if (m > 0) return `${m}m ${String(r).padStart(2, '0')}s`;
    return `${r}s`;
  }

  /** Queue wait, run time and total from the job's own timestamps (no extra VM call). */
  function jobTimes(job: FitJobSummary) {
    const queue = secsBetween(job.queued_at, job.started_at);
    const paused = job.paused_secs ?? 0;
    const wall = secsBetween(job.started_at, job.finished_at);
    // Time spent paused is not compile time.
    const run = wall != null ? Math.max(0, wall - paused) : null;
    const total = secsBetween(job.queued_at, job.finished_at) ?? (queue != null && wall != null ? queue + wall : null);
    return { queue, run, total, paused };
  }

  function summarize(job: FitJobSummary, res: FitEventsResult): JobSummary {
    const evs = res.events ?? [];
    const num = (v: unknown) => (typeof v === 'number' ? v : null);
    const str = (v: unknown) => (typeof v === 'string' && v ? v : null);
    const times = jobTimes(job);
    const started = evs.find((e) => e.kind === 'started');
    const end = evs.find((e) => TERMINAL_STATES.includes(e.kind));
    const phases: PhaseRow[] = [];
    for (const e of evs) {
      const id = str(e.data?.phase);
      if (!id) continue;
      if (e.kind === 'phase_started') {
        phases.push({ id, secs: null, peak: null, done: false });
      } else if (e.kind === 'phase_finished') {
        const open = [...phases].reverse().find((p) => p.id === id && !p.done);
        const row = open ?? { id, secs: null, peak: null, done: false };
        row.secs = num(e.data?.elapsed_secs);
        row.peak = str(e.data?.peak_memory);
        row.done = true;
        if (!open) phases.push(row);
      }
    }
    const errEv = evs.find((e) => e.kind === 'error_seen');
    const firstErr = str(end?.data?.first_error) ?? str(errEv?.data?.message);
    const settingsEv = evs.find((e) => e.kind === 'settings_confirmed' || e.kind === 'settings_mismatch');
    return {
      phases,
      queueSecs: num(started?.data?.queue_wait_secs) ?? times.queue,
      runSecs: num(end?.data?.duration_secs) != null ? Math.max(0, (num(end?.data?.duration_secs) as number) - times.paused) : times.run,
      totalSecs: times.total,
      firstError: firstErr,
      failReason: str(end?.data?.fail_reason),
      phaseAtEnd: str(end?.data?.phase_at_end),
      settings: settingsEv ? (settingsEv.kind === 'settings_confirmed' ? 'confirmed' : 'mismatch') : null,
    };
  }

  async function toggleDetail(job: FitJobSummary) {
    const id = job.job_id;
    detailOpen = { ...detailOpen, [id]: !detailOpen[id] };
    if (!detailOpen[id] || details[id] || detailLoading[id]) return;
    detailLoading = { ...detailLoading, [id]: true };
    detailError = { ...detailError, [id]: '' };
    try {
      const res = await quartusVmJobEvents(id);
      details = { ...details, [id]: summarize(job, res) };
    } catch (e) {
      detailError = { ...detailError, [id]: errorMessage(e) };
    } finally {
      detailLoading = { ...detailLoading, [id]: false };
    }
  }

  async function pauseJob(jobId: string, resume: boolean) {
    pausingJobId = jobId;
    sshError = '';
    const before = status?.recent_jobs?.find((j) => j.job_id === jobId);
    const name = jobName(jobId);
    try {
      status = await quartusVmPauseJob(jobId, resume);
      lastUpdated = new Date().toLocaleTimeString([], {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
      const after = status?.recent_jobs?.find((j) => j.job_id === jobId);
      if (!after) {
        showNotice('warn', `${name} is no longer in the job list (it may have started or finished).`);
      } else if (!resume && !after.paused) {
        showNotice('warn', `The VM did not confirm the pause of ${name}. Refresh and check its state.`);
      } else if (resume && after.paused) {
        showNotice('warn', `${name} is still paused on the VM. Refresh and try again.`);
      } else if (!resume) {
        const legacy = before?.state === 'queued' && after.queue_ctl === false;
        showNotice(
          legacy ? 'warn' : 'ok',
          before?.state === 'running'
            ? `Paused ${name}: it is frozen (memory kept, no CPU) until you resume it.`
            : legacy
              ? `Held ${name}, but it was queued by an older apdt, so the VM may still start it. Resubmit it to make Hold work.`
              : `Held ${name}: it is out of the line, so the jobs behind it can start. Resume puts it back in its place.`,
        );
      } else {
        showNotice('ok', `Resumed ${name}.`);
      }
    } catch (e) {
      sshError = errorMessage(e);
      showNotice('warn', `Could not ${resume ? 'resume' : 'pause'} ${name}: ${errorMessage(e)}`);
    } finally {
      pausingJobId = '';
    }
  }
  /** The job record for an id, from the status list (carries the paused flag). */
  function jobRecord(id: string | null | undefined): FitJobSummary | undefined {
    return id ? status?.recent_jobs?.find((j) => j.job_id === id) : undefined;
  }
  function isPaused(id: string | null | undefined): boolean {
    return jobRecord(id)?.paused === true;
  }
  function pausedFor(id: string | null | undefined): number {
    return jobRecord(id)?.paused_secs ?? 0;
  }

  /** How long ago an ISO time was, as `12m 04s`; `—` when unknown. */
  function ago(iso: string | null | undefined): string {
    if (!iso) return '—';
    const t = Date.parse(iso);
    return Number.isFinite(t) ? fmtDur(Math.max(0, Math.round((Date.now() - t) / 1000))) : '—';
  }

  /** Waiting jobs in start order: the order set by drag and drop (`queue_rank`), then arrival. */
  function inStartOrder(jobs: FitJobSummary[], local: string[] | null): FitJobSummary[] {
    const idx = (id: string) => (local ? local.indexOf(id) : -1);
    return [...jobs].sort((a, b) => {
      if (local && idx(a.job_id) >= 0 && idx(b.job_id) >= 0) return idx(a.job_id) - idx(b.job_id);
      const ra = a.queue_rank ?? Number.MAX_SAFE_INTEGER;
      const rb = b.queue_rank ?? Number.MAX_SAFE_INTEGER;
      if (ra !== rb) return ra - rb;
      return (a.queued_at ?? '').localeCompare(b.queued_at ?? '') || a.job_id.localeCompare(b.job_id);
    });
  }

  async function saveQueueOrder(ids: string[]) {
    reordering = true;
    localOrder = ids;
    sshError = '';
    try {
      status = await quartusVmReorderQueue(ids);
      lastUpdated = new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
      const queued = (status?.recent_jobs ?? []).filter((j) => j.state === 'queued');
      const got = inStartOrder(queued, null)
        .map((j) => j.job_id)
        .filter((id) => ids.includes(id));
      const want = ids.filter((id) => queued.some((j) => j.job_id === id));
      const legacy = queued.filter((j) => want.includes(j.job_id) && j.queue_ctl === false);
      if (got.join() !== want.join()) {
        showNotice('warn', 'The VM did not keep the new order. Refresh and try again.');
      } else if (legacy.length) {
        showNotice(
          'warn',
          `Order saved, but ${legacy.map((j) => j.label || j.job_id).join(', ')} ${legacy.length === 1 ? 'was' : 'were'} queued by an older apdt, so the VM may not follow it for ${legacy.length === 1 ? 'that job' : 'those jobs'}. Resubmit to make it apply.`,
        );
      } else {
        showNotice('ok', `Queue order saved: ${want.map(jobName).join(' › ')}.`);
      }
    } catch (e) {
      sshError = errorMessage(e);
      showNotice('warn', `Could not change the queue order: ${errorMessage(e)}`);
    } finally {
      localOrder = null;
      reordering = false;
    }
  }

  function moveQueued(id: string, delta: number) {
    const ids = waitingJobs.map((j) => j.job_id);
    const from = ids.indexOf(id);
    const to = from + delta;
    if (from < 0 || to < 0 || to >= ids.length) return;
    ids.splice(to, 0, ...ids.splice(from, 1));
    void saveQueueOrder(ids);
  }

  // Pointer-based dragging (not HTML5 drag and drop, which the desktop webviews intercept for file drops).
  let pendingId = '';
  let dragStartY = 0;
  function onQueuePointerDown(e: PointerEvent, id: string) {
    if (e.button !== 0 || waitingJobs.length < 2 || reordering) return;
    if ((e.target as HTMLElement).closest('button, a, input, select, summary, code')) return;
    pendingId = id;
    dragStartY = e.clientY;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function onQueuePointerMove(e: PointerEvent) {
    if (!pendingId) return;
    if (!dragId) {
      if (Math.abs(e.clientY - dragStartY) < 5) return;
      dragId = pendingId;
    }
    const items = Array.from(((e.currentTarget as HTMLElement).parentElement as HTMLElement).children) as HTMLElement[];
    let at = items.length;
    for (let i = 0; i < items.length; i++) {
      const r = items[i].getBoundingClientRect();
      if (e.clientY < r.top + r.height / 2) {
        at = i;
        break;
      }
    }
    dropIndex = at;
  }
  function endQueueDrag(e: PointerEvent, commit: boolean) {
    const id = dragId;
    const at = dropIndex;
    pendingId = '';
    dragId = '';
    dropIndex = -1;
    try {
      (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
    } catch {
      /* capture already released */
    }
    if (!commit || !id || at < 0) return;
    const ids = waitingJobs.map((j) => j.job_id);
    const from = ids.indexOf(id);
    if (from < 0) return;
    ids.splice(from, 1);
    ids.splice(at > from ? at - 1 : at, 0, id);
    if (ids.join() !== waitingJobs.map((j) => j.job_id).join()) void saveQueueOrder(ids);
  }

  async function startJobNow(jobId: string) {
    startingJobId = jobId;
    sshError = '';
    try {
      status = await quartusVmStartJobNow(jobId);
      lastUpdated = new Date().toLocaleTimeString([], {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
    } catch (e) {
      sshError = errorMessage(e);
    } finally {
      startingJobId = '';
    }
  }
  let sshError = '';
  let lastUpdated = '';

  let autoRefreshSecs = 0;
  let refreshMenuOpen = false;
  let refreshSplitEl: HTMLDivElement | undefined;
  let pollTimer: ReturnType<typeof setInterval> | null = null;

  let dismissedSignatures: Record<string, string> = {};
  let customDetailsByFit: Record<string, CustomFitDetail[]> = {};
  let addingDetailForFit: Record<string, boolean> = {};
  let draftLabelByFit: Record<string, string> = {};
  let draftValueByFit: Record<string, string> = {};

  function readStorageJson<T>(key: string, fallback: T): T {
    if (typeof window === 'undefined') return fallback;
    try {
      const raw = window.localStorage.getItem(key);
      return raw ? (JSON.parse(raw) as T) : fallback;
    } catch {
      return fallback;
    }
  }

  function writeStorageJson(key: string, value: unknown) {
    if (typeof window === 'undefined') return;
    try {
      window.localStorage.setItem(key, JSON.stringify(value));
    } catch {
      // Ignore storage quota/privacy failures cleanly.
    }
  }

  function onWindowPointerDown(e: PointerEvent) {
    if (!refreshMenuOpen || !refreshSplitEl) return;
    if (!refreshSplitEl.contains(e.target as Node)) {
      refreshMenuOpen = false;
    }
  }

  function onWindowKeyDown(e: KeyboardEvent) {
    if (!refreshMenuOpen) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      refreshMenuOpen = false;
    }
  }

  async function loadNotify() {
    try {
      notify = await quartusNotifySettingsGet();
      notifyPermission = await quartusNotifyPermission();
    } catch {
      notify = null;
    }
  }

  async function saveNotify(enabled: boolean, scope: string) {
    notifyBusy = true;
    try {
      notify = await quartusNotifySettingsSet(enabled, scope);
      notifyPermission = await quartusNotifyPermission();
    } catch (e) {
      sshError = errorMessage(e);
    } finally {
      notifyBusy = false;
    }
  }

  /** A notification was shown or clicked: open that job in the Jobs tab. */
  async function focusNotifiedJob() {
    try {
      const id = await quartusNotifyTakeFocus();
      if (id) {
        focusJobId = id;
        tab = recentJobs.find((j) => j.job_id === focusJobId && !isFinished(j)) ? 'queue' : 'history';
        void refreshStatus();
      }
    } catch {
      /* not running inside the desktop shell */
    }
  }

  /** `items: 4/13` and what a queued job waits on, from the matching active fit (opt-in markers / `waiting_on`). */
  function jobExtras(job: FitJobSummary): string[] {
    const fit = status?.active_fits?.find((f) => f.job_id === job.job_id);
    const out: string[] = [];
    if (fit?.items_label) out.push(fit.items_label);
    if (fit?.waiting_on) out.push(`waiting: ${fit.waiting_on}`);
    return out;
  }

  function etaLabel(job: FitJobSummary): string {
    const eta = status?.eta_by_job?.[job.job_id];
    if (!eta) return '';
    const m = Math.round(eta.remaining_secs / 60);
    const left = m >= 60 ? `${Math.floor(m / 60)}h${String(m % 60).padStart(2, '0')}m` : `${m}m`;
    return `~${left} left (${eta.label})`;
  }

  onMount(async () => {
    void loadNotify();
    void focusNotifiedJob();
    try {
      unlistenNotified = await listen('quartus-job-notified', () => {});
      if (typeof window !== 'undefined') window.addEventListener('focus', focusNotifiedJob);
    } catch {
      /* browser dev mode */
    }
    const savedRefresh = readStorageJson<number>(LS_REFRESH_KEY, 0);
    if (REFRESH_OPTIONS.some((o) => o.secs === savedRefresh)) {
      autoRefreshSecs = savedRefresh;
    }
    dismissedSignatures = readStorageJson<Record<string, string>>(LS_DISMISSED_ALERTS_KEY, {});
    customDetailsByFit = readStorageJson<Record<string, CustomFitDetail[]>>(LS_CUSTOM_DETAILS_KEY, {});

    if (typeof window !== 'undefined') {
      window.addEventListener('pointerdown', onWindowPointerDown);
      window.addEventListener('keydown', onWindowKeyDown);
    }

    try {
      const res = await quartusVmConfigGet();
      config = res.config;
      if (res.config.host?.trim()) {
        await refreshStatus();
      } else {
        onStatusChange(null);
      }
    } catch {
      onStatusChange(null);
    }
  });

  onDestroy(() => {
    unlistenNotified?.();
    if (typeof window !== 'undefined') window.removeEventListener('focus', focusNotifiedJob);
    stopPolling();
    if (typeof window !== 'undefined') {
      window.removeEventListener('pointerdown', onWindowPointerDown);
      window.removeEventListener('keydown', onWindowKeyDown);
    }
  });

  function stopPolling() {
    if (pollTimer) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }

  $: {
    stopPolling();
    if (autoRefreshSecs > 0 && tab !== 'config' && config?.host?.trim()) {
      pollTimer = setInterval(() => {
        if (!loading && !cancelingJobId) {
          void refreshStatus();
        }
      }, autoRefreshSecs * 1000);
    }
  }

  function setAutoRefreshSecs(secs: number) {
    autoRefreshSecs = secs;
    refreshMenuOpen = false;
    writeStorageJson(LS_REFRESH_KEY, secs);
  }

  async function refreshStatus() {
    if (!config?.host?.trim()) {
      status = null;
      sshError = '';
      onStatusChange(null);
      return;
    }
    loading = true;
    sshError = '';
    try {
      const next = await quartusVmStatus();
      status = next;
      lastUpdated = new Date().toLocaleTimeString([], {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
    } catch (e) {
      sshError = errorMessage(e);
    } finally {
      loading = false;
    }
  }

  async function handleConfigSaved(res: VmConfigResult) {
    config = res.config;
    if (res.config.host?.trim()) {
      await refreshStatus();
    } else {
      status = null;
      sshError = '';
      onStatusChange(null);
    }
  }

  async function cancelJob(jobId: string) {
    cancelingJobId = jobId;
    sshError = '';
    try {
      status = await quartusVmCancelJob(jobId);
      lastUpdated = new Date().toLocaleTimeString([], {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
    } catch (e) {
      sshError = errorMessage(e);
    } finally {
      cancelingJobId = '';
    }
  }

  function dismissAlert(al: AlertItem) {
    dismissedSignatures = {
      ...dismissedSignatures,
      [al.id]: al.signature,
    };
    writeStorageJson(LS_DISMISSED_ALERTS_KEY, dismissedSignatures);
  }

  function restoreDismissedAlerts() {
    dismissedSignatures = {};
    writeStorageJson(LS_DISMISSED_ALERTS_KEY, dismissedSignatures);
  }

  function fitKey(fit: ActiveFitSummary, idx: number): string {
    if (fit.job_id) return `job:${fit.job_id}`;
    return `${fit.source}:${fit.owner}:${fit.project ?? fit.label ?? idx}`;
  }

  /** One unique key per fit. Several external fits of the same project and owner would otherwise
   * share a key, and a keyed list with duplicate keys breaks the render (the page then freezes). */
  function uniqueFitKeys(fits: ActiveFitSummary[]): string[] {
    const seen = new Map<string, number>();
    return fits.map((fit, i) => {
      const base = fitKey(fit, i);
      const n = seen.get(base) ?? 0;
      seen.set(base, n + 1);
      return n === 0 ? base : `${base}~${n}`;
    });
  }

  function openAddDetail(key: string) {
    addingDetailForFit = { ...addingDetailForFit, [key]: true };
  }

  function cancelAddDetail(key: string) {
    addingDetailForFit = { ...addingDetailForFit, [key]: false };
    draftLabelByFit = { ...draftLabelByFit, [key]: '' };
    draftValueByFit = { ...draftValueByFit, [key]: '' };
  }

  function submitAddDetail(key: string) {
    const label = (draftLabelByFit[key] ?? '').trim() || 'Note';
    const value = (draftValueByFit[key] ?? '').trim();
    if (!value) return;
    const prev = customDetailsByFit[key] ?? [];
    const nextItem: CustomFitDetail = {
      id: `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      label,
      value,
    };
    customDetailsByFit = {
      ...customDetailsByFit,
      [key]: [...prev, nextItem],
    };
    writeStorageJson(LS_CUSTOM_DETAILS_KEY, customDetailsByFit);
    cancelAddDetail(key);
  }

  function removeCustomDetail(key: string, id: string) {
    const prev = customDetailsByFit[key] ?? [];
    const next = prev.filter((item) => item.id !== id);
    const updated = { ...customDetailsByFit };
    if (next.length > 0) updated[key] = next;
    else delete updated[key];
    customDetailsByFit = updated;
    writeStorageJson(LS_CUSTOM_DETAILS_KEY, customDetailsByFit);
  }

  function parseElapsedSecs(raw: string | null | undefined): number | null {
    if (!raw) return null;
    const trimmed = raw.trim();
    if (!trimmed) return null;
    let days = 0;
    let hms = trimmed;
    const dash = trimmed.indexOf('-');
    if (dash !== -1) {
      days = Number(trimmed.slice(0, dash));
      hms = trimmed.slice(dash + 1);
      if (!Number.isFinite(days)) return null;
    }
    const parts = hms.split(':').map((p) => Number(p));
    if (parts.some((n) => !Number.isFinite(n))) return null;
    if (parts.length === 2) return days * 86400 + parts[0] * 60 + parts[1];
    if (parts.length === 3) return days * 86400 + parts[0] * 3600 + parts[1] * 60 + parts[2];
    return null;
  }

  function detectPhaseFromCmd(cmd: string): { id: string; label: string } | null {
    const l = cmd.toLowerCase();
    if (l.includes('quartus_map') || l.includes('quartus_syn')) {
      return { id: 'map', label: 'Analysis & Synthesis' };
    }
    if (l.includes('quartus_fit')) return { id: 'fit', label: 'Fitter' };
    if (l.includes('quartus_asm')) return { id: 'asm', label: 'Assembler' };
    if (l.includes('quartus_sta')) return { id: 'sta', label: 'Timing Analyzer' };
    if (l.includes('quartus_eda')) return { id: 'eda', label: 'EDA Netlist Writer' };
    if (l.includes('quartus_cdb') || l.includes('--update_mif')) {
      return { id: 'cdb', label: 'MIF / DB Update' };
    }
    return null;
  }

  function deriveActiveFitsFallback(
    list: VmProcessInfo[],
    recentJobs: FitJobSummary[] | undefined,
  ): ActiveFitSummary[] {
    if (!list.length) return [];
    const groups = new Map<string, VmProcessInfo[]>();
    for (const p of list) {
      const k = p.source === 'apdt' ? `apdt:${p.job_id ?? p.pid}` : `ext:${p.user}:${p.pid}`;
      const arr = groups.get(k);
      if (arr) arr.push(p);
      else groups.set(k, [p]);
    }
    const out: ActiveFitSummary[] = [];
    for (const [, gProcs] of groups) {
      const first = gProcs[0];
      const shProc = gProcs.find((p) => p.command.includes('quartus_sh'));
      let activePhase: { id: string; label: string; proc: VmProcessInfo } | null = null;
      for (const p of gProcs) {
        const hit = detectPhaseFromCmd(p.command);
        if (hit) activePhase = { ...hit, proc: p };
      }
      const isFlowCompile = gProcs.some((p) => p.command.includes('--flow compile'));
      const skeleton = isFlowCompile
        ? [
            { id: 'map', label: 'Analysis & Synthesis' },
            { id: 'fit', label: 'Fitter' },
            { id: 'asm', label: 'Assembler' },
            { id: 'sta', label: 'Timing Analyzer' },
          ]
        : activePhase
          ? [{ id: activePhase.id, label: activePhase.label }]
          : [
              { id: 'map', label: 'Analysis & Synthesis' },
              { id: 'fit', label: 'Fitter' },
              { id: 'asm', label: 'Assembler' },
              { id: 'sta', label: 'Timing Analyzer' },
            ];
      const activeIdx = activePhase ? skeleton.findIndex((s) => s.id === activePhase!.id) : -1;
      const phases: FitPhaseInfo[] = skeleton.map((s, idx) => {
        if (activePhase && s.id === activePhase.id) {
          return {
            id: s.id,
            label: s.label,
            state: 'running',
            elapsed: activePhase.proc.elapsed,
            elapsed_secs: parseElapsedSecs(activePhase.proc.elapsed),
          };
        }
        if (activeIdx !== -1 && idx < activeIdx) {
          return { id: s.id, label: s.label, state: 'done', elapsed: null, elapsed_secs: null };
        }
        return { id: s.id, label: s.label, state: 'pending', elapsed: null, elapsed_secs: null };
      });
      const matchedJob = first.job_id ? recentJobs?.find((j) => j.job_id === first.job_id) : undefined;
      const totSecs = parseElapsedSecs(shProc?.elapsed ?? activePhase?.proc.elapsed ?? first.elapsed);
      out.push({
        source: first.source,
        job_id: first.job_id ?? null,
        label: first.job_label ?? matchedJob?.label ?? null,
        agent: matchedJob?.agent ?? (first.source === 'apdt' ? 'apdt' : null),
        project_name: matchedJob?.project_name ?? null,
        git_branch: matchedJob?.git_branch ?? null,
        project: first.job_label ?? matchedJob?.label ?? null,
        revision: null,
        owner: first.user,
        remote_dir: matchedJob?.remote_dir ?? null,
        state: 'running',
        current_phase: activePhase?.id ?? null,
        current_phase_label: activePhase?.label ?? null,
        current_step: null,
        total_elapsed: shProc?.elapsed ?? activePhase?.proc.elapsed ?? first.elapsed,
        total_elapsed_secs: totSecs,
        total_cpu_percent: gProcs.reduce((acc, p) => acc + p.cpu_percent, 0),
        total_mem_percent: gProcs.reduce((acc, p) => acc + p.mem_percent, 0),
        process_count: gProcs.length,
        started_at: matchedJob?.started_at ?? null,
        phases,
        details: [
          ...(first.job_id ? [{ label: 'Job ID', value: first.job_id }] : []),
          ...(matchedJob?.remote_dir ? [{ label: 'Build Directory', value: matchedJob.remote_dir }] : []),
          ...(shProc ? [{ label: 'Flow Command', value: shProc.command }] : []),
        ],
        log_tail: [],
        pids: gProcs.map((p) => p.pid),
      });
    }
    return out;
  }

  function procsForFit(fit: ActiveFitSummary, allProcs: VmProcessInfo[]): VmProcessInfo[] {
    if (fit.pids?.length) {
      const pidSet = new Set(fit.pids);
      const matched = allProcs.filter((p) => pidSet.has(p.pid));
      if (matched.length > 0) return matched;
    }
    if (fit.job_id) {
      return allProcs.filter((p) => p.job_id === fit.job_id);
    }
    return allProcs.filter((p) => p.source !== 'apdt' && p.user === fit.owner);
  }

  function phaseTimelineSegments(phases: FitPhaseInfo[]) {
    const timed = phases.filter((p) => (p.elapsed_secs ?? 0) > 0);
    const totalSecs = timed.reduce((acc, p) => acc + (p.elapsed_secs ?? 0), 0);
    if (!timed.length || totalSecs <= 0) return [];
    return timed.map((p) => {
      const secs = p.elapsed_secs ?? 0;
      const pct = Math.max(2, Math.round((secs / totalSecs) * 100));
      return {
        id: p.id,
        label: p.label,
        state: p.state,
        elapsed: p.elapsed ?? `${secs}s`,
        secs,
        rawPct: Math.round((secs / totalSecs) * 100),
        widthPct: pct,
      };
    });
  }

  const phaseColorClass = stageClass;
  const phaseShortName = stageShortName;

  function hasPhaseMetrics(phases: FitPhaseInfo[]): boolean {
    return phases.some((p) => Boolean(p.avg_processors || p.peak_memory || p.detail));
  }

  function peakFitMemoryLabel(phases: FitPhaseInfo[]): string | null {
    let bestVal = 0;
    let bestStr: string | null = null;
    for (const p of phases) {
      if (!p.peak_memory) continue;
      const num = parseFloat(p.peak_memory);
      if (Number.isFinite(num) && num >= bestVal) {
        bestVal = num;
        bestStr = p.peak_memory;
      }
    }
    return bestStr;
  }

  function formatKb(kb: number | null | undefined): string {
    if (kb == null || !Number.isFinite(kb)) return '—';
    const gb = kb / (1024 * 1024);
    if (gb >= 1) return `${gb.toFixed(1)} GB`;
    const mb = kb / 1024;
    if (mb >= 1) return `${Math.round(mb)} MB`;
    return `${kb} KB`;
  }

  function formatMb(mb: number | null | undefined): string {
    if (mb == null || !Number.isFinite(mb)) return '—';
    if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
    return `${mb} MB`;
  }

  function toneClass(pct: number | null | undefined): 'ok' | 'warn' | 'err' {
    if (pct == null) return 'ok';
    if (pct >= 92) return 'err';
    if (pct >= 80) return 'warn';
    return 'ok';
  }

  function jobTone(state: string): 'neutral' | 'accent' | 'warn' | 'danger' | 'info' {
    switch (state) {
      case 'succeeded':
        return 'accent';
      case 'running':
      case 'queued':
        return 'info';
      case 'lost':
      case 'canceled':
        return 'warn';
      case 'failed':
        return 'danger';
      default:
        return 'neutral';
    }
  }

  function maxFolderKb(folders: VmFolderUsage[] | undefined): number {
    if (!folders?.length) return 1;
    return Math.max(1, ...folders.map((f) => f.size_kb));
  }

  function totalFoldersKb(folders: VmFolderUsage[] | undefined): number {
    if (!folders?.length) return 0;
    return folders.reduce((acc, f) => acc + f.size_kb, 0);
  }

  function agentBadgeInfo(
    agent: string | null | undefined,
    source: string,
    owner: string,
  ): { label: string; icon: string; cls: string; title: string } {
    const raw = (agent ?? '').trim().toLowerCase();
    if (source !== 'apdt' && !raw) {
      return {
        label: `External · ${owner}`,
        icon: 'warning',
        cls: 'ag-external',
        title: `Started outside apdt by ${owner}`,
      };
    }
    if (raw.includes('claude')) {
      return { label: 'Claude', icon: 'agent-claude', cls: 'ag-claude', title: 'Triggered by Claude Code' };
    }
    if (raw.includes('codex') || raw.includes('openai')) {
      return { label: 'Codex', icon: 'agent-codex', cls: 'ag-codex', title: 'Triggered by OpenAI Codex' };
    }
    if (raw.includes('gemini')) {
      return { label: 'Gemini', icon: 'agent-gemini', cls: 'ag-gemini', title: 'Triggered by Gemini CLI' };
    }
    if (raw.includes('antigravity') || raw === 'agy') {
      return {
        label: 'Antigravity',
        icon: 'agent-antigravity',
        cls: 'ag-antigravity',
        title: 'Triggered by Antigravity',
      };
    }
    if (raw.includes('cursor')) {
      return { label: 'Cursor', icon: 'agent-cursor', cls: 'ag-cursor', title: 'Triggered by Cursor' };
    }
    if (raw.includes('windsurf') || raw.includes('codeium')) {
      return { label: 'Windsurf', icon: 'agent-windsurf', cls: 'ag-windsurf', title: 'Triggered by Windsurf' };
    }
    if (raw.includes('vscode') || raw.includes('copilot')) {
      return { label: 'VS Code', icon: 'terminal', cls: 'ag-vscode', title: 'Triggered from VS Code / Copilot' };
    }
    if (raw === 'cli') {
      return { label: 'CLI', icon: 'terminal', cls: 'ag-cli', title: 'Triggered via apdt CLI' };
    }
    if (raw === 'mcp') {
      return { label: 'MCP', icon: 'cpu', cls: 'ag-mcp', title: 'Triggered via MCP client' };
    }
    if (raw && raw !== 'apdt') {
      return { label: agent!, icon: 'cpu', cls: 'ag-mcp', title: `Triggered by ${agent}` };
    }
    return { label: 'apdt', icon: 'terminal', cls: 'ag-apdt', title: 'Triggered via apdt' };
  }

  $: hostConfigured = Boolean(config?.host?.trim());
  $: res = status?.resources ?? null;
  $: procs = status?.active_processes ?? [];
  $: activeFits = status?.active_fits?.length
    ? status.active_fits
    : deriveActiveFitsFallback(procs, status?.recent_jobs);
  $: fitKeys = uniqueFitKeys(activeFits);
  $: capacity = status?.capacity ?? null;
  $: externalProcs = procs.filter((p) => p.source !== 'apdt');
  $: apdtProcs = procs.filter((p) => p.source === 'apdt');
  $: recentJobs = status?.recent_jobs ?? [];
  $: lostJobs = recentJobs.filter((j) => j.state === 'lost');
  $: runningJobs = recentJobs.filter((j) => j.state === 'running');
  $: waitingJobs = inStartOrder(
    recentJobs.filter((j) => j.state === 'queued'),
    localOrder,
  );
  $: historyAll = recentJobs.filter(isFinished);
  $: historyJobs = historyFilter === 'all' ? historyAll : historyAll.filter((j) => j.state === historyFilter);
  $: activeJobsCount = recentJobs.filter((j) => j.state === 'running' || j.state === 'queued').length;

  $: memPct =
    res?.mem_total_mb && res.mem_used_mb != null && res.mem_total_mb > 0
      ? Math.min(100, Math.round((res.mem_used_mb / res.mem_total_mb) * 100))
      : null;

  $: cpuPct =
    res?.load_1m != null && res.cpu_cores && res.cpu_cores > 0
      ? Math.min(100, Math.round((res.load_1m / res.cpu_cores) * 100))
      : null;

  $: diskPct = res?.disk_used_percent ?? null;

  $: alerts = (() => {
    const raw: Omit<AlertItem, 'signature'>[] = [];
    if (!hostConfigured) return [];

    if (sshError) {
      raw.push({
        id: 'ssh-err',
        tone: 'danger',
        icon: 'warning',
        title: 'SSH connection failed',
        detail: sshError,
      });
    }

    if (diskPct != null && diskPct >= 92) {
      raw.push({
        id: 'disk-crit',
        tone: 'danger',
        icon: 'hard-drive',
        title: `Critical VM disk usage (${diskPct}%)`,
        detail: `Only ${formatKb(res?.disk_avail_kb)} free on ${res?.disk_path ?? res?.disk_mount ?? 'VM disk'}. Clean old Quartus builds or db/ folders before starting new fits.`,
      });
    } else if (diskPct != null && diskPct >= 85) {
      raw.push({
        id: 'disk-warn',
        tone: 'warn',
        icon: 'hard-drive',
        title: `Low VM disk space (${diskPct}% used)`,
        detail: `${formatKb(res?.disk_avail_kb)} remaining on ${res?.disk_path ?? res?.disk_mount ?? 'VM disk'}.`,
      });
    }

    if (memPct != null && memPct >= 92) {
      raw.push({
        id: 'mem-crit',
        tone: 'danger',
        icon: 'memory',
        title: `High memory pressure (${memPct}% RAM used)`,
        detail: `${formatMb(res?.mem_available_mb)} available. Quartus Fitter may hit OOM if another job launches concurrently.`,
      });
    } else if (memPct != null && memPct >= 85) {
      raw.push({
        id: 'mem-warn',
        tone: 'warn',
        icon: 'memory',
        title: `Elevated VM memory usage (${memPct}%)`,
        detail: `${formatMb(res?.mem_used_mb)} / ${formatMb(res?.mem_total_mb)} in use.`,
      });
    }

    if (externalProcs.length > 0) {
      const owners = Array.from(new Set(externalProcs.map((p) => p.user))).join(', ');
      raw.push({
        id: 'ext-procs',
        tone: 'warn',
        icon: 'warning',
        title: `${externalProcs.length} external Quartus process${externalProcs.length === 1 ? '' : 'es'} running (${owners})`,
        detail:
          'Started outside apdt — new queued fits will automatically wait until these Quartus processes finish.',
      });
    } else if (status?.vm_busy) {
      raw.push({
        id: 'apdt-busy',
        tone: 'info',
        icon: 'cpu',
        title: 'APDT fit active on VM',
        detail: status.lock_holder
          ? `Lock held by ${status.lock_holder}.`
          : `${apdtProcs.length || 1} managed fit process running.`,
      });
    }

    if (lostJobs.length > 0) {
      raw.push({
        id: 'lost-jobs',
        tone: 'warn',
        icon: 'clock-counter-clockwise',
        title: `${lostJobs.length} recent job${lostJobs.length === 1 ? '' : 's'} stopped unexpectedly ("lost")`,
        detail: `Check job fit.log for OOM kills or shell aborts (${lostJobs.map((j) => j.job_id).join(', ')}).`,
      });
    }

    return raw.map((item) => ({
      ...item,
      signature: `${item.id}|${item.title}|${item.detail}`,
    }));
  })();

  $: visibleAlerts = alerts.filter((a) => dismissedSignatures[a.id] !== a.signature);
  $: dismissedCount = alerts.length - visibleAlerts.length;
  $: selectedRefreshOption =
    REFRESH_OPTIONS.find((o) => o.secs === autoRefreshSecs) ?? REFRESH_OPTIONS[0];

  $: {
    if (!hostConfigured) {
      onStatusChange(null);
    } else if (sshError || visibleAlerts.some((a) => a.tone === 'danger')) {
      onStatusChange('err');
    } else if (visibleAlerts.some((a) => a.tone === 'warn')) {
      onStatusChange('warn');
    } else if (status?.vm_busy) {
      onStatusChange('busy');
    } else if (status) {
      onStatusChange('idle');
    }
  }
</script>

<section class="page qv" aria-labelledby="qv-title">
  <header class="qv-header">
    <div>
      <p class="eyebrow">REMOTE LINUX FIT WORKER</p>
      <h1 id="qv-title">Quartus VM</h1>
      <p class="lede">
        {#if hostConfigured}
          Live compile phases, VM load, disk footprint, and fit queue for
          <code>{config?.host}{config?.port ? `:${config.port}` : ''}</code>.
        {:else}
          Monitor compile progress, CPU, memory, disk space, and who is running Quartus builds on your shared Linux VM.
        {/if}
      </p>
    </div>

    {#if hostConfigured}
      <div class="qv-header-ctrls">
        <div class="qv-refresh-split" role="group" aria-label="Refresh and auto-refresh timer" bind:this={refreshSplitEl}>
          <button
            type="button"
            class="qv-split-refresh"
            class:is-spinning={loading}
            disabled={loading}
            aria-label={loading ? 'Refreshing VM status' : 'Refresh VM status now'}
            title={loading ? 'Refreshing…' : 'Refresh now'}
            on:click={refreshStatus}
          >
            <Icon name="arrow-clockwise" size={15} />
          </button>

          <button
            type="button"
            class="qv-split-timer"
            class:is-active={autoRefreshSecs > 0}
            aria-haspopup="menu"
            aria-expanded={refreshMenuOpen}
            aria-label={`Auto-refresh timer: ${selectedRefreshOption.label}`}
            title="Choose auto-refresh interval"
            on:click={() => (refreshMenuOpen = !refreshMenuOpen)}
          >
            <span class="qv-timer-dot" class:on={autoRefreshSecs > 0} aria-hidden="true"></span>
            <span class="qv-timer-txt">
              {autoRefreshSecs > 0 ? `Auto · ${selectedRefreshOption.short}` : 'Manual'}
            </span>
            <Icon name="caret-down" size={12} />
          </button>

          {#if refreshMenuOpen}
            <div class="qv-refresh-menu" role="menu" aria-label="Auto-refresh interval options">
              {#each REFRESH_OPTIONS as opt (opt.secs)}
                <button
                  type="button"
                  role="menuitemradio"
                  aria-checked={autoRefreshSecs === opt.secs}
                  class="qv-refresh-opt"
                  class:is-selected={autoRefreshSecs === opt.secs}
                  on:click={() => setAutoRefreshSecs(opt.secs)}
                >
                  <span>{opt.label}</span>
                  {#if autoRefreshSecs === opt.secs}
                    <Icon name="check" size={13} />
                  {/if}
                </button>
              {/each}
            </div>
          {/if}
        </div>
      </div>
    {/if}
  </header>

  <Tabs
    items={[
      {
        id: 'monitor',
        label: 'Live Monitor',
        icon: 'cpu',
        count: activeFits.length || null,
        dot: Boolean(status?.vm_busy || visibleAlerts.some((a) => a.tone === 'danger' || a.tone === 'warn')),
      },
      {
        id: 'queue',
        label: 'Queue',
        icon: 'list-bullets',
        count: runningJobs.length + waitingJobs.length || null,
        dot: activeJobsCount > 0,
      },
      {
        id: 'history',
        label: 'History',
        icon: 'clock-counter-clockwise',
        count: historyAll.length || null,
        dot: lostJobs.length > 0,
      },
      {
        id: 'folders',
        label: 'Disk & Folders',
        icon: 'folder',
        count: res?.folders?.length || null,
        dot: diskPct != null && diskPct >= 85,
      },
      { id: 'config', label: 'VM Configuration', icon: 'gear', dot: hostConfigured },
    ]}
    value={tab}
    ariaLabel="Quartus VM sections"
    onChange={(id) => (tab = id as TabId)}
  />

  {#if tab !== 'config'}
    <div class="qv-stack">
      {#if !hostConfigured}
        <EmptyState
          icon="desktop-tower"
          title="No Quartus VM configured yet"
          description="Connect your Linux or UTM virtual machine over SSH to monitor live compile phases, CPU load, RAM pressure, disk occupancy, and queued fits."
        >
          <svelte:fragment slot="actions">
            <Button variant="primary" size="md" on:click={() => (tab = 'config')}>
              <Icon name="gear" size={15} />
              Configure Quartus VM
            </Button>
          </svelte:fragment>
        </EmptyState>
      {:else}
        <div class="qv-status-bar">
          <div class="qv-badges">
            <Badge tone={sshError ? 'danger' : status?.vm_busy ? 'info' : 'accent'}>
              {sshError ? 'SSH Unreachable' : status?.vm_busy ? 'VM Busy' : 'VM Idle'}
            </Badge>
            <Badge tone={status?.lock_busy ? 'warn' : 'neutral'}>
              {status?.lock_busy ? 'At capacity' : 'Slot free'}
            </Badge>
            {#if status?.lock_holder}
              <code class="qv-holder" title={status.lock_holder}>{status.lock_holder}</code>
            {/if}
          </div>
          <div class="qv-status-right">
            {#if dismissedCount > 0}
              <button
                type="button"
                class="qv-restore-alerts"
                on:click={restoreDismissedAlerts}
              >
                Show {dismissedCount} dismissed {dismissedCount === 1 ? 'alert' : 'alerts'}
              </button>
            {/if}
            {#if lastUpdated}
              <span class="qv-ts">Updated {lastUpdated}</span>
            {/if}
          </div>
        </div>

        {#if visibleAlerts.length > 0}
          <div class="qv-alerts" aria-label="VM Alerts">
            {#each visibleAlerts as al (al.id)}
              <div
                class={`qv-alert tone-${al.tone}`}
                role={al.tone === 'danger' || al.tone === 'warn' ? 'alert' : 'status'}
              >
                <span class="qv-alert-ic" aria-hidden="true"><Icon name={al.icon} size={18} /></span>
                <div class="qv-alert-body">
                  <strong>{al.title}</strong>
                  <p>{al.detail}</p>
                </div>
                <button
                  type="button"
                  class="qv-alert-dismiss"
                  aria-label={`Dismiss alert: ${al.title}`}
                  title="Dismiss alert"
                  on:click={() => dismissAlert(al)}
                >
                  <Icon name="x" size={14} />
                </button>
              </div>
            {/each}
          </div>
        {/if}

        {#if tab === 'monitor'}
          <div class="qv-metrics">
            <article class="qv-metric-card">
              <div class="qv-metric-head">
                <span class="qv-metric-label"><Icon name="cpu" size={15} /> CPU &amp; Load</span>
                <Badge tone={cpuPct != null && cpuPct >= 90 ? 'warn' : 'neutral'}>
                  {res?.cpu_cores ? `${res.cpu_cores} cores` : 'Cores —'}
                </Badge>
              </div>
              <div class="qv-metric-val">
                <strong>{res?.load_1m != null ? res.load_1m.toFixed(2) : '—'}</strong>
                <small>1m load avg</small>
              </div>
              <div class="qv-meter" role="progressbar" aria-valuenow={cpuPct ?? 0} aria-valuemin={0} aria-valuemax={100}>
                <div class={`qv-meter-fill tone-${toneClass(cpuPct)}`} style={`width:${cpuPct ?? 0}%`}></div>
              </div>
              <p class="qv-metric-sub">
                1m / 5m / 15m: {res?.load_1m != null ? res.load_1m.toFixed(2) : '—'} ·
                {res?.load_5m != null ? res.load_5m.toFixed(2) : '—'} ·
                {res?.load_15m != null ? res.load_15m.toFixed(2) : '—'}
              </p>
            </article>

            <article class="qv-metric-card">
              <div class="qv-metric-head">
                <span class="qv-metric-label"><Icon name="memory" size={15} /> Memory (RAM)</span>
                <Badge tone={memPct != null && memPct >= 92 ? 'danger' : memPct != null && memPct >= 85 ? 'warn' : 'neutral'}>
                  {memPct != null ? `${memPct}%` : '—'}
                </Badge>
              </div>
              <div class="qv-metric-val">
                <strong>{formatMb(res?.mem_used_mb)}</strong>
                <small>of {formatMb(res?.mem_total_mb)}</small>
              </div>
              <div class="qv-meter" role="progressbar" aria-valuenow={memPct ?? 0} aria-valuemin={0} aria-valuemax={100}>
                <div class={`qv-meter-fill tone-${toneClass(memPct)}`} style={`width:${memPct ?? 0}%`}></div>
              </div>
              <p class="qv-metric-sub">
                Available: {formatMb(res?.mem_available_mb)}
                {#if res?.swap_used_mb}
                  · Swap used: {formatMb(res.swap_used_mb)} / {formatMb(res.swap_total_mb)}
                {/if}
              </p>
            </article>

            <article class="qv-metric-card">
              <div class="qv-metric-head">
                <span class="qv-metric-label"><Icon name="hard-drive" size={15} /> Disk Space</span>
                <Badge tone={diskPct != null && diskPct >= 92 ? 'danger' : diskPct != null && diskPct >= 85 ? 'warn' : 'neutral'}>
                  {diskPct != null ? `${diskPct}%` : '—'}
                </Badge>
              </div>
              <div class="qv-metric-val">
                <strong>{formatKb(res?.disk_used_kb)}</strong>
                <small>of {formatKb(res?.disk_total_kb)}</small>
              </div>
              <div class="qv-meter" role="progressbar" aria-valuenow={diskPct ?? 0} aria-valuemin={0} aria-valuemax={100}>
                <div class={`qv-meter-fill tone-${toneClass(diskPct)}`} style={`width:${diskPct ?? 0}%`}></div>
              </div>
              <p class="qv-metric-sub" title={res?.disk_path ?? undefined}>
                Free: {formatKb(res?.disk_avail_kb)} · Mount {res?.disk_mount ?? '—'}
              </p>
            </article>
          </div>

          <section class="qv-fits-sec" aria-labelledby="qv-fits-heading">
            <div class="qv-section-head">
              <div>
                <h2 id="qv-fits-heading">Active Quartus Fits</h2>
                <p class="qv-sub">
                  Current stage, phase durations, resource load, and collapsible process telemetry.
                </p>
              </div>
              <div class="qv-head-badges">
                <Badge tone={activeFits.length ? 'info' : 'neutral'}>
                  {activeFits.length} {activeFits.length === 1 ? 'active fit' : 'active fits'}
                </Badge>
                {#if capacity}
                  <span id="qv-capacity-badge">
                    <Badge tone={capacity.can_start ? 'accent' : 'warn'}>
                      {capacity.running}/{capacity.max_concurrent} fit slots
                    </Badge>
                  </span>
                {/if}
                {#if procs.length > 0}
                  <Badge tone="neutral">
                    {procs.length} {procs.length === 1 ? 'process' : 'processes'}
                  </Badge>
                {/if}
              </div>
            </div>

            {#if capacity}
              <p class="qv-capacity" id="qv-capacity-note">
                Up to {capacity.max_concurrent} fits run at once ({capacity.max_is_configured
                  ? 'your limit'
                  : `sized from the VM's ${capacity.cpu_cores} cores and memory`}).
                {#if capacity.mem_available_mb != null}{(capacity.mem_available_mb / 1024).toFixed(1)} GB RAM free.{/if}
                {#if capacity.can_start}
                  Another fit would start right away.
                {:else if capacity.reason}
                  The next fit waits: {capacity.reason}.
                {/if}
                {#if capacity.queued > 0}{capacity.queued} queued.{/if}
              </p>
            {/if}

            {#if activeFits.length === 0}
              <div class="qv-card">
                <p class="qv-empty-note">No Quartus processes are currently compiling on the VM.</p>
              </div>
            {:else}
              <div class="qv-fits-list">
                {#each activeFits as fit, fitIdx (fitKeys[fitIdx])}
                  {@const fKey = fitKeys[fitIdx]}
                  {@const fitProcs = procsForFit(fit, procs)}
                  {@const segs = phaseTimelineSegments(fit.phases)}
                  {@const peakMem = peakFitMemoryLabel(fit.phases)}
                  {@const customItems = customDetailsByFit[fKey] ?? []}
                  {@const allDetails = [...(fit.details ?? []), ...customItems]}
                  {@const ag = agentBadgeInfo(fit.agent, fit.source, fit.owner)}
                  {@const fitTitle = fit.label || fit.project || 'Quartus Compile'}
                  {@const showProjectSub = Boolean(fit.project && fit.project !== fitTitle)}
                  {@const showStepSub = Boolean(
                    fit.current_step &&
                      fit.current_step.toLowerCase() !== `running ${fit.current_phase_label ?? ''}`.toLowerCase(),
                  )}
                  <article class="qv-fit-card" aria-label={fitTitle}>
                    <div class="qv-fit-top">
                      <div class="qv-fit-ident">
                        <div class="qv-fit-title-row">
                          <h3 class="qv-fit-name">{fitTitle}</h3>
                          {#if showProjectSub}
                            <code class="qv-fit-rev">{fit.project}</code>
                          {/if}
                          {#if fit.revision && fit.revision !== fit.project?.replace(/\.qpf$/, '')}
                            <code class="qv-fit-rev">-c {fit.revision}</code>
                          {/if}
                          {#if fit.current_phase_label}
                            <span class={`qv-live-pill ${stageClass(fit.current_phase ?? "")}`}>
                              <span class="qv-pulse" aria-hidden="true"></span>
                              {fit.current_phase_label}
                            </span>
                          {/if}
                        </div>

                        <div class="qv-fit-context-row">
                          <span class={`qv-agent-pill sm ${ag.cls}`} title={ag.title}>
                            <Icon name={ag.icon} size={12} />
                            <span>{ag.label}</span>
                          </span>
                          {#if fit.project_name || fit.git_branch}
                            <span
                              class="qv-branch-pill sm"
                              title={[fit.project_name, fit.git_branch].filter(Boolean).join(' @ ')}
                            >
                              <Icon name="git-branch" size={11} />
                              <span>
                                {#if fit.project_name}{fit.project_name}{/if}{#if fit.project_name && fit.git_branch} · {/if}{#if fit.git_branch}{fit.git_branch}{/if}
                              </span>
                            </span>
                          {/if}
                          {#if showStepSub}
                            <span class="qv-fit-step">{fit.current_step}</span>
                          {/if}
                        </div>
                      </div>

                      <div class="qv-fit-telemetry">
                        <div class="qv-fit-kpis">
                          <div class="qv-kpi" title="Total compile elapsed time">
                            <span class="qv-kpi-lbl">Elapsed</span>
                            <strong class="qv-kpi-val">{fit.total_elapsed ?? '—'}</strong>
                          </div>
                          <div class="qv-kpi" title="Combined CPU% across processes">
                            <span class="qv-kpi-lbl">CPU</span>
                            <strong class="qv-kpi-val">{fit.total_cpu_percent.toFixed(0)}%</strong>
                          </div>
                          <div class="qv-kpi" title="Combined RAM% across processes">
                            <span class="qv-kpi-lbl">RAM</span>
                            <strong class="qv-kpi-val">{fit.total_mem_percent.toFixed(1)}%</strong>
                          </div>
                        </div>
                        {#if fit.source === 'apdt' && fit.job_id}
                          <div class="qv-fit-act">
                            {#if isPaused(fit.job_id)}
                              <span class="qv-chip" title="Frozen: it keeps its memory but uses no CPU until resumed."><b>Paused</b> {fmtDur(pausedFor(fit.job_id))}</span>
                            {/if}
                            <Button
                              variant={isPaused(fit.job_id) ? 'primary' : 'ghost'}
                              size="sm"
                              disabled={pausingJobId === fit.job_id || cancelingJobId === fit.job_id}
                              title={isPaused(fit.job_id)
                                ? 'Continue this fit where it stopped.'
                                : 'Freeze this fit. It keeps its memory (RAM is not freed) but uses no CPU until resumed.'}
                              on:click={() => fit.job_id && pauseJob(fit.job_id, isPaused(fit.job_id))}
                            >
                              <Icon name={isPaused(fit.job_id) ? 'play' : 'pause'} size={14} />
                              {pausingJobId === fit.job_id ? '…' : isPaused(fit.job_id) ? 'Resume' : 'Pause'}
                            </Button>
                            <Button
                              variant="danger"
                              size="sm"
                              disabled={cancelingJobId === fit.job_id}
                              on:click={() => fit.job_id && cancelJob(fit.job_id)}
                            >
                              <Icon name="prohibit" size={14} />
                              {cancelingJobId === fit.job_id ? 'Canceling…' : 'Cancel'}
                            </Button>
                          </div>
                        {/if}
                      </div>
                    </div>

                    {#if fit.phases.length > 0}
                      <ol
                        class="qv-phases"
                        class:is-single={fit.phases.length === 1}
                        style={`grid-template-columns: repeat(${Math.min(Math.max(fit.phases.length, 1), 5)}, minmax(0, 1fr))`}
                      >
                        {#each fit.phases as phase, pIdx (phase.id)}
                          <li class={`qv-phase-box st-${phase.state} ${stageClass(phase.id)}`}>
                            <div class="qv-phase-bar" aria-hidden="true"></div>
                            <div class="qv-phase-head">
                              <span class="qv-phase-title-wrap">
                                <span class={`qv-phase-ic st-${phase.state}`} aria-hidden="true">
                                  {#if phase.state === 'done'}
                                    <Icon name="check" size={11} />
                                  {:else if phase.state === 'failed'}
                                    <Icon name="x" size={11} />
                                  {:else if phase.state === 'running'}
                                    <span class="qv-node-dot"></span>
                                  {:else}
                                    <span>{pIdx + 1}</span>
                                  {/if}
                                </span>
                                <span class="qv-phase-name">{phase.label}</span>
                              </span>
                              <span class={`qv-phase-state st-${phase.state}`}>
                                {#if phase.state === 'done'}
                                  Done
                                {:else if phase.state === 'running'}
                                  Active
                                {:else if phase.state === 'failed'}
                                  Failed
                                {:else}
                                  Queued
                                {/if}
                              </span>
                            </div>
                            <div class="qv-phase-time">
                              {phase.elapsed ?? (phase.state === 'done' ? 'Completed' : '—')}
                            </div>
                            {#if phase.detail}
                              <small class="qv-phase-detail" title={phase.detail}>{phase.detail}</small>
                            {/if}
                          </li>
                        {/each}
                      </ol>
                    {/if}

                    {#if segs.length > 1}
                      <div class="qv-timeline">
                        <div class="qv-timeline-bar" role="img" aria-label="Phase time distribution">
                          {#each segs as seg (seg.id)}
                            <div
                              class={`qv-tseg ${phaseColorClass(seg.id)}`}
                              class:is-running={seg.state === 'running'}
                              style={`flex-grow:${seg.secs}; min-width:${seg.widthPct > 4 ? 0 : 12}px`}
                              title={`${seg.label}: ${seg.elapsed} (${seg.rawPct}%)`}
                            ></div>
                          {/each}
                        </div>
                        <div class="qv-timeline-legend">
                          {#each segs as seg (seg.id)}
                            <span class="qv-tleg-item">
                              <span class={`qv-tleg-dot ${phaseColorClass(seg.id)}`} aria-hidden="true"></span>
                              <span class="qv-tleg-name">{phaseShortName(seg.id, seg.label)}</span>
                              <strong>{seg.elapsed}</strong>
                              <small>({seg.rawPct}%)</small>
                            </span>
                          {/each}
                        </div>
                      </div>
                    {/if}

                    <details class="qv-fit-details">
                      <summary>
                        <span class="qv-details-title">
                          <Icon name="caret-right" size={13} />
                          Technical details, processes &amp; notes
                        </span>
                        <span class="qv-details-pills">
                          <span>{fitProcs.length} {fitProcs.length === 1 ? 'process' : 'processes'}</span>
                          {#if peakMem}
                            <span>Peak {peakMem}</span>
                          {/if}
                          {#if fit.log_tail?.length}
                            <span>Log tail ({fit.log_tail.length})</span>
                          {/if}
                          {#if customItems.length > 0}
                            <span>{customItems.length} custom {customItems.length === 1 ? 'note' : 'notes'}</span>
                          {/if}
                        </span>
                      </summary>

                      <div class="qv-details-body">
                        {#if hasPhaseMetrics(fit.phases)}
                          <div class="qv-subsec">
                            <h3>Phase Telemetry</h3>
                            <div class="qv-table-wrap">
                              <table class="qv-table">
                                <thead>
                                  <tr>
                                    <th>Phase</th>
                                    <th>State</th>
                                    <th class="num">Duration</th>
                                    <th class="num">Avg CPUs</th>
                                    <th class="num">Peak Memory</th>
                                    <th>Summary</th>
                                  </tr>
                                </thead>
                                <tbody>
                                  {#each fit.phases as p (p.id)}
                                    <tr>
                                      <td><strong>{p.label}</strong></td>
                                      <td>{p.state}</td>
                                      <td class="num">{p.elapsed ?? '—'}</td>
                                      <td class="num">{p.avg_processors ?? '—'}</td>
                                      <td class="num">{p.peak_memory ?? '—'}</td>
                                      <td class="qv-dim">{p.detail ?? '—'}</td>
                                    </tr>
                                  {/each}
                                </tbody>
                              </table>
                            </div>
                          </div>
                        {/if}

                        <div class="qv-subsec">
                          <div class="qv-subsec-head">
                            <h3>Additional Details &amp; Notes</h3>
                            {#if !addingDetailForFit[fKey]}
                              <Button variant="ghost" size="xs" on:click={() => openAddDetail(fKey)}>
                                <Icon name="plus" size={12} />
                                Add detail
                              </Button>
                            {/if}
                          </div>

                          {#if addingDetailForFit[fKey]}
                            <form
                              class="qv-add-detail-form"
                              on:submit|preventDefault={() => submitAddDetail(fKey)}
                            >
                              <input
                                type="text"
                                class="qv-detail-input label"
                                placeholder="Label (e.g. Seed, Note)"
                                bind:value={draftLabelByFit[fKey]}
                              />
                              <input
                                type="text"
                                class="qv-detail-input value"
                                placeholder="Detail value…"
                                bind:value={draftValueByFit[fKey]}
                              />
                              <Button variant="primary" size="xs" type="submit">Add</Button>
                              <Button variant="ghost" size="xs" on:click={() => cancelAddDetail(fKey)}>
                                Cancel
                              </Button>
                            </form>
                          {/if}

                          {#if allDetails.length > 0}
                            <dl class="qv-kv-grid">
                              {#each fit.details ?? [] as item, dIdx (`sys-${dIdx}-${item.label}`)}
                                <div class="qv-kv-item">
                                  <dt>{item.label}</dt>
                                  <dd title={item.value}><code>{item.value}</code></dd>
                                </div>
                              {/each}
                              {#each customItems as cItem (cItem.id)}
                                <div class="qv-kv-item is-custom">
                                  <dt>{cItem.label}</dt>
                                  <dd>
                                    <span>{cItem.value}</span>
                                    <button
                                      type="button"
                                      class="qv-kv-del"
                                      aria-label={`Remove detail ${cItem.label}`}
                                      title="Remove detail"
                                      on:click={() => removeCustomDetail(fKey, cItem.id)}
                                    >
                                      <Icon name="x" size={12} />
                                    </button>
                                  </dd>
                                </div>
                              {/each}
                            </dl>
                          {:else}
                            <p class="qv-empty-note">No extra metadata recorded yet.</p>
                          {/if}
                        </div>

                        {#if fitProcs.length > 0}
                          <div class="qv-subsec">
                            <h3>OS Processes ({fitProcs.length})</h3>
                            <div class="qv-table-wrap">
                              <table class="qv-table">
                                <thead>
                                  <tr>
                                    <th>Owner</th>
                                    <th>Command</th>
                                    <th class="num">CPU%</th>
                                    <th class="num">RAM%</th>
                                    <th class="num">Elapsed</th>
                                    <th class="num">PID</th>
                                  </tr>
                                </thead>
                                <tbody>
                                  {#each fitProcs as proc (proc.pid)}
                                    <tr>
                                      <td><code>{proc.user}</code></td>
                                      <td class="qv-cmd" title={proc.command}><code>{proc.command}</code></td>
                                      <td class="num">{proc.cpu_percent.toFixed(1)}%</td>
                                      <td class="num">{proc.mem_percent.toFixed(1)}%</td>
                                      <td class="num">{proc.elapsed}</td>
                                      <td class="num">{proc.pid}</td>
                                    </tr>
                                  {/each}
                                </tbody>
                              </table>
                            </div>
                          </div>
                        {/if}

                        {#if fit.log_tail?.length}
                          <div class="qv-subsec">
                            <h3>Recent Log Tail (<code>fit.log</code>)</h3>
                            <pre class="qv-log-tail">{fit.log_tail.join('\n')}</pre>
                          </div>
                        {/if}
                      </div>
                    </details>
                  </article>
                {/each}
              </div>
            {/if}
          </section>
        {:else if tab === 'queue'}
          <article class="qv-card">
            <div class="qv-card-head">
              <div>
                <h2>Queue</h2>
                <p class="qv-sub">
                  What is running and what is waiting for a slot. Drag a waiting job to change who starts next.
                </p>
              </div>
              <div class="qv-head-badges">
                <Badge tone={runningJobs.length ? 'info' : 'neutral'}>{runningJobs.length} running</Badge>
                <Badge tone={waitingJobs.length ? 'accent' : 'neutral'}>{waitingJobs.length} waiting</Badge>
                {#if capacity}
                  <Badge tone={capacity.can_start ? 'accent' : 'warn'}>
                    {capacity.running}/{capacity.max_concurrent} fit slots
                  </Badge>
                {/if}
              </div>
            </div>

            {#if notice}
              <div class="qv-notice {notice.tone}" role="status">
                <span>{notice.text}</span>
                <button type="button" aria-label="Dismiss" on:click={() => (notice = null)}>×</button>
              </div>
            {/if}

            {#if !runningJobs.length && !waitingJobs.length}
              <p class="qv-empty-note">
                Nothing is running or waiting. Finished jobs are in the <button type="button" class="qv-link" on:click={() => (tab = 'history')}>History</button> tab.
              </p>
            {/if}

            {#if runningJobs.length}
              <h3 class="qv-sub-head">Running</h3>
              <ul class="qv-jobs qv-queue-list" aria-label="Running jobs">
                {#each runningJobs as job (job.job_id)}
                  {@const jag = agentBadgeInfo(job.agent, 'apdt', 'vm')}
                  {@const fit = activeFits.find((f) => f.job_id === job.job_id)}
                  <li class:qv-job-focus={focusJobId === job.job_id} class="qv-qcard running" class:is-paused={job.paused}>
                    <div class="qv-job-main">
                      <div class="qv-job-title">
                        <Badge tone={job.paused ? 'warn' : 'info'}>{job.paused ? 'paused' : 'running'}</Badge>
                        <span class={`qv-agent-pill sm ${jag.cls}`} title={jag.title}>
                          <Icon name={jag.icon} size={12} />
                          <span>{jag.label}</span>
                        </span>
                        <strong>{job.label || job.job_id}</strong>
                        {#if job.project_name || job.git_branch}
                          <span class="qv-branch-pill sm" title={[job.project_name, job.git_branch].filter(Boolean).join(' @ ')}>
                            <Icon name="git-branch" size={11} />
                            <span>
                              {#if job.project_name}{job.project_name}{/if}{#if job.project_name && job.git_branch} · {/if}{#if job.git_branch}{job.git_branch}{/if}
                            </span>
                          </span>
                        {/if}
                      </div>
                      <div class="qv-job-chips">
                        {#if fit?.current_phase_label}<span class="qv-chip"><b>Stage</b> {fit.current_phase_label}</span>{/if}
                        <span class="qv-chip"><b>Running</b> {fit?.total_elapsed ?? ago(job.started_at)}</span>
                        {#if job.paused}
                          <span class="qv-chip" title="Frozen: it keeps its memory but uses no CPU until resumed."><b>Paused</b> {fmtDur(job.paused_secs ?? 0)}</span>
                        {:else if fit}
                          <span class="qv-chip"><b>CPU</b> {fit.total_cpu_percent.toFixed(0)}%</span>
                          <span class="qv-chip"><b>RAM</b> {fit.total_mem_percent.toFixed(1)}%</span>
                        {/if}
                        {#if etaLabel(job)}<span class="qv-chip qv-eta" title={status?.eta_by_job?.[job.job_id]?.basis}>{etaLabel(job)}</span>{/if}
                        {#each jobExtras(job) as extra}<span class="qv-chip">{extra}</span>{/each}
                      </div>
                      <small class="qv-job-meta">
                        <code>{job.job_id}</code>
                        {#if job.started_at} · Started {job.started_at}{/if}
                        {#if job.queued_at && job.started_at} · Waited {fmtDur(secsBetween(job.queued_at, job.started_at))}{/if}
                      </small>
                      {#if job.remote_dir}<small class="qv-job-dir" title={job.remote_dir}>{job.remote_dir}</small>{/if}
                    </div>
                    <div class="qv-job-actions">
                      <Button
                        variant={job.paused ? 'primary' : 'ghost'}
                        size="sm"
                        disabled={pausingJobId === job.job_id || cancelingJobId === job.job_id}
                        title={job.paused
                          ? 'Continue this fit where it stopped.'
                          : 'Freeze this fit. It keeps its memory (RAM is not freed) but uses no CPU until resumed.'}
                        on:click={() => pauseJob(job.job_id, !!job.paused)}
                      >
                        <Icon name={job.paused ? 'play' : 'pause'} size={14} />
                        {pausingJobId === job.job_id ? '…' : job.paused ? 'Resume' : 'Pause'}
                      </Button>
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={cancelingJobId === job.job_id || pausingJobId === job.job_id}
                        on:click={() => cancelJob(job.job_id)}
                      >
                        <Icon name="prohibit" size={14} />
                        {cancelingJobId === job.job_id ? 'Canceling…' : 'Cancel'}
                      </Button>
                    </div>
                  </li>
                {/each}
              </ul>
            {/if}

            {#if waitingJobs.length}
              <h3 class="qv-sub-head">Waiting <small>first in the list starts first</small></h3>
              <ul class="qv-jobs qv-queue-list" class:sorting={!!dragId} aria-label="Waiting jobs, in start order">
                {#each waitingJobs as job, idx (job.job_id)}
                  {@const jag = agentBadgeInfo(job.agent, 'apdt', 'vm')}
                  {@const place = waitingJobs.slice(0, idx).filter((j) => !j.paused).length}
                  <li
                    class:qv-job-focus={focusJobId === job.job_id}
                    class="qv-qcard waiting"
                    class:is-paused={job.paused}
                    class:dragging={dragId === job.job_id}
                    class:drop-before={dragId && dropIndex === idx}
                    class:drop-after={dragId && dropIndex === waitingJobs.length && idx === waitingJobs.length - 1}
                    class:sortable={waitingJobs.length > 1}
                    on:pointerdown={(e) => onQueuePointerDown(e, job.job_id)}
                    on:pointermove={onQueuePointerMove}
                    on:pointerup={(e) => endQueueDrag(e, true)}
                    on:pointercancel={(e) => endQueueDrag(e, false)}
                  >
                    <span class="qv-grip" class:off={waitingJobs.length < 2} title={waitingJobs.length > 1 ? 'Drag to change the start order' : ''} aria-hidden="true"></span>
                    <span class="qv-pos" title={job.paused ? 'Held out of the line' : `Number ${place + 1} in line`}>{job.paused ? '–' : place + 1}</span>
                    <div class="qv-job-main">
                      <div class="qv-job-title">
                        <Badge tone={job.paused ? 'warn' : place === 0 ? 'accent' : 'neutral'}>{job.paused ? 'held' : place === 0 ? 'next up' : 'waiting'}</Badge>
                        <span class={`qv-agent-pill sm ${jag.cls}`} title={jag.title}>
                          <Icon name={jag.icon} size={12} />
                          <span>{jag.label}</span>
                        </span>
                        <strong>{job.label || job.job_id}</strong>
                        {#if job.project_name || job.git_branch}
                          <span class="qv-branch-pill sm" title={[job.project_name, job.git_branch].filter(Boolean).join(' @ ')}>
                            <Icon name="git-branch" size={11} />
                            <span>
                              {#if job.project_name}{job.project_name}{/if}{#if job.project_name && job.git_branch} · {/if}{#if job.git_branch}{job.git_branch}{/if}
                            </span>
                          </span>
                        {/if}
                      </div>
                      <div class="qv-job-chips">
                        <span class="qv-chip"><b>Waiting</b> {ago(job.queued_at)}</span>
                        {#if job.paused}
                          <span class="qv-chip" title="Held out of the line until resumed; the jobs behind it can start."><b>Held</b> {fmtDur(job.paused_secs ?? 0)}</span>
                        {:else if place === 0 && capacity && !capacity.can_start && capacity.reason}
                          <span class="qv-chip" title="Why the next job has not started yet."><b>Blocked by</b> {capacity.reason}</span>
                        {:else if place > 0}
                          <span class="qv-chip"><b>Ahead</b> {place} {place === 1 ? 'job' : 'jobs'}</span>
                        {/if}
                        {#if etaLabel(job)}<span class="qv-chip qv-eta" title={status?.eta_by_job?.[job.job_id]?.basis}>{etaLabel(job)}</span>{/if}
                        {#each jobExtras(job) as extra}<span class="qv-chip">{extra}</span>{/each}
                        {#if job.queue_ctl === false}
                          <span class="qv-chip warn" title="This job was queued by an older apdt. Its script on the VM ignores Hold and the queue order; resubmit it to make them apply."><b>Older job</b> Hold and order may not apply</span>
                        {/if}
                      </div>
                      <small class="qv-job-meta">
                        <code>{job.job_id}</code>
                        {#if job.queued_at} · Queued {job.queued_at}{/if}
                      </small>
                    </div>
                    <div class="qv-job-actions">
                      {#if waitingJobs.length > 1}
                        <span class="qv-move" role="group" aria-label="Move in line">
                          <button type="button" class="qv-move-btn up" title="Move up" aria-label={`Move ${job.label || job.job_id} up`} disabled={idx === 0 || reordering} on:click={() => moveQueued(job.job_id, -1)}>
                            <Icon name="caret-down" size={14} />
                          </button>
                          <button type="button" class="qv-move-btn" title="Move down" aria-label={`Move ${job.label || job.job_id} down`} disabled={idx === waitingJobs.length - 1 || reordering} on:click={() => moveQueued(job.job_id, 1)}>
                            <Icon name="caret-down" size={14} />
                          </button>
                        </span>
                      {/if}
                      <Button
                        variant={job.paused ? 'primary' : 'ghost'}
                        size="sm"
                        disabled={pausingJobId === job.job_id || cancelingJobId === job.job_id || startingJobId === job.job_id}
                        title={job.paused
                          ? 'Put this job back in line, in its old place.'
                          : 'Hold this job out of the line; the jobs behind it can start.'}
                        on:click={() => pauseJob(job.job_id, !!job.paused)}
                      >
                        <Icon name={job.paused ? 'play' : 'pause'} size={14} />
                        {pausingJobId === job.job_id ? '…' : job.paused ? 'Resume' : 'Hold'}
                      </Button>
                      <Button
                        variant="primary"
                        size="sm"
                        disabled={startingJobId === job.job_id || cancelingJobId === job.job_id}
                        title="Run this job now, in parallel with the fits already running, ignoring the queue order and the CPU/memory limit. The VM may slow down or run out of memory."
                        on:click={() => startJobNow(job.job_id)}
                      >
                        <Icon name="play" size={14} />
                        {startingJobId === job.job_id ? 'Starting…' : 'Start now'}
                      </Button>
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={cancelingJobId === job.job_id || startingJobId === job.job_id}
                        on:click={() => cancelJob(job.job_id)}
                      >
                        <Icon name="prohibit" size={14} />
                        {cancelingJobId === job.job_id ? 'Canceling…' : 'Cancel'}
                      </Button>
                    </div>
                  </li>
                {/each}
              </ul>
            {/if}

            <details class="qv-notify-wrap">
              <summary>Notifications</summary>
            {#if notify}
              <div class="qv-notify">
                <label class="qv-notify-toggle">
                  <input
                    type="checkbox"
                    checked={notify.enabled}
                    disabled={notifyBusy}
                    on:change={(e) => saveNotify(e.currentTarget.checked, notify?.scope ?? 'mine')}
                  />
                  <span>Notify about Quartus jobs</span>
                </label>
                <select
                  value={notify.scope}
                  disabled={notifyBusy || !notify.enabled}
                  aria-label="Notification scope"
                  on:change={(e) => saveNotify(notify?.enabled ?? false, e.currentTarget.value)}
                >
                  <option value="mine">Jobs started from this Mac</option>
                  <option value="all">All jobs on the VM</option>
                </select>
                <small class="qv-notify-hint">
                  Off by default. Polls every {notify.poll_secs}s while the app runs (also in the menu bar). Notifies on job end,
                  first error, a queue wait over 60 min, and a VM outage over 10 min; never on phases.
                  {#if notifyPermission === 'denied'}
                    <strong>Notifications are blocked:</strong> allow them in System Settings → Notifications.
                  {:else if notify.enabled}
                    If nothing appears, check System Settings → Notifications for this app.
                  {/if}
                  {#if notify.last_error}<em> Last poll failed: {notify.last_error}</em>{/if}
                </small>
              </div>
            {/if}

            </details>
          </article>
        {:else if tab === 'history'}
          <article class="qv-card">
            <div class="qv-card-head">
              <div>
                <h2>History</h2>
                <p class="qv-sub">Finished <code>apdt</code> jobs on the VM: how each ended and where its time went.</p>
              </div>
              <div class="qv-head-badges">
                {#if lostJobs.length > 0}
                  <Badge tone="warn">{lostJobs.length} lost</Badge>
                {/if}
                <Badge tone="neutral">{historyAll.length} finished</Badge>
              </div>
            </div>

            {#if historyAll.length}
              <div class="qv-filter" role="group" aria-label="Show results">
                {#each HISTORY_FILTERS as f}
                  <button type="button" class:on={historyFilter === f.id} on:click={() => (historyFilter = f.id)}>
                    {f.label}{#if f.id !== 'all'} <small>{historyAll.filter((j) => j.state === f.id).length}</small>{/if}
                  </button>
                {/each}
              </div>
            {/if}

            {#if !historyAll.length}
              <p class="qv-empty-note">No finished <code>apdt quartus-fit</code> jobs recorded yet.</p>
            {:else if !historyJobs.length}
              <p class="qv-empty-note">No jobs with this result.</p>
            {:else}
              <ul class="qv-jobs">
                {#each historyJobs as job (job.job_id)}
                  {@const jag = agentBadgeInfo(job.agent, 'apdt', 'vm')}
                  {@const t = jobTimes(job)}
                  <li class:qv-job-focus={focusJobId === job.job_id} class="qv-qcard done">
                    <div class="qv-job-main">
                      <div class="qv-job-title">
                        <Badge tone={jobTone(job.state)}>{job.state}</Badge>
                        <span class={`qv-agent-pill sm ${jag.cls}`} title={jag.title}>
                          <Icon name={jag.icon} size={12} />
                          <span>{jag.label}</span>
                        </span>
                        <strong>{job.label || job.job_id}</strong>
                        {#if job.project_name || job.git_branch}
                          <span class="qv-branch-pill sm" title={[job.project_name, job.git_branch].filter(Boolean).join(' @ ')}>
                            <Icon name="git-branch" size={11} />
                            <span>
                              {#if job.project_name}{job.project_name}{/if}{#if job.project_name && job.git_branch} · {/if}{#if job.git_branch}{job.git_branch}{/if}
                            </span>
                          </span>
                        {/if}
                        {#if job.exit_code != null && job.exit_code !== 0}<span class="qv-exit">exit {job.exit_code}</span>{/if}
                      </div>
                      <div class="qv-job-chips">
                        {#if job.finished_at}<span class="qv-chip" title={job.finished_at}><b>Finished</b> {ago(job.finished_at)} ago</span>{/if}
                        {#if t.run != null}<span class="qv-chip"><b>Ran</b> {fmtDur(t.run)}</span>{/if}
                        {#if t.queue != null && t.queue > 0}<span class="qv-chip"><b>Queued</b> {fmtDur(t.queue)}</span>{/if}
                        {#if t.paused > 0}<span class="qv-chip" title="Time the job was paused; not counted in Ran."><b>Paused</b> {fmtDur(t.paused)}</span>{/if}
                        {#if t.total != null}<span class="qv-chip"><b>Total</b> {fmtDur(t.total)}</span>{/if}
                      </div>
                      {#if job.state === 'lost'}
                        <small class="qv-job-note">Its process disappeared without a result (the VM restarted or it was killed).</small>
                      {:else if job.state === 'canceled'}
                        <small class="qv-job-note">Stopped by request{#if t.run != null} after {fmtDur(t.run)} of running{/if}.</small>
                      {/if}
                      <small class="qv-job-meta">
                        <code>{job.job_id}</code>
                        {#if job.started_at} · Started {job.started_at}{/if}
                        {#if job.finished_at} · Finished {job.finished_at}{/if}
                      </small>
                      {#if job.remote_dir}<small class="qv-job-dir" title={job.remote_dir}>{job.remote_dir}</small>{/if}
                    </div>
                    <div class="qv-job-actions">
                      <Button variant="ghost" size="sm" on:click={() => toggleDetail(job)}>
                        <Icon name={detailOpen[job.job_id] ? 'caret-down' : 'caret-right'} size={14} />
                        {job.state === 'succeeded' ? 'Phases' : 'Why & phases'}
                      </Button>
                    </div>
                    {#if isFinished(job) && detailOpen[job.job_id]}
                      {@const d = details[job.job_id]}
                      {@const jt = jobTimes(job)}
                      <div class="qv-job-detail">
                        {#if detailLoading[job.job_id]}
                          <p class="qv-empty-note">Reading the job record from the VM…</p>
                        {:else if detailError[job.job_id]}
                          <p class="qv-empty-note">Could not read details: {detailError[job.job_id]}</p>
                        {:else if d}
                          <div class="qv-stats">
                            <div><small>Result</small><strong>{job.state}{#if job.exit_code != null} · exit {job.exit_code}{/if}</strong></div>
                            <div><small>Total</small><strong>{fmtDur(d.totalSecs ?? jt.total)}</strong></div>
                            <div><small>Waited in queue</small><strong>{fmtDur(d.queueSecs)}</strong></div>
                            <div><small>Compile time</small><strong>{fmtDur(d.runSecs)}</strong></div>
                          </div>
                          {#if d.phases.length}
                            {@const maxSecs = Math.max(1, ...d.phases.map((p) => p.secs ?? 0))}
                            {@const sumSecs = d.phases.reduce((a, p) => a + (p.secs ?? 0), 0)}
                            <div class="qv-phases">
                              {#each d.phases as p}
                                <div class="qv-phase-row {stageClass(p.id)}">
                                  <span class="qv-phase-name">{stageShortName(p.id, p.id)}</span>
                                  <div class="qv-phase-track">
                                    <div class="qv-phase-fill" style={`width:${p.secs != null ? Math.max(3, Math.round((p.secs / maxSecs) * 100)) : 0}%`}></div>
                                  </div>
                                  <span class="qv-phase-time">
                                    {p.done ? fmtDur(p.secs) : 'stopped here'}
                                    {#if p.secs != null && sumSecs > 0}<small>{Math.round((p.secs / sumSecs) * 100)}%</small>{/if}
                                  </span>
                                  <span class="qv-phase-mem">{p.peak ? `peak ${p.peak}` : ''}</span>
                                </div>
                              {/each}
                            </div>
                          {:else}
                            <p class="qv-empty-note">No compile phases were recorded for this job.</p>
                          {/if}
                          {#if d.settings}
                            <small class="qv-job-meta">Requested settings {d.settings === 'confirmed' ? 'confirmed in the Synthesis report' : 'did not match the Synthesis report'}.</small>
                          {/if}
                          {#if job.state !== 'succeeded' && (d.firstError || d.failReason || d.phaseAtEnd)}
                            <div class="qv-job-error">
                              {#if d.phaseAtEnd}<div><b>Ended during:</b> {stageShortName(d.phaseAtEnd, d.phaseAtEnd)}</div>{/if}
                              {#if d.failReason}<div><b>Reason:</b> {d.failReason}</div>{/if}
                              {#if d.firstError}<div><b>First error:</b> {d.firstError}</div>{/if}
                            </div>
                          {/if}
                        {/if}
                      </div>
                    {/if}
                  </li>
                {/each}
              </ul>
            {/if}
          </article>
        {:else if tab === 'folders'}
          <article class="qv-card">
            <div class="qv-card-head">
              <div>
                <h2>Occupied Space by Folder</h2>
                <p class="qv-sub">
                  Top build &amp; job folders under <code>{res?.disk_path ?? 'remote base dir'}</code>.
                </p>
              </div>
              <div class="qv-head-badges">
                {#if res?.folders?.length}
                  <Badge tone="neutral">{formatKb(totalFoldersKb(res.folders))} across {res.folders.length} folders</Badge>
                {/if}
                {#if diskPct != null}
                  <Badge tone={diskPct >= 92 ? 'danger' : diskPct >= 85 ? 'warn' : 'accent'}>
                    {diskPct}% disk used · {formatKb(res?.disk_avail_kb)} free
                  </Badge>
                {/if}
              </div>
            </div>

            {#if !res?.folders?.length}
              <p class="qv-empty-note">No build or job folders found yet on the VM.</p>
            {:else}
              {@const topKb = maxFolderKb(res.folders)}
              <ul class="qv-folders">
                {#each res.folders as f (f.path)}
                  <li>
                    <div class="qv-folder-row">
                      <div class="qv-folder-name">
                        <strong>{f.name}</strong>
                        <small title={f.path}>{f.path}</small>
                      </div>
                      <span class="qv-folder-sz">{formatKb(f.size_kb)}</span>
                    </div>
                    <div class="qv-bar-track">
                      <div class="qv-bar-fill" style={`width:${Math.max(4, Math.round((f.size_kb / topKb) * 100))}%`}></div>
                    </div>
                  </li>
                {/each}
              </ul>
            {/if}
          </article>
        {/if}
      {/if}
    </div>
  {/if}

  <div class="qv-stack" hidden={tab !== 'config'}>
    <QuartusVmCard
      onConfiguredChange={(configured) => {
        if (!configured) onStatusChange(null);
      }}
      onSaved={handleConfigSaved}
    />
  </div>
</section>

<style>
  .qv-header { display: flex; justify-content: space-between; align-items: flex-start; gap: 16px; flex-wrap: wrap; max-width: 1060px; grid-template-columns: none; }
  .qv-header > div:first-child { flex: 1 1 360px; min-width: 0; }
  .qv-header-ctrls { display: flex; align-items: center; justify-content: flex-end; gap: 10px; padding-top: 6px; margin-left: auto; flex-shrink: 0; }

  /* Split Refresh Button */
  .qv-refresh-split {
    position: relative;
    display: inline-flex;
    align-items: stretch;
    border-radius: var(--ctrl-radius);
    border: 1px solid var(--border-strong);
    background: var(--bg-surface);
    height: var(--ctrl-h-sm);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.04);
  }
  .qv-split-refresh,
  .qv-split-timer {
    appearance: none;
    background: transparent;
    border: 0;
    color: var(--text);
    font: inherit;
    font-size: var(--ctrl-font-sm);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: background-color 0.14s ease, color 0.14s ease;
  }
  .qv-split-refresh {
    width: var(--ctrl-h-sm);
    padding: 0;
    border-top-left-radius: calc(var(--ctrl-radius) - 1px);
    border-bottom-left-radius: calc(var(--ctrl-radius) - 1px);
    border-right: 1px solid var(--border-subtle);
  }
  .qv-split-timer {
    gap: 6px;
    padding: 0 10px;
    border-top-right-radius: calc(var(--ctrl-radius) - 1px);
    border-bottom-right-radius: calc(var(--ctrl-radius) - 1px);
    font-weight: 500;
    white-space: nowrap;
  }
  .qv-split-refresh:hover:not(:disabled),
  .qv-split-timer:hover {
    background: var(--bg-hover);
    color: var(--accent);
  }
  .qv-split-refresh:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .qv-split-timer.is-active {
    background: var(--accent-soft-bg);
    color: var(--accent-soft-text);
  }
  .qv-split-refresh.is-spinning :global(svg) {
    animation: qv-spin 0.9s linear infinite;
  }
  .qv-timer-dot {
    width: 7px;
    height: 7px;
    border-radius: 999px;
    background: var(--text-faint);
  }
  .qv-timer-dot.on {
    background: var(--accent-solid);
    box-shadow: 0 0 0 3px rgba(31, 109, 61, 0.18);
  }
  .qv-refresh-menu {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 45;
    min-width: 164px;
    padding: 5px;
    background: var(--bg-surface);
    border: 1px solid var(--border-strong);
    border-radius: 10px;
    box-shadow: 0 12px 28px var(--shadow);
    display: grid;
    gap: 2px;
  }
  .qv-refresh-opt {
    appearance: none;
    background: transparent;
    border: 0;
    border-radius: 6px;
    color: var(--text);
    font: inherit;
    font-size: 12.5px;
    padding: 7px 9px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    cursor: pointer;
    text-align: left;
  }
  .qv-refresh-opt:hover {
    background: var(--bg-hover);
  }
  .qv-refresh-opt.is-selected {
    background: var(--accent-soft-bg);
    color: var(--accent-soft-text);
    font-weight: 600;
  }

  .qv-stack { padding-top: 20px; display: grid; gap: 18px; max-width: 1060px; }
  .qv-stack[hidden] { display: none; }

  .qv-status-bar { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; }
  .qv-badges, .qv-head-badges, .qv-status-right { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .qv-holder { font-size: 12px; padding: 3px 8px; border-radius: 6px; background: var(--bg-input); border: 1px solid var(--border); max-width: 440px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .qv-ts { font-size: 12px; color: var(--text-muted); font-variant-numeric: tabular-nums; }
  .qv-restore-alerts {
    appearance: none;
    background: var(--bg-subtle);
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 3px 10px;
    font: inherit;
    font-size: 11.5px;
    color: var(--text-secondary);
    cursor: pointer;
  }
  .qv-restore-alerts:hover {
    background: var(--bg-hover);
    color: var(--text-strong);
  }

  /* Dismissable Alerts */
  .qv-alerts { display: grid; gap: 10px; }
  .qv-alert {
    display: flex;
    align-items: flex-start;
    gap: 12px;
    padding: 12px 14px 12px 16px;
    border-radius: 10px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-card);
  }
  .qv-alert.tone-danger { background: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text); }
  .qv-alert.tone-warn { background: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text); }
  .qv-alert.tone-info { background: var(--info-bg); border-color: var(--info-border); color: var(--info-text); }
  .qv-alert-ic { display: inline-flex; padding-top: 2px; flex-shrink: 0; }
  .qv-alert-body { display: grid; gap: 2px; font-size: 13px; flex: 1; min-width: 0; }
  .qv-alert-body p { margin: 0; opacity: 0.92; line-height: 1.45; }
  .qv-alert-dismiss {
    appearance: none;
    background: transparent;
    border: 0;
    color: currentColor;
    opacity: 0.65;
    width: 24px;
    height: 24px;
    border-radius: 6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    flex-shrink: 0;
    transition: opacity 0.14s ease, background-color 0.14s ease;
  }
  .qv-alert-dismiss:hover {
    opacity: 1;
    background: rgba(128, 128, 128, 0.14);
  }

  .qv-metrics { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 16px; }
  .qv-metric-card, .qv-card {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 20px 22px;
    display: grid;
    gap: 14px;
    align-content: start;
  }
  .qv-metric-head, .qv-card-head { display: flex; justify-content: space-between; align-items: flex-start; gap: 10px; flex-wrap: wrap; }
  .qv-metric-label { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-secondary); }
  .qv-metric-val { display: flex; align-items: baseline; gap: 8px; font-variant-numeric: tabular-nums; }
  .qv-metric-val strong { font-size: 24px; font-weight: 700; color: var(--text-strong); letter-spacing: -0.02em; }
  .qv-metric-val small { font-size: 12.5px; color: var(--text-muted); }
  .qv-metric-sub { margin: 0; font-size: 12px; color: var(--text-muted); font-variant-numeric: tabular-nums; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .qv-meter { height: 8px; border-radius: 999px; background: var(--bg-subtle); border: 1px solid var(--border-subtle); overflow: hidden; }
  .qv-meter-fill { height: 100%; border-radius: 999px; transition: width 0.25s ease; }
  .qv-meter-fill.tone-ok { background: var(--accent-solid); }
  .qv-meter-fill.tone-warn { background: var(--warn-border); }
  .qv-meter-fill.tone-err { background: var(--danger-border); }

  .qv-card h2 { margin: 0; font-size: 14px; font-weight: 700; color: var(--text-strong); }
  .qv-sub { margin: 2px 0 0; font-size: 12.5px; color: var(--text-muted); }
  .qv-capacity { margin: 0; font-size: 13px; color: var(--text-muted); }
  .qv-empty-note { margin: 0; font-size: 13px; color: var(--text-muted); padding: 6px 0 2px; }

  /* Active Fits Section (no outer wrapper box) */
  .qv-fits-sec { display: grid; gap: 12px; }
  .qv-section-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-end;
    gap: 12px;
    flex-wrap: wrap;
    padding: 4px 2px 0;
  }
  .qv-section-head h2 { margin: 0; font-size: 15px; font-weight: 700; color: var(--text-strong); }
  .qv-fits-list { display: grid; gap: 14px; }
  .qv-fit-card {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 20px 22px;
    display: grid;
    gap: 16px;
  }
  .qv-fit-top {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 18px;
    flex-wrap: wrap;
  }
  .qv-fit-ident { display: grid; gap: 7px; min-width: 0; flex: 1 1 320px; }
  .qv-fit-title-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .qv-fit-name {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
    color: var(--text-strong);
    letter-spacing: -0.01em;
  }
  .qv-fit-rev {
    font-size: 11.5px;
    padding: 2px 7px;
    border-radius: 5px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }
  .qv-live-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 9px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 600;
    background: color-mix(in srgb, var(--stage, var(--stage-other)) 18%, transparent);
    color: var(--text-strong);
    border: 1px solid var(--stage, var(--info-border));
  }
  .qv-pulse {
    width: 7px;
    height: 7px;
    border-radius: 999px;
    background: currentColor;
    animation: qv-pulse 1.5s ease-in-out infinite;
  }
  .qv-fit-context-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .qv-fit-step {
    font-size: 12px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .qv-fit-telemetry {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    flex-shrink: 0;
  }
  .qv-fit-kpis {
    display: inline-flex;
    align-items: stretch;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    border-radius: 9px;
    overflow: hidden;
    font-variant-numeric: tabular-nums;
  }
  .qv-kpi {
    display: grid;
    gap: 2px;
    padding: 6px 12px;
    min-width: 68px;
    border-right: 1px solid var(--border-subtle);
  }
  .qv-kpi:last-child { border-right: none; }
  .qv-kpi-lbl {
    font-size: 10px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-muted);
  }
  .qv-kpi-val {
    font-size: 15px;
    font-weight: 700;
    color: var(--text-strong);
    line-height: 1.15;
  }
  .qv-fit-act {
    padding-left: 4px;
  }

  /* Unified Phase Cards */
  .qv-phases {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }
  .qv-phases.is-single {
    max-width: 420px;
  }
  .qv-node-dot {
    width: 7px;
    height: 7px;
    border-radius: 999px;
    background: currentColor;
    animation: qv-pulse 1.5s ease-in-out infinite;
  }
  .qv-phase-box {
    position: relative;
    overflow: hidden;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    border-radius: 10px;
    padding: 12px 13px 11px;
    display: grid;
    gap: 5px;
    align-content: start;
  }
  .qv-phase-bar {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 3px;
    background: var(--border);
  }
  .qv-phase-bar { background: var(--stage, var(--border)); }
  .qv-phase-box.st-pending .qv-phase-bar { opacity: 0.45; }
  .qv-phase-box.st-failed .qv-phase-bar { background: var(--danger-border); }
  .qv-phase-box.st-done { border-color: var(--accent-soft-border); }
  .qv-phase-box.st-running {
    border-color: var(--info-border);
    background: var(--info-bg);
  }
  .qv-phase-box.st-failed {
    border-color: var(--danger-border);
    background: var(--danger-bg);
  }
  .qv-phase-box.st-pending { opacity: 0.7; }
  .qv-phase-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 6px;
  }
  .qv-phase-title-wrap {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .qv-phase-ic {
    width: 18px;
    height: 18px;
    border-radius: 999px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-size: 10px;
    font-weight: 700;
    flex-shrink: 0;
    border: 1px solid var(--border-strong);
    background: var(--bg-card);
    color: var(--text-muted);
  }
  .qv-phase-ic.st-done {
    background: var(--accent-solid);
    border-color: var(--accent-solid);
    color: var(--accent-on-solid);
  }
  .qv-phase-ic.st-running {
    background: var(--bg-card);
    border-color: var(--info-border);
    color: var(--info-text);
  }
  .qv-phase-ic.st-failed {
    background: var(--danger-border);
    border-color: var(--danger-border);
    color: #fff;
  }
  .qv-phase-name {
    font-size: 12px;
    font-weight: 700;
    color: var(--text-strong);
    line-height: 1.25;
  }
  .qv-phase-state {
    font-size: 10px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-muted);
    flex-shrink: 0;
  }
  .qv-phase-state.st-done { color: var(--accent-soft-text); }
  .qv-phase-state.st-running { color: var(--info-text); }
  .qv-phase-state.st-failed { color: var(--danger-text); }
  .qv-phase-time {
    font-size: 18px;
    font-weight: 700;
    color: var(--text-strong);
    font-variant-numeric: tabular-nums;
    letter-spacing: -0.01em;
    padding-top: 2px;
  }
  .qv-phase-box.st-pending .qv-phase-time {
    color: var(--text-muted);
    font-weight: 500;
  }
  .qv-phase-detail {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* Proportional Phase Time Allocation Bar */
  .qv-timeline { display: grid; gap: 7px; }
  .qv-timeline-bar {
    height: 10px;
    border-radius: 999px;
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    overflow: hidden;
    display: flex;
    gap: 2px;
    padding: 1px;
  }
  .qv-tseg {
    height: 100%;
    border-radius: 999px;
    transition: flex-grow 0.3s ease;
  }
  .qv-tseg.is-running {
    background-image: linear-gradient(
      -45deg,
      rgba(255, 255, 255, 0.22) 25%,
      transparent 25%,
      transparent 50%,
      rgba(255, 255, 255, 0.22) 50%,
      rgba(255, 255, 255, 0.22) 75%,
      transparent 75%,
      transparent
    );
    background-size: 14px 14px;
    animation: qv-stripe 1s linear infinite;
  }
  .qv-tseg, .qv-tleg-dot { background-color: var(--stage, var(--stage-other)); }

  .qv-timeline-legend {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    font-size: 11.5px;
    color: var(--text-secondary);
    font-variant-numeric: tabular-nums;
  }
  .qv-tleg-item { display: inline-flex; align-items: center; gap: 5px; }
  .qv-tleg-dot { width: 8px; height: 8px; border-radius: 999px; flex-shrink: 0; }
  .qv-tleg-item small { color: var(--text-muted); }

  /* Collapsible Low-Relevance Details */
  .qv-fit-details {
    border-top: 1px solid var(--border-subtle);
    padding-top: 10px;
  }
  .qv-fit-details summary {
    list-style: none;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    cursor: pointer;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-secondary);
    user-select: none;
  }
  .qv-fit-details summary::-webkit-details-marker { display: none; }
  .qv-fit-details[open] .qv-details-title :global(svg) {
    transform: rotate(90deg);
  }
  .qv-details-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .qv-details-title :global(svg) {
    transition: transform 0.16s ease;
  }
  .qv-details-pills {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    font-size: 11.5px;
    font-weight: 500;
    color: var(--text-muted);
  }
  .qv-details-pills span {
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
  }
  .qv-details-body {
    padding-top: 14px;
    display: grid;
    gap: 16px;
  }
  .qv-subsec { display: grid; gap: 8px; }
  .qv-subsec h3 {
    margin: 0;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-muted);
  }
  .qv-subsec-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
  }

  .qv-add-detail-form {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
    padding: 8px 10px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    border-radius: 8px;
  }
  .qv-detail-input {
    height: var(--ctrl-h-xs);
    padding: 0 9px;
    border-radius: 6px;
    border: 1px solid var(--border);
    background: var(--bg-input);
    color: var(--text);
    font: inherit;
    font-size: 12px;
  }
  .qv-detail-input.label { width: 150px; }
  .qv-detail-input.value { flex: 1; min-width: 180px; }

  .qv-kv-grid {
    margin: 0;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px 14px;
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    border-radius: 8px;
    padding: 10px 12px;
  }
  .qv-kv-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    min-width: 0;
    font-size: 12px;
  }
  .qv-kv-item dt { color: var(--text-muted); flex-shrink: 0; }
  .qv-kv-item dd {
    margin: 0;
    min-width: 0;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
  }
  .qv-kv-item dd code,
  .qv-kv-item dd span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 11.5px;
    color: var(--text);
  }
  .qv-kv-del {
    appearance: none;
    background: transparent;
    border: 0;
    color: var(--text-muted);
    cursor: pointer;
    padding: 2px;
    display: inline-flex;
    border-radius: 4px;
  }
  .qv-kv-del:hover { color: var(--danger-text); background: var(--danger-bg); }

  .qv-log-tail {
    margin: 0;
    padding: 10px 12px;
    border-radius: 8px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-input);
    font-size: 11.5px;
    line-height: 1.45;
    max-height: 180px;
    overflow: auto;
    color: var(--text-secondary);
  }

  .qv-table-wrap { overflow-x: auto; }
  .qv-table { width: 100%; border-collapse: collapse; font-size: 12.5px; font-variant-numeric: tabular-nums; }
  .qv-table th { text-align: left; font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--text-muted); padding: 7px 10px; border-bottom: 1px solid var(--border-subtle); }
  .qv-table td { padding: 8px 10px; border-bottom: 1px solid var(--border-subtle); vertical-align: middle; }
  .qv-table tr:last-child td { border-bottom: none; }
  .qv-table th.num, .qv-table td.num { text-align: right; white-space: nowrap; }
  .qv-cmd { max-width: 340px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .qv-dim { color: var(--text-secondary); }

  .qv-folders, .qv-jobs { list-style: none; margin: 0; padding: 0; display: grid; gap: 12px; }
  .qv-folders li { display: grid; gap: 6px; }
  .qv-folder-row { display: flex; justify-content: space-between; align-items: baseline; gap: 12px; }
  .qv-folder-name { display: grid; min-width: 0; }
  .qv-folder-name strong { font-size: 13px; color: var(--text); }
  .qv-folder-name small { font-size: 11.5px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .qv-folder-sz { font-size: 12.5px; font-weight: 600; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .qv-bar-track { height: 6px; border-radius: 999px; background: var(--bg-subtle); overflow: hidden; }
  .qv-bar-fill { height: 100%; border-radius: 999px; background: var(--accent-solid); opacity: 0.85; }

  .qv-jobs li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 12px 0;
    border-top: 1px solid var(--border-subtle);
  }
  .qv-jobs li:first-child { border-top: none; padding-top: 0; }
  .qv-jobs li { flex-wrap: wrap; }
  .qv-job-actions { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .qv-job-chips { display: flex; gap: 6px; flex-wrap: wrap; margin-top: 2px; }
  .qv-chip { font-size: 11.5px; padding: 1px 8px; border-radius: 999px; background: var(--bg-subtle); color: var(--text); font-variant-numeric: tabular-nums; }
  .qv-chip b { font-weight: 600; color: var(--text-muted); margin-right: 3px; }
  .qv-job-detail { flex-basis: 100%; display: grid; gap: 10px; padding: 10px 12px; border-radius: var(--ctrl-radius); background: var(--bg-subtle); }
  .qv-stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(130px, 1fr)); gap: 10px; }
  .qv-stats div { display: grid; gap: 1px; }
  .qv-stats small { font-size: 11px; color: var(--text-muted); text-transform: uppercase; letter-spacing: 0.04em; }
  .qv-stats strong { font-size: 14px; font-variant-numeric: tabular-nums; }
  .qv-phases { display: grid; gap: 6px; }
  .qv-phase-row { display: grid; grid-template-columns: 110px 1fr 120px 110px; align-items: center; gap: 10px; font-size: 12.5px; }
  .qv-phase-track { height: 8px; border-radius: 999px; background: var(--bg); overflow: hidden; }
  .qv-phase-fill { height: 100%; border-radius: 999px; background: var(--stage, var(--accent-solid)); }
  .qv-phase-time { font-variant-numeric: tabular-nums; font-weight: 600; white-space: nowrap; }
  .qv-phase-time small { margin-left: 6px; font-weight: 400; color: var(--text-muted); }
  .qv-phase-mem { color: var(--text-muted); font-size: 11.5px; white-space: nowrap; }
  .qv-job-error { display: grid; gap: 2px; font-size: 12.5px; padding: 8px 10px; border-radius: var(--ctrl-radius); border: 1px solid var(--border-subtle); }

  .qv-sub-head { margin: 14px 0 6px; font-size: 12px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.05em; color: var(--text-muted); }
  .qv-sub-head small { margin-left: 8px; font-weight: 400; text-transform: none; letter-spacing: 0; }
  .qv-link { background: none; border: none; padding: 0; color: var(--accent-solid); cursor: pointer; font: inherit; text-decoration: underline; }
  .qv-qcard { position: relative; display: flex; align-items: center; gap: 12px; }
  .qv-qcard.waiting { padding-left: 4px; }
  .qv-qcard.waiting.sortable { cursor: grab; touch-action: pan-y; }
  .qv-queue-list.sorting { user-select: none; cursor: grabbing; }
  .qv-queue-list.sorting .qv-qcard { cursor: grabbing; }
  .qv-qcard.dragging { opacity: 0.45; }
  .qv-qcard.drop-before::before, .qv-qcard.drop-after::after { content: ''; position: absolute; left: 0; right: 0; height: 3px; border-radius: 2px; background: var(--accent-solid); }
  .qv-qcard.drop-before::before { top: -2px; }
  .qv-qcard.drop-after::after { bottom: -2px; }
  .qv-qcard.is-paused { border-left: 3px solid var(--warn-solid, #d9a400); padding-left: 10px; background: color-mix(in srgb, var(--warn-solid, #d9a400) 7%, transparent); }
  .qv-chip.warn { background: color-mix(in srgb, var(--warn-solid, #d9a400) 18%, var(--bg-subtle)); }
  .qv-notice { display: flex; align-items: flex-start; justify-content: space-between; gap: 10px; margin: 8px 0 4px; padding: 8px 12px; border-radius: var(--ctrl-radius); font-size: 12.5px; border: 1px solid var(--border-subtle); background: var(--bg-subtle); }
  .qv-notice.ok { border-color: color-mix(in srgb, var(--accent-solid) 45%, transparent); }
  .qv-notice.warn { border-color: var(--warn-solid, #d9a400); background: color-mix(in srgb, var(--warn-solid, #d9a400) 12%, transparent); }
  .qv-notice button { background: none; border: none; color: inherit; cursor: pointer; font-size: 16px; line-height: 1; padding: 0 2px; }
  .qv-qcard.is-paused .qv-job-main { opacity: 0.9; }
  .qv-qcard .qv-job-main { flex: 1 1 280px; }
  .qv-qcard .qv-job-actions { margin-left: auto; }
  .qv-grip { width: 12px; height: 22px; flex: none; opacity: 0.55; background-image: radial-gradient(circle, currentColor 1.4px, transparent 1.6px); background-size: 6px 7px; color: var(--text-muted); }
  .qv-grip.off { visibility: hidden; }
  .qv-pos { flex: none; width: 26px; height: 26px; border-radius: 999px; display: grid; place-items: center; font-size: 12.5px; font-weight: 700; background: var(--bg-subtle); color: var(--text); font-variant-numeric: tabular-nums; }
  .qv-move { display: inline-flex; gap: 2px; }
  .qv-move-btn { display: grid; place-items: center; width: 26px; height: 26px; border: 1px solid var(--border-subtle); border-radius: var(--ctrl-radius); background: var(--bg); color: var(--text); cursor: pointer; }
  .qv-move-btn.up :global(svg) { transform: rotate(180deg); }
  .qv-move-btn:disabled { opacity: 0.35; cursor: default; }
  .qv-job-note { font-size: 12px; color: var(--text-secondary); }
  .qv-filter { display: flex; gap: 6px; flex-wrap: wrap; margin: 4px 0 12px; }
  .qv-filter button { border: 1px solid var(--border-subtle); background: var(--bg); color: var(--text); border-radius: 999px; padding: 3px 11px; font-size: 12px; cursor: pointer; }
  .qv-filter button.on { background: var(--accent-solid); border-color: var(--accent-solid); color: var(--on-accent, #fff); }
  .qv-filter button small { opacity: 0.7; margin-left: 2px; }
  .qv-notify-wrap { margin-top: 18px; }
  .qv-notify-wrap > summary { cursor: pointer; font-size: 12.5px; font-weight: 600; color: var(--text-secondary); }
  .qv-job-main { display: grid; gap: 3px; min-width: 0; }
  .qv-job-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; font-size: 13px; }
  .qv-exit { font-size: 11.5px; color: var(--text-muted); font-variant-numeric: tabular-nums; }
  .qv-job-meta, .qv-job-dir { font-size: 11.5px; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  /* AI Agent Brand Badges & Git Branch Pills */
  .qv-agent-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 9px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 700;
    line-height: 1.25;
    border: 1px solid transparent;
    white-space: nowrap;
  }
  .qv-agent-pill.sm {
    padding: 2px 7px;
    font-size: 11px;
  }
  .qv-agent-pill.ag-claude {
    background: rgba(217, 119, 87, 0.14);
    border-color: rgba(217, 119, 87, 0.36);
    color: #c85a37;
  }
  .qv-agent-pill.ag-codex {
    background: rgba(16, 163, 127, 0.14);
    border-color: rgba(16, 163, 127, 0.36);
    color: #0d8a6a;
  }
  .qv-agent-pill.ag-gemini {
    background: rgba(78, 130, 238, 0.14);
    border-color: rgba(78, 130, 238, 0.36);
    color: #2563eb;
  }
  .qv-agent-pill.ag-antigravity {
    background: rgba(14, 165, 233, 0.14);
    border-color: rgba(14, 165, 233, 0.38);
    color: #0284c7;
  }
  .qv-agent-pill.ag-cursor {
    background: rgba(99, 102, 241, 0.14);
    border-color: rgba(99, 102, 241, 0.36);
    color: #4f46e5;
  }
  .qv-agent-pill.ag-windsurf {
    background: rgba(13, 148, 136, 0.14);
    border-color: rgba(13, 148, 136, 0.36);
    color: #0f766e;
  }
  .qv-agent-pill.ag-vscode {
    background: rgba(59, 130, 246, 0.13);
    border-color: rgba(59, 130, 246, 0.32);
    color: #1d4ed8;
  }
  .qv-agent-pill.ag-cli,
  .qv-agent-pill.ag-apdt,
  .qv-agent-pill.ag-mcp {
    background: var(--accent-soft-bg);
    border-color: var(--accent-soft-border);
    color: var(--accent-soft-text);
  }
  .qv-agent-pill.ag-external {
    background: var(--warn-bg);
    border-color: var(--warn-border);
    color: var(--warn-text);
  }
  @media (prefers-color-scheme: dark) {
    .qv-agent-pill.ag-claude { color: #f29b7e; }
    .qv-agent-pill.ag-codex { color: #4adeb8; }
    .qv-agent-pill.ag-gemini { color: #8ab4f8; }
    .qv-agent-pill.ag-antigravity { color: #56ccf2; }
    .qv-agent-pill.ag-cursor { color: #a5b4fc; }
    .qv-agent-pill.ag-windsurf { color: #5eead4; }
    .qv-agent-pill.ag-vscode { color: #93c5fd; }
  }

  .qv-branch-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 8px;
    border-radius: 6px;
    font-size: 11.5px;
    font-weight: 500;
    background: var(--bg-input);
    border: 1px solid var(--border);
    color: var(--text-secondary);
    max-width: 280px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .qv-branch-pill.sm {
    padding: 2px 7px;
    font-size: 11px;
  }
  .qv-branch-pill span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  @keyframes qv-spin {
    from { transform: rotate(0deg); }
    to { transform: rotate(360deg); }
  }
  @keyframes qv-pulse {
    0%, 100% { opacity: 1; transform: scale(1); }
    50% { opacity: 0.45; transform: scale(0.82); }
  }
  @keyframes qv-stripe {
    from { background-position: 0 0; }
    to { background-position: 14px 0; }
  }

  @media (max-width: 960px) {
    .qv-metrics,
    .qv-kv-grid { grid-template-columns: 1fr; }
    .qv-phases { grid-template-columns: repeat(2, minmax(0, 1fr)) !important; }
  }
  @media (max-width: 600px) {
    .qv-phases { grid-template-columns: 1fr !important; }
  }
</style>
