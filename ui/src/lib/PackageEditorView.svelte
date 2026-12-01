<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { open as pick, save as saveAs } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, EmptyState, Icon, Modal, Tabs } from '@ui';
  import { errorMessage } from './backend';
  import { coresTreeStore } from './coresStore';
  import { disabledList } from './coreStateStore';
  import { plural, size } from './coresFormat';
  import { formA11y } from './formValidation';
  import LintFindings from './LintFindings.svelte';
  import {
    packageEditorDirty,
    packageEditorState,
    snapshotPackageDoc,
    type PackageEditorTab,
  } from './packageEditorStore';
  import { showToast } from './toastStore';
  import {
    builderNextName,
    buildsConfig,
    githubAuthStatus,
    githubConnectPat,
    githubDevicePoll,
    githubDeviceStart,
    githubDisconnect,
    githubSaveOauthClientId,
    githubSubmitOpenfpgaCore,
    githubVerifySubmissionRepo,
    openExternalUrl,
    openfpgaPrefilledUrl,
    pkgEditorOpen,
    pkgEditorPreviewBanner,
    pkgEditorPreviewIcon,
    pkgEditorSaveToBuilds,
    pkgEditorSaveZip,
    setBuildsConfig,
  } from './tau-api';
  import type {
    BuildScheme,
    DeviceFlowStart,
    Fit,
    GitHubAuthStatus,
    PackageDocument,
    SchemeField,
    TemplateSource,
  } from './types';

  export let card = '';
  export let openBuilds: () => void = () => {};

  let formEl: HTMLFormElement | undefined;
  let loadError = '';
  let busy = false;
  let saveError = '';
  let schemeNote = '';

  let buildsDir = '';
  let buildsCustom: BuildScheme[] = [];

  type PendingGuard =
    | {
        kind: 'open';
        source: TemplateSource;
        label: string;
        nextSourceKind: 'zip' | 'folder' | 'card';
        nextSourcePath?: string;
        nextCardCoreId?: string;
      }
    | { kind: 'revert' };
  let pendingGuard: PendingGuard | null = null;

  const TABS = [
    { id: 'metadata', label: 'Metadata & Platform', icon: 'sliders-horizontal' },
    { id: 'hardware', label: 'Hardware', icon: 'cpu' },
    { id: 'artwork', label: 'Artwork', icon: 'image' },
    { id: 'ecosystem', label: 'Updaters & Ecosystem', icon: 'package' },
    { id: 'json', label: 'Advanced JSON & Files', icon: 'list-bullets' },
    { id: 'export', label: 'Export', icon: 'download-simple' },
  ];

  type OriginKey = 'analogue' | 'library' | 'pocketsync' | 'pupdate' | 'tau';
  const ORIGINS: Record<OriginKey, { label: string; tone: 'neutral' | 'info' | 'accent' | 'warn'; title: string }> = {
    analogue: { label: 'Analogue OS', tone: 'neutral', title: 'Read directly by Analogue Pocket firmware' },
    library: { label: 'openFPGA Library', tone: 'info', title: 'Indexed or required by openFPGA Library' },
    pocketsync: { label: 'PocketSync', tone: 'accent', title: 'Used by PocketSync desktop manager' },
    pupdate: { label: 'pupdate', tone: 'warn', title: 'Used by pupdate CLI/updater & plugins' },
    tau: { label: 'Tau Omega', tone: 'info', title: 'Used by Tau Omega / Tau Alpha tooling' },
  };

  const KNOWN_PUPDATE_PLUGINS = [
    'playstation-game-files',
    'jotego-analogizer-config',
    'analogizer-config',
    'jotego-platform-names',
    'coinop-license',
    'jotego-beta-key',
  ];

  type JsonFileKey = 'data_json' | 'interact_json' | 'video_json' | 'audio_json' | 'input_json' | 'variants_json';
  const JSON_FILES_META: {
    key: JsonFileKey;
    filename: string;
    subtitle: string;
    origins: OriginKey[];
  }[] = [
    { key: 'data_json', filename: 'data.json', subtitle: 'Data slots, BIOS files, optional md5 & alternate_filenames', origins: ['analogue', 'pocketsync', 'pupdate'] },
    { key: 'interact_json', filename: 'interact.json', subtitle: 'Interactive core menu variables & DIP switches', origins: ['analogue'] },
    { key: 'video_json', filename: 'video.json', subtitle: 'scaler_modes & optional display_modes', origins: ['analogue', 'pocketsync', 'pupdate'] },
    { key: 'audio_json', filename: 'audio.json', subtitle: 'Audio routing, sample rate & gain parameters', origins: ['analogue'] },
    { key: 'input_json', filename: 'input.json', subtitle: 'Controller definitions & default button mappings', origins: ['analogue'] },
    { key: 'variants_json', filename: 'variants.json', subtitle: 'Hardware variant configurations (up to 8 variants)', origins: ['analogue'] },
  ];

  const FITS: { id: Fit; label: string }[] = [
    { id: 'contain', label: 'Contain' },
    { id: 'cover', label: 'Cover' },
    { id: 'stretch', label: 'Stretch' },
  ];

  let aiToolInput = '';
  let pluginInput = '';

  // Submission & GitHub linking state
  let ghAuth: GitHubAuthStatus = {
    connected: false,
    method: 'none',
    login: '',
    name: '',
    avatar_url: '',
    gh_cli_available: false,
    oauth_configured: false,
    oauth_source: 'none',
    oauth_client_id_hint: '',
  };
  let patInput = '';
  let clientIdInput = '';
  let showOauthSetup = false;
  let deviceFlow: DeviceFlowStart | null = null;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let countdownTimer: ReturnType<typeof setInterval> | null = null;
  let flowRemainingSecs = 0;
  let currentIntervalSecs = 5;
  let codeCopied = false;
  let authBusy = false;
  let authError = '';
  let submitError = '';
  let submitBusy = false;

  $: installedCores = [
    ...$coresTreeStore.flatMap((n) => n.cores.map((c) => ({ id: c.id, label: `${c.shortname} (${c.id})` }))),
    ...$disabledList.map((d) => ({ id: d.id, label: `${d.shortname || d.id} (${d.id}, disabled)` })),
  ];

  onMount(async () => {
    try {
      const [auth, bcfg] = await Promise.all([
        githubAuthStatus().catch(() => null),
        buildsConfig().catch(() => null),
      ]);
      if (auth) ghAuth = auth;
      if (bcfg) {
        buildsDir = bcfg.dir ?? '';
        buildsCustom = bcfg.custom ?? [];
      }
    } catch {
      /* offline / unconfigured */
    }
  });

  function clearDeviceTimers() {
    if (pollTimer) clearTimeout(pollTimer);
    if (countdownTimer) clearInterval(countdownTimer);
    pollTimer = null;
    countdownTimer = null;
  }

  onDestroy(() => {
    clearDeviceTimers();
  });

  function parseJsonSafe(raw: string | null | undefined): Record<string, unknown> | null {
    if (!raw?.trim()) return null;
    try {
      return JSON.parse(raw) as Record<string, unknown>;
    } catch {
      return null;
    }
  }

  function jsonError(raw: string | null | undefined): string | null {
    if (!raw?.trim()) return null;
    try {
      JSON.parse(raw);
      return null;
    } catch (e) {
      return e instanceof Error ? e.message : 'Invalid JSON syntax';
    }
  }

  function fileOrigins(rel: string): OriginKey[] {
    const lower = rel.toLowerCase();
    const base = lower.split('/').pop() ?? lower;
    if (base === 'core.json') return ['analogue', 'library', 'pocketsync', 'pupdate', 'tau'];
    if (base === 'data.json') return ['analogue', 'library', 'pocketsync', 'pupdate'];
    if (base === 'video.json') return ['analogue', 'pocketsync', 'pupdate'];
    if (['interact.json', 'audio.json', 'input.json', 'variants.json'].includes(base) || base.endsWith('.rbf_r')) {
      return ['analogue'];
    }
    if (base === 'info.txt') return ['analogue', 'library', 'pocketsync'];
    if (base === 'icon.bin' || (lower.startsWith('platforms/') && lower.endsWith('.bin'))) {
      return ['analogue', 'library', 'tau'];
    }
    if (lower.startsWith('platforms/') && lower.endsWith('.json')) return ['analogue', 'library'];
    if (base === 'updaters.json') return ['library', 'pocketsync', 'pupdate', 'tau'];
    if (base === 'instance-packager.json') return ['pocketsync', 'pupdate'];
    if (lower.includes('/_alternatives/') || lower.startsWith('_alternatives/')) return ['pupdate'];
    if (base === 'tau-compat.json') return ['tau'];
    return ['analogue'];
  }

  function touchDoc(fn: (d: PackageDocument) => void) {
    packageEditorState.update((s) => {
      if (!s.doc) return s;
      fn(s.doc);
      return { ...s, doc: s.doc };
    });
  }

  function addAiTool() {
    const val = aiToolInput.trim();
    if (!val) return;
    touchDoc((d) => {
      if (!d.updaters.declare_ai.includes(val)) {
        d.updaters.declare_ai = [...d.updaters.declare_ai, val];
      }
    });
    aiToolInput = '';
  }

  function removeAiTool(idx: number) {
    touchDoc((d) => {
      d.updaters.declare_ai = d.updaters.declare_ai.filter((_, i) => i !== idx);
    });
  }

  function addPlugin(name?: string) {
    const val = (name ?? pluginInput).trim();
    if (!val) return;
    touchDoc((d) => {
      if (!d.updaters.plugins.includes(val)) {
        d.updaters.plugins = [...d.updaters.plugins, val];
      }
    });
    if (!name) pluginInput = '';
  }

  function removePlugin(idx: number) {
    touchDoc((d) => {
      d.updaters.plugins = d.updaters.plugins.filter((_, i) => i !== idx);
    });
  }

  function addPreviousCore() {
    touchDoc((d) => {
      d.updaters.previous = [
        ...d.updaters.previous,
        { author: '', shortname: '', platform_id: d.platform.id || '' },
      ];
    });
  }

  function removePreviousCore(idx: number) {
    touchDoc((d) => {
      d.updaters.previous = d.updaters.previous.filter((_, i) => i !== idx);
    });
  }

  function createStarterPackager() {
    touchDoc((d) => {
      const pid = d.platform.id.trim() || 'platform';
      const cid = `${d.author.trim() || 'author'}.${d.shortname.trim() || 'core'}`;
      d.instance_packager_json = JSON.stringify(
        {
          output: `Assets/${pid}/${cid}`,
          platform_id: pid,
          data_slots: [
            {
              id: 0,
              filename: '*.bin',
              sort: 'single',
              required: true,
              as_filename: true,
            },
          ],
        },
        null,
        2,
      );
    });
  }

  function removePackager() {
    touchDoc((d) => {
      d.instance_packager_json = null;
    });
  }

  function sourceLabel(src: TemplateSource): string {
    if (src.kind === 'card') return src.id;
    return src.path.split(/[/\\]/).pop() || src.path;
  }

  async function executeOpen(
    src: TemplateSource,
    nextSourceKind: 'zip' | 'folder' | 'card',
    nextSourcePath?: string,
    nextCardCoreId?: string,
  ) {
    busy = true;
    loadError = '';
    saveError = '';
    try {
      const opened = await pkgEditorOpen(src);
      const firstJson = JSON_FILES_META.find((m) => opened[m.key] !== null)?.key;
      const subRepo =
        opened.url || (opened.author && opened.shortname ? `${opened.author}/${opened.shortname}` : '');
      const subTitle = opened.shortname || opened.source_core_id;

      packageEditorState.update((s) => ({
        ...s,
        sourceKind: nextSourceKind,
        sourcePath: nextSourcePath !== undefined ? nextSourcePath : nextSourceKind === 'card' ? '' : s.sourcePath,
        cardCoreId: nextCardCoreId !== undefined ? nextCardCoreId : nextSourceKind === 'card' ? src.kind === 'card' ? src.id : '' : '',
        activeSource: src,
        doc: opened,
        baselineDoc: structuredClone(opened),
        baselineSnapshot: snapshotPackageDoc(opened),
        selectedFileKey: firstJson ?? 'files',
        saveResult: null,
        savedToBuilds: false,
        subRepo,
        subTitle,
        verifyResult: null,
        submitResult: null,
      }));
      schemeNote = '';
      await refreshFormatted();
    } catch (e) {
      loadError = errorMessage(e);
      showToast(loadError, 'error');
    } finally {
      busy = false;
    }
  }

  function requestOpen(
    src: TemplateSource,
    nextSourceKind: 'zip' | 'folder' | 'card',
    nextSourcePath?: string,
    nextCardCoreId?: string,
  ) {
    if ($packageEditorDirty) {
      pendingGuard = {
        kind: 'open',
        source: src,
        label: sourceLabel(src),
        nextSourceKind,
        nextSourcePath,
        nextCardCoreId,
      };
      return;
    }
    void executeOpen(src, nextSourceKind, nextSourcePath, nextCardCoreId);
  }

  async function pickSource(folder: boolean) {
    const r = await pick(
      folder
        ? { directory: true, title: 'Choose unpacked core folder' }
        : { multiple: false, title: 'Choose core package zip', filters: [{ name: 'Core zip', extensions: ['zip'] }] },
    );
    if (typeof r === 'string') {
      const kind = folder ? 'folder' : 'zip';
      requestOpen({ kind, path: r }, kind, r, '');
    }
  }

  function onCardCoreSelectChange(e: Event) {
    const target = e.currentTarget as HTMLSelectElement;
    const chosen = target.value;
    if (!chosen || !card) {
      target.value = $packageEditorState.cardCoreId;
      return;
    }
    if (chosen === $packageEditorState.cardCoreId) return;
    if ($packageEditorDirty) {
      // Snap the visual <select> back until user confirms in the guard modal.
      target.value = $packageEditorState.cardCoreId;
    }
    requestOpen({ kind: 'card', card, id: chosen }, 'card', '', chosen);
  }

  function loadManualPath() {
    const trimmed = $packageEditorState.sourcePath.trim();
    if (!trimmed) return;
    const kind = trimmed.toLowerCase().endsWith('.zip') ? 'zip' : 'folder';
    requestOpen({ kind, path: trimmed }, kind, trimmed, '');
  }

  function performRevert() {
    packageEditorState.update((s) => {
      if (!s.baselineDoc) return s;
      return {
        ...s,
        doc: structuredClone(s.baselineDoc),
        saveResult: null,
        savedToBuilds: false,
      };
    });
    saveError = '';
    showToast('Reverted unsaved changes.', 'info');
  }

  function requestRevert() {
    if (!$packageEditorState.baselineDoc) return;
    if ($packageEditorDirty) {
      pendingGuard = { kind: 'revert' };
      return;
    }
    performRevert();
  }

  function closeGuard() {
    pendingGuard = null;
  }

  async function confirmDiscard() {
    const guard = pendingGuard;
    pendingGuard = null;
    if (!guard) return;
    if (guard.kind === 'revert') {
      performRevert();
    } else {
      await executeOpen(guard.source, guard.nextSourceKind, guard.nextSourcePath, guard.nextCardCoreId);
    }
  }

  async function saveAndProceed() {
    const guard = pendingGuard;
    if (!guard || guard.kind !== 'open') return;
    const ok = await savePackage();
    if (!ok) return;
    pendingGuard = null;
    await executeOpen(guard.source, guard.nextSourceKind, guard.nextSourcePath, guard.nextCardCoreId);
  }

  async function pickIcon() {
    if (!$packageEditorState.doc) return;
    const r = await pick({
      multiple: false,
      title: 'Choose icon PNG or JPEG',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (typeof r !== 'string') return;
    touchDoc((d) => {
      d.new_icon_path = r;
    });
    await updateIconPreview();
  }

  async function updateIconPreview() {
    const d = $packageEditorState.doc;
    if (!d || !d.new_icon_path) return;
    try {
      const p = await pkgEditorPreviewIcon(d.new_icon_path, d.new_icon_fit);
      touchDoc((cur) => {
        cur.icon_preview_data_url = p.preview_data_url;
      });
    } catch (e) {
      saveError = errorMessage(e);
      showToast(saveError, 'error');
    }
  }

  async function pickBanner() {
    if (!$packageEditorState.doc) return;
    const r = await pick({
      multiple: false,
      title: 'Choose platform banner PNG or JPEG (521×165)',
      filters: [{ name: 'Images', extensions: ['png', 'jpg', 'jpeg'] }],
    });
    if (typeof r !== 'string') return;
    touchDoc((d) => {
      d.new_banner_path = r;
    });
    await updateBannerPreview();
  }

  async function updateBannerPreview() {
    const d = $packageEditorState.doc;
    if (!d || !d.new_banner_path) return;
    try {
      const p = await pkgEditorPreviewBanner(d.new_banner_path, d.new_banner_fit);
      touchDoc((cur) => {
        cur.banner_preview_data_url = p.preview_data_url;
      });
    } catch (e) {
      saveError = errorMessage(e);
      showToast(saveError, 'error');
    }
  }

  function addBitstream() {
    touchDoc((d) => {
      const nextId = d.cores.length ? Math.max(...d.cores.map((c) => c.id)) + 1 : 0;
      d.cores = [...d.cores, { name: `slot_${nextId}`, id: nextId, filename: 'bitstream.rbf_r' }];
    });
  }

  function removeBitstream(index: number) {
    touchDoc((d) => {
      d.cores = d.cores.filter((_, i) => i !== index);
    });
  }

  async function pickRawRbf() {
    if (!$packageEditorState.doc) return;
    const r = await pick({
      multiple: false,
      title: 'Choose raw .rbf bitstream from Quartus output_files',
      filters: [{ name: 'Quartus Bitstream', extensions: ['rbf', 'sof', 'rbf_r'] }],
    });
    if (typeof r === 'string') {
      touchDoc((d) => {
        d.new_rbf_path = r;
      });
    }
  }

  function addExtraFile() {
    touchDoc((d) => {
      d.extra_files = [...d.extra_files, { src: '', dest: 'Cores/{id}/' }];
    });
  }

  async function pickExtraFile(index: number) {
    if (!$packageEditorState.doc) return;
    const r = await pick({ multiple: false, title: 'Choose file to include in package' });
    if (typeof r === 'string') {
      touchDoc((d) => {
        if (d.extra_files[index]) {
          d.extra_files[index].src = r;
          d.extra_files = [...d.extra_files];
        }
      });
    }
  }

  function removeExtraFile(index: number) {
    touchDoc((d) => {
      d.extra_files = d.extra_files.filter((_, i) => i !== index);
    });
  }

  async function stepNext(field: SchemeField) {
    const d = $packageEditorState.doc;
    if (!d) return;
    schemeNote = '';
    try {
      const current = field === 'version' ? d.version : d.shortname;
      const res = await builderNextName(field, current);
      if (!res) {
        schemeNote = `No naming scheme matches “${current}”. Configure schemes on the Builds page.`;
        return;
      }
      touchDoc((cur) => {
        if (field === 'version') cur.version = res.next;
        else cur.shortname = res.next;
      });
      schemeNote = `Stepped via “${res.scheme}” → ${res.next}`;
    } catch (e) {
      schemeNote = errorMessage(e);
    }
  }

  function formatSelectedJson(key: JsonFileKey) {
    const d = $packageEditorState.doc;
    if (!d) return;
    const raw = d[key];
    if (!raw?.trim()) return;
    try {
      const formattedJson = JSON.stringify(JSON.parse(raw), null, 2);
      touchDoc((cur) => {
        cur[key] = formattedJson;
      });
    } catch {
      /* inline error message already shown */
    }
  }

  async function validateBeforeExport(): Promise<boolean> {
    const d = $packageEditorState.doc;
    if (!d) return false;
    if (!d.author.trim() || !d.shortname.trim() || !d.version.trim() || (d.date_release.trim() && !/^\d{4}-\d{2}-\d{2}$/.test(d.date_release.trim()))) {
      packageEditorState.update((s) => ({ ...s, tab: 'metadata' }));
      await tick();
      if (formEl) {
        formEl.checkValidity();
        formEl.querySelector<HTMLElement>(':invalid')?.focus();
      }
      const msg = 'Fix required fields in Metadata & Platform before exporting.';
      saveError = msg;
      showToast(msg, 'error');
      return false;
    }
    if (formEl && !formEl.checkValidity()) {
      formEl.querySelector<HTMLElement>(':invalid')?.focus();
      const msg = 'Fix validation errors before exporting.';
      saveError = msg;
      showToast(msg, 'error');
      return false;
    }
    return true;
  }

  async function savePackage(): Promise<boolean> {
    const s = $packageEditorState;
    if (!s.doc || !s.activeSource) return false;
    if (!(await validateBeforeExport())) return false;
    const defaultName = `${s.doc.author.trim() || 'author'}.${s.doc.shortname.trim() || 'core'}_${s.doc.version.trim() || '1.0.0'}.zip`;
    const out = await saveAs({
      title: 'Save edited Analogue Pocket package zip',
      defaultPath: defaultName,
      filters: [{ name: 'Core zip', extensions: ['zip'] }],
    });
    if (!out) return false;

    busy = true;
    saveError = '';
    try {
      const d = s.doc;
      d.platform_ids = d.platform.id.trim()
        ? [d.platform.id.trim(), ...d.platform_ids.filter((x) => x !== d.platform.id.trim())]
        : d.platform_ids;
      const result = await pkgEditorSaveZip(s.activeSource, d, out);
      packageEditorState.update((cur) => ({
        ...cur,
        doc: d,
        saveResult: result,
        savedToBuilds: false,
        baselineDoc: structuredClone(d),
        baselineSnapshot: snapshotPackageDoc(d),
      }));
      showToast(`Saved ${result.core_id} (${size(result.bytes)})`, 'success');
      return true;
    } catch (e) {
      saveError = errorMessage(e);
      showToast(saveError, 'error');
      return false;
    } finally {
      busy = false;
    }
  }

  async function chooseBuildsFolder(): Promise<string | null> {
    const r = await pick({ directory: true, title: 'Choose your Builds folder' });
    if (typeof r !== 'string') return null;
    try {
      const cfg = await setBuildsConfig(r, buildsCustom);
      buildsDir = cfg.dir ?? r;
      buildsCustom = cfg.custom ?? buildsCustom;
      showToast(`Builds folder set to ${buildsDir}`, 'info');
      return buildsDir;
    } catch (e) {
      saveError = errorMessage(e);
      showToast(saveError, 'error');
      return null;
    }
  }

  async function saveToBuildsFolder() {
    const s = $packageEditorState;
    if (!s.doc || !s.activeSource) return;
    if (!(await validateBeforeExport())) return;

    let targetDir = buildsDir;
    if (!targetDir) {
      const picked = await chooseBuildsFolder();
      if (!picked) return;
      targetDir = picked;
    }

    busy = true;
    saveError = '';
    try {
      const d = s.doc;
      d.platform_ids = d.platform.id.trim()
        ? [d.platform.id.trim(), ...d.platform_ids.filter((x) => x !== d.platform.id.trim())]
        : d.platform_ids;
      const result = await pkgEditorSaveToBuilds(s.activeSource, d, targetDir);
      packageEditorState.update((cur) => ({
        ...cur,
        doc: d,
        saveResult: result,
        savedToBuilds: true,
        baselineDoc: structuredClone(d),
        baselineSnapshot: snapshotPackageDoc(d),
      }));
      showToast(`Exported ${result.core_id} to Builds folder`, 'success');
    } catch (e) {
      saveError = errorMessage(e);
      showToast(saveError, 'error');
    } finally {
      busy = false;
    }
  }

  function onWindowKeydown(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's' && $packageEditorState.doc && !busy && !pendingGuard) {
      e.preventDefault();
      void savePackage();
    }
  }

  async function refreshFormatted() {
    const s = $packageEditorState;
    if (!s.subRepo.trim()) {
      packageEditorState.update((cur) => ({ ...cur, formatted: null }));
      return;
    }
    try {
      const formatted = await openfpgaPrefilledUrl({
        repository: s.subRepo.trim(),
        title: s.subTitle.trim(),
        asset_filter: s.subFilter.trim() || null,
        content_path: s.subContentPath.trim() || null,
      });
      packageEditorState.update((cur) => ({ ...cur, formatted }));
    } catch {
      packageEditorState.update((cur) => ({ ...cur, formatted: null }));
    }
  }

  async function connectPat() {
    if (!patInput.trim()) return;
    authBusy = true;
    authError = '';
    try {
      ghAuth = await githubConnectPat(patInput.trim());
      patInput = '';
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  async function disconnectGh() {
    authBusy = true;
    authError = '';
    try {
      ghAuth = await githubDisconnect();
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  function cancelDeviceFlow() {
    clearDeviceTimers();
    deviceFlow = null;
    flowRemainingSecs = 0;
  }

  function scheduleNextPoll(waitSecs: number) {
    if (!deviceFlow) return;
    if (pollTimer) clearTimeout(pollTimer);
    pollTimer = setTimeout(async () => {
      if (!deviceFlow) return;
      try {
        const res = await githubDevicePoll(
          deviceFlow.device_code,
          currentIntervalSecs,
          deviceFlow.client_id_used || clientIdInput.trim() || null,
        );
        if (res.status === 'authorized' && res.auth) {
          ghAuth = res.auth;
          cancelDeviceFlow();
          return;
        }
        currentIntervalSecs = Math.max(1, res.interval || currentIntervalSecs);
        scheduleNextPoll(currentIntervalSecs);
      } catch (e) {
        authError = errorMessage(e);
        cancelDeviceFlow();
      }
    }, Math.max(500, waitSecs * 1000));
  }

  async function beginOauthFlow(explicitClientId?: string | null) {
    if (!explicitClientId && !clientIdInput.trim() && !ghAuth.oauth_configured) {
      showOauthSetup = true;
      return;
    }
    authBusy = true;
    authError = '';
    try {
      const started = await githubDeviceStart(explicitClientId ?? (clientIdInput.trim() || null));
      deviceFlow = started;
      showOauthSetup = false;
      currentIntervalSecs = Math.max(1, started.interval || 5);
      flowRemainingSecs = started.expires_in || 900;
      await openExternalUrl(started.verification_uri).catch(() => {});
      clearDeviceTimers();
      countdownTimer = setInterval(() => {
        if (flowRemainingSecs > 0) {
          flowRemainingSecs -= 1;
        } else {
          authError = 'Device code expired before GitHub authorization completed.';
          cancelDeviceFlow();
        }
      }, 1000);
      scheduleNextPoll(currentIntervalSecs);
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  async function saveClientIdAndStart() {
    if (!clientIdInput.trim()) return;
    authBusy = true;
    authError = '';
    try {
      ghAuth = await githubSaveOauthClientId(clientIdInput.trim());
      await beginOauthFlow(clientIdInput.trim());
    } catch (e) {
      authError = errorMessage(e);
    } finally {
      authBusy = false;
    }
  }

  async function copyUserCode() {
    if (!deviceFlow) return;
    await navigator.clipboard?.writeText(deviceFlow.user_code).catch(() => {});
    codeCopied = true;
    setTimeout(() => {
      codeCopied = false;
    }, 2000);
  }

  function formatCountdown(secs: number): string {
    const m = Math.floor(secs / 60);
    const s = secs % 60;
    return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  }

  const LIB_MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

  function formatLibDate(raw: string): string {
    const trimmed = raw.trim();
    if (!trimmed) return '';
    const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(trimmed);
    if (!m) return trimmed;
    const year = Number(m[1]);
    const month = Number(m[2]);
    const day = Number(m[3]);
    if (month < 1 || month > 12 || day < 1 || day > 31) return trimmed;
    const TemporalApi = (
      globalThis as {
        Temporal?: {
          PlainDate?: { from: (s: string) => { toLocaleString: (loc: string, opts: Intl.DateTimeFormatOptions) => string } };
        };
      }
    ).Temporal;
    if (TemporalApi?.PlainDate) {
      try {
        return TemporalApi.PlainDate.from(trimmed).toLocaleString('en-US', {
          month: 'short',
          day: 'numeric',
          year: 'numeric',
        });
      } catch {
        /* fallback below */
      }
    }
    return `${LIB_MONTHS[month - 1]} ${day}, ${year}`;
  }

  async function verifyRepo() {
    const s = $packageEditorState;
    submitBusy = true;
    submitError = '';
    packageEditorState.update((cur) => ({ ...cur, verifyResult: null }));
    try {
      const verifyResult = await githubVerifySubmissionRepo(
        s.subRepo.trim(),
        s.subFilter.trim() || null,
        s.subContentPath.trim() || null,
      );
      packageEditorState.update((cur) => ({ ...cur, verifyResult }));
    } catch (e) {
      submitError = errorMessage(e);
    } finally {
      submitBusy = false;
    }
  }

  async function submitDirect() {
    const s = $packageEditorState;
    submitBusy = true;
    submitError = '';
    packageEditorState.update((cur) => ({ ...cur, submitResult: null }));
    try {
      const submitResult = await githubSubmitOpenfpgaCore({
        repository: s.subRepo.trim(),
        title: s.subTitle.trim(),
        asset_filter: s.subFilter.trim() || null,
        content_path: s.subContentPath.trim() || null,
      });
      packageEditorState.update((cur) => ({ ...cur, submitResult }));
      showToast(`Submitted issue #${submitResult.issue_number} to openFPGA Library.`, 'success');
    } catch (e) {
      submitError = errorMessage(e);
      showToast(submitError, 'error');
    } finally {
      submitBusy = false;
    }
  }

  async function launchBrowserForm() {
    await refreshFormatted();
    const url = $packageEditorState.formatted?.browser_url;
    if (url) {
      await openExternalUrl(url).catch((e) => {
        submitError = errorMessage(e);
      });
    }
  }

  $: doc = $packageEditorState.doc;
  $: previewCoreId = doc ? `${doc.author.trim() || 'author'}.${doc.shortname.trim() || 'core'}` : '';
  $: defaultZipName = doc
    ? `${doc.author.trim() || 'author'}.${doc.shortname.trim() || 'core'}_${doc.version.trim() || '1.0.0'}.zip`
    : '';
  $: descLen = doc?.description.length ?? 0;
  $: infoLines = doc?.info_txt ? doc.info_txt.split(/\r?\n/).length : 0;
  $: urlMissingScheme = Boolean(doc?.url.trim() && !/^https?:\/\//i.test(doc.url.trim()));
  $: isDirty = $packageEditorDirty;
  $: liveEcosystem = (() => {
    if (!doc) return null;
    const dataObj = parseJsonSafe(doc.data_json) as { data?: { data_slots?: Array<Record<string, unknown>> } } | null;
    const slots = Array.isArray(dataObj?.data?.data_slots) ? dataObj.data.data_slots : [];
    const videoObj = parseJsonSafe(doc.video_json) as { video?: { display_modes?: unknown[] } } | null;
    const baseName = (v: unknown) =>
      typeof v === 'string' ? (v.trim().split(/[/\\]/).pop() ?? '').toLowerCase() : '';
    return {
      has_updaters_json: Boolean(
        doc.updaters.license_filename.trim() ||
          doc.updaters.plugins.some((s) => s.trim()) ||
          doc.updaters.declare_ai.some((s) => s.trim()) ||
          doc.updaters.previous.some((p) => p.author.trim() || p.shortname.trim() || p.platform_id.trim()) ||
          doc.ecosystem.has_updaters_json,
      ),
      has_instance_packager: Boolean(doc.instance_packager_json?.trim()),
      has_data_slot_md5: slots.some((s) => typeof s?.md5 === 'string' && s.md5.trim().length > 0),
      has_alternate_filenames: slots.some((s) => Array.isArray(s?.alternate_filenames) && s.alternate_filenames.length > 0),
      has_jotego_analogizer: slots.some((s) => baseName(s?.filename) === 'crtcfg.bin'),
      has_standard_analogizer: slots.some((s) => baseName(s?.filename) === 'analogizer.bin'),
      has_display_modes: Array.isArray(videoObj?.video?.display_modes) && videoObj.video.display_modes.length > 0,
      has_alternatives_folder: doc.ecosystem.has_alternatives_folder,
      has_tau_compat: doc.ecosystem.has_tau_compat,
    };
  })();
  $: activePlugins = doc ? doc.updaters.plugins.map((s) => s.trim()).filter(Boolean) : [];
  $: activeAiTools = doc ? doc.updaters.declare_ai.map((s) => s.trim()).filter(Boolean) : [];
  $: activePrevious = doc
    ? doc.updaters.previous.filter((p) => p.author.trim() || p.shortname.trim())
    : [];
</script>

<svelte:window on:keydown={onWindowKeydown} />

<section class="page pe" aria-labelledby="pe-title">
  <header>
    <div>
      <p class="eyebrow">PACKAGE STUDIO &amp; OPENFPGA LIBRARY</p>
      <h1 id="pe-title">Package Editor</h1>
      <p class="lede">
        Open any Pocket core package, edit manifest fields, hardware capabilities, artwork, and
        ecosystem metadata alongside a live openFPGA Library card preview.
      </p>
    </div>
  </header>

  <div class="pe-source-bar">
    <div class="pe-src-tabs">
      <Button variant={$packageEditorState.sourceKind === 'zip' ? 'primary' : 'ghost'} size="sm" on:click={() => pickSource(false)}>
        Open .zip…
      </Button>
      <Button variant={$packageEditorState.sourceKind === 'folder' ? 'primary' : 'ghost'} size="sm" on:click={() => pickSource(true)}>
        Open folder…
      </Button>
      {#if installedCores.length}
        <select
          aria-label="Open core from SD card"
          value={$packageEditorState.cardCoreId}
          on:change={onCardCoreSelectChange}
        >
          <option value="">Open from card…</option>
          {#each installedCores as c}<option value={c.id}>{c.label}</option>{/each}
        </select>
      {/if}
    </div>
    <div class="pe-src-input">
      <input
        bind:value={$packageEditorState.sourcePath}
        autocorrect="off"
        autocapitalize="none"
        spellcheck={false}
        placeholder="/path/to/core-package.zip or unpacked folder"
        on:keydown={(e) => e.key === 'Enter' && loadManualPath()}
      />
      <Button variant="ghost" size="sm" disabled={busy} on:click={loadManualPath}>Load</Button>
    </div>
  </div>

  {#if loadError}<p class="pe-err" role="alert">{loadError}</p>{/if}

  {#if !$packageEditorState.doc}
    <EmptyState
      icon="package"
      title="Open a core package to edit"
      description="Load a .zip archive, an unpacked core folder, or an installed core from the open SD card to edit every detail, preview its openFPGA Library card, and export or submit it to GitHub."
    />
  {:else}
    <div class="pe-tabbar">
      <Tabs
        className="pe-tabs-grow"
        items={TABS}
        value={$packageEditorState.tab}
        ariaLabel="Package editor sections"
        onChange={(id) => packageEditorState.update((s) => ({ ...s, tab: id as PackageEditorTab }))}
      />
      <div class="pe-tabbar-acts">
        {#if isDirty}
          <Badge tone="warn">Unsaved</Badge>
          <Button variant="ghost" size="sm" disabled={busy} on:click={requestRevert}>Revert</Button>
        {/if}
        <Button variant="primary" size="sm" disabled={busy} on:click={savePackage}>
          {busy ? 'Saving…' : 'Save .zip…'}
        </Button>
      </div>
    </div>

    {#if saveError}<p class="pe-err pe-top-status" role="alert">{saveError}</p>{/if}

    <div class="pe-workspace">
      <form class="pe-editor" bind:this={formEl} novalidate use:formA11y on:submit|preventDefault={savePackage}>
        {#if $packageEditorState.tab === 'metadata'}
          <div class="pe-panel">
            <fieldset class="pe-section">
              <div class="pe-sec-head">
                <legend>Core Metadata <code>core.json</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone} title={ORIGINS.analogue.title}>{ORIGINS.analogue.label}</Badge>
                  <Badge tone={ORIGINS.library.tone} title={ORIGINS.library.title}>{ORIGINS.library.label}</Badge>
                </div>
              </div>

              <div class="pe-cols-2">
                <div class="pe-field">
                  <label for="pe-author">Author <span class="req" aria-hidden="true">*</span></label>
                  <input
                    id="pe-author"
                    name="author"
                    required
                    maxlength={31}
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    aria-describedby="pe-author-hint"
                    data-error="pe-author-err"
                    bind:value={$packageEditorState.doc.author}
                  />
                  <span id="pe-author-hint" class="field-hint">GitHub handle · max 31 characters</span>
                  <span id="pe-author-err" class="field-error">Error: Author is required.</span>
                </div>

                <div class="pe-field">
                  <label for="pe-shortname">Shortname <span class="req" aria-hidden="true">*</span></label>
                  <div class="pe-inline-step">
                    <input
                      id="pe-shortname"
                      name="shortname"
                      required
                      maxlength={31}
                      autocorrect="off"
                      autocapitalize="none"
                      spellcheck={false}
                      aria-describedby="pe-shortname-hint"
                      data-error="pe-shortname-err"
                      bind:value={$packageEditorState.doc.shortname}
                    />
                    <Button variant="ghost" size="sm" on:click={() => stepNext('shortname')} title="Step to next shortname in naming series">
                      Next
                    </Button>
                  </div>
                  <span id="pe-shortname-hint" class="field-hint">Folder ID becomes <code>{previewCoreId}</code> · max 31</span>
                  <span id="pe-shortname-err" class="field-error">Error: Shortname is required.</span>
                </div>

                <div class="pe-field">
                  <label for="pe-version">Version <span class="req" aria-hidden="true">*</span></label>
                  <div class="pe-inline-step">
                    <input
                      id="pe-version"
                      name="version"
                      required
                      maxlength={31}
                      placeholder="1.0.0"
                      autocorrect="off"
                      autocapitalize="none"
                      spellcheck={false}
                      aria-describedby="pe-version-hint"
                      data-error="pe-version-err"
                      bind:value={$packageEditorState.doc.version}
                    />
                    <Button variant="ghost" size="sm" on:click={() => stepNext('version')} title="Increment version using naming series">
                      Next
                    </Button>
                  </div>
                  <span id="pe-version-hint" class="field-hint">SemVer recommended (e.g. 1.0.0)</span>
                  <span id="pe-version-err" class="field-error">Error: Version is required.</span>
                </div>

                <div class="pe-field">
                  <label for="pe-date">Release Date</label>
                  <input
                    id="pe-date"
                    name="date_release"
                    pattern={'\\d{4}-\\d{2}-\\d{2}'}
                    placeholder="2026-12-01"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    aria-describedby="pe-date-hint"
                    data-error="pe-date-err"
                    bind:value={$packageEditorState.doc.date_release}
                  />
                  <span id="pe-date-hint" class="field-hint">YYYY-MM-DD · required by openFPGA Library</span>
                  <span id="pe-date-err" class="field-error">Error: Use YYYY-MM-DD format (for example 2026-12-01).</span>
                </div>
              </div>

              <div class="pe-field">
                <div class="pe-label-row">
                  <label for="pe-description">Description</label>
                  <span class="pe-counter" class:warn={descLen > 63}>
                    {descLen} / 63 recommended · 255 max
                  </span>
                </div>
                <input
                  id="pe-description"
                  name="description"
                  maxlength={255}
                  aria-describedby="pe-desc-hint"
                  bind:value={$packageEditorState.doc.description}
                />
                <span id="pe-desc-hint" class="field-hint" class:warn={descLen > 63}>
                  {descLen > 63
                    ? 'Exceeds the 63-character Analogue recommended limit; some firmware may truncate it.'
                    : 'Shown in the Pocket menu and openFPGA Library.'}
                </span>
              </div>

              <div class="pe-field">
                <label for="pe-url">Source URL</label>
                <input
                  id="pe-url"
                  name="url"
                  type="text"
                  placeholder="https://github.com/owner/repo"
                  autocorrect="off"
                  autocapitalize="none"
                  spellcheck={false}
                  aria-describedby="pe-url-hint"
                  bind:value={$packageEditorState.doc.url}
                  on:input={() => {
                    packageEditorState.update((s) => ({
                      ...s,
                      subRepo: s.doc?.url ?? s.subRepo,
                    }));
                    void refreshFormatted();
                  }}
                />
                <span id="pe-url-hint" class="field-hint" class:warn={urlMissingScheme}>
                  {urlMissingScheme
                    ? 'Include https:// if submitting to openFPGA Library.'
                    : 'Public GitHub repository URL required by openFPGA Library'}
                </span>
              </div>
              {#if schemeNote}<p class="field-hint" role="status">{schemeNote}</p>{/if}
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-sec-head">
                <legend>Platform <code>Platforms/{$packageEditorState.doc.platform.id || '…'}.json</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                </div>
              </div>

              <div class="pe-cols-2">
                <div class="pe-field">
                  <label for="pe-pid">Platform ID</label>
                  <input
                    id="pe-pid"
                    name="platform_id"
                    placeholder="gba"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    bind:value={$packageEditorState.doc.platform.id}
                  />
                </div>
                <div class="pe-field">
                  <label for="pe-pname">Platform Name</label>
                  <input id="pe-pname" name="platform_name" placeholder="Game Boy Advance" bind:value={$packageEditorState.doc.platform.name} />
                </div>
                <div class="pe-field">
                  <label for="pe-pcat">Category</label>
                  <input id="pe-pcat" name="platform_category" placeholder="Handheld" bind:value={$packageEditorState.doc.platform.category} />
                </div>
                <div class="pe-field">
                  <label for="pe-pmaker">Manufacturer</label>
                  <input id="pe-pmaker" name="platform_manufacturer" placeholder="Nintendo" bind:value={$packageEditorState.doc.platform.manufacturer} />
                </div>
                <div class="pe-field">
                  <label for="pe-pyear">Release Year</label>
                  <input
                    id="pe-pyear"
                    name="platform_year"
                    type="number"
                    inputmode="numeric"
                    min="1970"
                    max="2100"
                    placeholder="2001"
                    bind:value={$packageEditorState.doc.platform.year}
                  />
                </div>
              </div>
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-sec-head">
                <legend>Core Notes <code>info.txt</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                  <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                </div>
              </div>

              <div class="pe-field">
                <div class="pe-label-row">
                  <label for="pe-info-txt">Notes shown on Pocket &amp; Library</label>
                  <span class="pe-counter" class:warn={infoLines > 32}>
                    {infoLines} / 32 Pocket lines
                  </span>
                </div>
                <textarea
                  id="pe-info-txt"
                  name="info_txt"
                  rows="5"
                  aria-describedby="pe-info-hint"
                  bind:value={$packageEditorState.doc.info_txt}
                ></textarea>
                <span id="pe-info-hint" class="field-hint" class:warn={infoLines > 32}>
                  {infoLines > 32
                    ? 'Analogue Pocket only displays the first 32 lines of info.txt.'
                    : 'Plain ASCII text. Start lines with "* " for bullet points.'}
                </span>
              </div>
            </fieldset>
          </div>
        {:else if $packageEditorState.tab === 'hardware'}
          <div class="pe-panel">
            <fieldset class="pe-section first">
              <div class="pe-sec-head">
                <legend>Framework Capabilities <code>core.json → framework</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                </div>
              </div>

              <div class="pe-cols-2">
                <div class="pe-field">
                  <label for="pe-target-prod">Target Product</label>
                  <input id="pe-target-prod" bind:value={$packageEditorState.doc.framework.target_product} />
                </div>
                <div class="pe-field">
                  <label for="pe-fw-req">Minimum Pocket Firmware</label>
                  <input
                    id="pe-fw-req"
                    placeholder="1.1"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    bind:value={$packageEditorState.doc.framework.version_required}
                  />
                </div>
                <div class="pe-field">
                  <label for="pe-cart-adapter">Cartridge Adapter</label>
                  <input
                    id="pe-cart-adapter"
                    type="number"
                    inputmode="numeric"
                    aria-describedby="pe-cart-hint"
                    bind:value={$packageEditorState.doc.framework.cartridge_adapter}
                  />
                  <span id="pe-cart-hint" class="field-hint">-1 means no cartridge adapter required</span>
                </div>
              </div>

              <div class="pe-checks">
                <label><input type="checkbox" bind:checked={$packageEditorState.doc.framework.dock_supported} /> Analogue Dock supported</label>
                <label><input type="checkbox" bind:checked={$packageEditorState.doc.framework.dock_analog_output} /> Dock analog video output (DAC)</label>
                <label><input type="checkbox" bind:checked={$packageEditorState.doc.framework.link_port} /> Pocket Link Port / multiplayer</label>
                <label><input type="checkbox" bind:checked={$packageEditorState.doc.framework.sleep_supported} /> Sleep &amp; Wake supported</label>
              </div>
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-subhead">
                <div class="pe-origins">
                  <legend>Bitstreams <code>core.json → cores[]</code></legend>
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                </div>
                <Button variant="ghost" size="xs" on:click={addBitstream}>Add slot</Button>
              </div>
              <ul class="pe-bs-list">
                {#each $packageEditorState.doc.cores as c, i}
                  <li>
                    <input aria-label="Bitstream id" type="number" inputmode="numeric" style="width:76px" bind:value={c.id} />
                    <input aria-label="Bitstream name" placeholder="default" autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={c.name} />
                    <input aria-label="Bitstream filename" placeholder="bitstream.rbf_r" autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={c.filename} />
                    <Button variant="ghost" size="xs" on:click={() => removeBitstream(i)}>Remove</Button>
                  </li>
                {/each}
              </ul>
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-sec-head">
                <legend>Build From Raw Quartus <code>.rbf</code></legend>
                <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
              </div>
              <div class="pe-field">
                <label for="pe-raw-rbf">Raw Quartus bitstream replacement</label>
                <div class="pe-gh-row">
                  <input
                    id="pe-raw-rbf"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    placeholder="/path/to/output_files/core.rbf (leave empty to keep existing .rbf_r)"
                    bind:value={$packageEditorState.doc.new_rbf_path}
                  />
                  <Button variant="ghost" size="sm" on:click={pickRawRbf}>Choose .rbf…</Button>
                  {#if $packageEditorState.doc.new_rbf_path}
                    <Button variant="ghost" size="sm" on:click={() => touchDoc((d) => (d.new_rbf_path = null))}>Clear</Button>
                  {/if}
                </div>
                <span class="field-hint">
                  Bits in every byte are reversed once to produce <code>.rbf_r</code> on export. Already-converted bitstreams and known build hashes are automatically rejected.
                </span>
              </div>
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-subhead">
                <legend>Extra Package Files</legend>
                <Button variant="ghost" size="xs" on:click={addExtraFile}>Add file</Button>
              </div>
              <p class="field-hint">
                Inject firmware ROMs or companion data into <code>Cores/{'{id}'}/</code>, <code>Assets/</code>, or <code>Platforms/</code>.
              </p>
              {#if $packageEditorState.doc.extra_files.length}
                <div class="pe-extra-list">
                  {#each $packageEditorState.doc.extra_files as extra, i}
                    <div class="pe-extra-row" role="group" aria-label={`Extra file ${i + 1}`}>
                      <input
                        autocorrect="off"
                        autocapitalize="none"
                        spellcheck={false}
                        placeholder="/path/to/source/file"
                        aria-label={`Source path for extra file ${i + 1}`}
                        bind:value={extra.src}
                      />
                      <Button variant="ghost" size="xs" on:click={() => pickExtraFile(i)}>Browse…</Button>
                      <input
                        autocorrect="off"
                        autocapitalize="none"
                        spellcheck={false}
                        placeholder={`Cores/{id}/firmware.bin`}
                        aria-label={`Package destination for extra file ${i + 1}`}
                        bind:value={extra.dest}
                      />
                      <Button variant="ghost" size="xs" on:click={() => removeExtraFile(i)}>Remove</Button>
                    </div>
                  {/each}
                </div>
              {/if}
            </fieldset>
          </div>
        {:else if $packageEditorState.tab === 'artwork'}
          <div class="pe-panel">
            <fieldset class="pe-section first">
              <div class="pe-sec-head">
                <legend>Core Icon <code>Cores/{previewCoreId}/icon.bin</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                  <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                </div>
              </div>
              <div class="pe-art-row">
                <div class="pe-art-thumb" class:empty={!$packageEditorState.doc.icon_preview_data_url}>
                  {#if $packageEditorState.doc.icon_preview_data_url}
                    <img src={$packageEditorState.doc.icon_preview_data_url} alt="Pocket 36×36 core icon" />
                  {:else}
                    <span>36×36</span>
                  {/if}
                </div>
                <div class="pe-art-ctrl">
                  <p class="field-hint">36 × 36 monochrome 16bpp bitmap displayed in the core list.</p>
                  <div class="pe-art-btns">
                    <Button variant="ghost" size="sm" on:click={pickIcon}>Choose PNG/JPEG…</Button>
                    <select aria-label="Icon fit mode" bind:value={$packageEditorState.doc.new_icon_fit} on:change={updateIconPreview}>
                      {#each FITS as f}<option value={f.id}>{f.label}</option>{/each}
                    </select>
                  </div>
                  {#if $packageEditorState.doc.new_icon_path}<small class="field-hint">Queued: <code>{$packageEditorState.doc.new_icon_path}</code></small>{/if}
                </div>
              </div>
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-sec-head">
                <legend>Platform Banner <code>Platforms/_images/{$packageEditorState.doc.platform.id || 'platform'}.bin</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                  <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                </div>
              </div>
              <div class="pe-art-col">
                <div class="pe-banner-box" class:empty={!$packageEditorState.doc.banner_preview_data_url}>
                  {#if $packageEditorState.doc.banner_preview_data_url}
                    <img src={$packageEditorState.doc.banner_preview_data_url} alt="Platform monochrome banner" />
                  {:else}
                    <span>No 521×165 platform banner</span>
                  {/if}
                </div>
                <div class="pe-art-btns">
                  <Button variant="ghost" size="sm" on:click={pickBanner}>Choose Banner PNG/JPEG…</Button>
                  <select aria-label="Banner fit mode" bind:value={$packageEditorState.doc.new_banner_fit} on:change={updateBannerPreview}>
                    {#each FITS as f}<option value={f.id}>{f.label}</option>{/each}
                  </select>
                </div>
                {#if $packageEditorState.doc.new_banner_path}<small class="field-hint">Queued: <code>{$packageEditorState.doc.new_banner_path}</code></small>{/if}
              </div>
            </fieldset>
          </div>
        {:else if $packageEditorState.tab === 'ecosystem'}
          <div class="pe-panel">
            <fieldset class="pe-section first">
              <div class="pe-sec-head">
                <legend>Updater Metadata <code>Cores/{previewCoreId}/updaters.json</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                  <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                  <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                </div>
              </div>
              <p class="field-hint">
                Optional companion file ignored by Analogue OS. Written only when one or more fields below are filled.
              </p>

              <div class="pe-field">
                <div class="pe-label-row">
                  <label for="pe-license-file">Required License / Key Filename <code>license.filename</code></label>
                  <span class="pe-origins">
                    <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                    <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                    <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                  </span>
                </div>
                <input
                  id="pe-license-file"
                  autocorrect="off"
                  autocapitalize="none"
                  spellcheck={false}
                  bind:value={$packageEditorState.doc.updaters.license_filename}
                  placeholder="e.g. beta.bin or coinop.key (resolved in Licenses/)"
                />
              </div>

              <div class="pe-sub-group">
                <div class="pe-sec-head">
                  <label for="pe-ai-input">AI Assistance Declaration <code>declare_ai[]</code></label>
                  <div class="pe-origins">
                    <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                    <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                    <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                  </div>
                </div>
                <div class="pe-gh-row">
                  <input
                    id="pe-ai-input"
                    bind:value={aiToolInput}
                    placeholder="e.g. Claude, Copilot, Codex"
                    on:keydown={(e) => e.key === 'Enter' && (e.preventDefault(), addAiTool())}
                  />
                  <Button variant="ghost" size="sm" disabled={!aiToolInput.trim()} on:click={addAiTool}>
                    Add AI Tool
                  </Button>
                </div>
                {#if $packageEditorState.doc.updaters.declare_ai.length}
                  <ul class="pe-chip-list">
                    {#each $packageEditorState.doc.updaters.declare_ai as ai, i}
                      <li>
                        <Badge tone="info">{ai}</Badge>
                        <Button variant="ghost" size="xs" on:click={() => removeAiTool(i)}>Remove</Button>
                      </li>
                    {/each}
                  </ul>
                {/if}
              </div>

              <div class="pe-sub-group">
                <div class="pe-sec-head">
                  <label for="pe-plugin-input">Companion Updater Plugins <code>plugins[]</code></label>
                  <div class="pe-origins">
                    <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                    <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                  </div>
                </div>
                <div class="pe-gh-row">
                  <input
                    id="pe-plugin-input"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    bind:value={pluginInput}
                    placeholder="Plugin ID or owner/repo (e.g. playstation-game-files)"
                    on:keydown={(e) => e.key === 'Enter' && (e.preventDefault(), addPlugin())}
                  />
                  <Button variant="ghost" size="sm" disabled={!pluginInput.trim()} on:click={() => addPlugin()}>
                    Add Plugin
                  </Button>
                </div>
                <div class="pe-presets">
                  <small>Registry presets:</small>
                  {#each KNOWN_PUPDATE_PLUGINS as preset}
                    <Button variant="ghost" size="xs" on:click={() => addPlugin(preset)}>+ {preset}</Button>
                  {/each}
                </div>
                {#if $packageEditorState.doc.updaters.plugins.length}
                  <ul class="pe-chip-list">
                    {#each $packageEditorState.doc.updaters.plugins as plug, i}
                      <li>
                        <code>{plug}</code>
                        <Button variant="ghost" size="xs" on:click={() => removePlugin(i)}>Remove</Button>
                      </li>
                    {/each}
                  </ul>
                {/if}
              </div>

              <div class="pe-sub-group">
                <div class="pe-subhead">
                  <div class="pe-origins">
                    <span class="pe-sublabel">Previous / Renamed Core IDs <code>previous[]</code></span>
                    <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                    <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                    <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                  </div>
                  <Button variant="ghost" size="xs" on:click={addPreviousCore}>Add previous ID</Button>
                </div>
                {#if $packageEditorState.doc.updaters.previous.length}
                  <ul class="pe-bs-list">
                    {#each $packageEditorState.doc.updaters.previous as prev, i}
                      <li>
                        <input aria-label="Previous author" placeholder="author" autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={prev.author} />
                        <input aria-label="Previous shortname" placeholder="shortname" autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={prev.shortname} />
                        <input aria-label="Previous platform_id" placeholder="platform_id" autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={prev.platform_id} />
                        <Button variant="ghost" size="xs" on:click={() => removePreviousCore(i)}>Remove</Button>
                      </li>
                    {/each}
                  </ul>
                {/if}
              </div>
            </fieldset>

            <fieldset class="pe-section">
              <div class="pe-sec-head">
                <legend>Instance Packager <code>Cores/{previewCoreId}/instance-packager.json</code></legend>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                  <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                </div>
              </div>
              {#if $packageEditorState.doc.instance_packager_json === null}
                <div class="pe-eco-empty">
                  <p class="field-hint">
                    Not present. PocketSync and pupdate use <code>instance-packager.json</code> to auto-generate per-game instance files from ROM folders.
                  </p>
                  <Button variant="ghost" size="sm" on:click={createStarterPackager}>
                    Create starter instance-packager.json
                  </Button>
                </div>
              {:else}
                {@const packErr = jsonError($packageEditorState.doc.instance_packager_json)}
                <div class="pe-field">
                  <div class="pe-subhead">
                    <span class="field-hint" class:pe-err={!!packErr}>
                      {packErr ? `Error: Invalid JSON — ${packErr}` : 'Valid JSON · validated and packed on save.'}
                    </span>
                    <Button variant="ghost" size="xs" on:click={removePackager}>Remove file</Button>
                  </div>
                  <textarea
                    rows="7"
                    class="pe-code"
                    spellcheck={false}
                    aria-label="instance-packager.json"
                    bind:value={$packageEditorState.doc.instance_packager_json}
                  ></textarea>
                </div>
              {/if}
            </fieldset>

            {#if liveEcosystem}
              <fieldset class="pe-section">
                <div class="pe-sec-head">
                  <legend>Detected Ecosystem Signals &amp; Extensions</legend>
                </div>
                <ul class="pe-eco-grid">
                  <li>
                    <div>
                      <strong>Data Slot MD5 <code>data_slots[].md5</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                        <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_data_slot_md5 ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_data_slot_md5 ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                  <li>
                    <div>
                      <strong>Alternate Filenames <code>alternate_filenames[]</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_alternate_filenames ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_alternate_filenames ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                  <li>
                    <div>
                      <strong>Jotego Analogizer Slot <code>crtcfg.bin</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                        <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_jotego_analogizer ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_jotego_analogizer ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                  <li>
                    <div>
                      <strong>Standard Analogizer Slot <code>analogizer.bin</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_standard_analogizer ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_standard_analogizer ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                  <li>
                    <div>
                      <strong>Display Modes <code>video.json → display_modes[]</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                        <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                        <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_display_modes ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_display_modes ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                  <li>
                    <div>
                      <strong>Alternative Assets Folder <code>_alternatives/</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_alternatives_folder ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_alternatives_folder ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                  <li>
                    <div>
                      <strong>Tau Release Contract <code>tau-compat.json</code></strong>
                      <div class="pe-origins">
                        <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                      </div>
                    </div>
                    <Badge tone={liveEcosystem.has_tau_compat ? 'accent' : 'neutral'}>
                      {liveEcosystem.has_tau_compat ? 'Detected' : 'Absent'}
                    </Badge>
                  </li>
                </ul>
              </fieldset>
            {/if}

            <div class="pe-section">
              <h3 class="pe-sec-title">External Repo &amp; SD Card Conventions (Outside Core Zip)</h3>
              <ul class="pe-eco-ref">
                <li><code>.github/FUNDING.yml</code> — <Badge tone={ORIGINS.library.tone}>openFPGA Library</Badge> <Badge tone={ORIGINS.pocketsync.tone}>PocketSync</Badge> <Badge tone={ORIGINS.tau.tone}>Tau Omega</Badge> sponsor links</li>
                <li><code>Licenses/</code> &amp; <code>pocket_updater_settings.json</code> — <Badge tone={ORIGINS.pupdate.tone}>pupdate</Badge> shared key &amp; updater settings</li>
                <li><code>.omega-role</code>, <code>Disabled Cores/</code> &amp; <code>TAUD1</code> captures — <Badge tone={ORIGINS.tau.tone}>Tau Omega</Badge> card safety &amp; diagnostics</li>
              </ul>
            </div>
          </div>
        {:else if $packageEditorState.tab === 'json'}
          {@const activeJsonMeta = JSON_FILES_META.find((m) => m.key === $packageEditorState.selectedFileKey) ?? null}
          <div class="pe-json-split">
            <nav class="pe-json-nav" aria-label="Package JSON and archive files">
              <span class="pe-json-nav-head">Configs</span>
              {#each JSON_FILES_META as meta}
                {#if $packageEditorState.doc[meta.key] !== null}
                  {@const hasErr = !!jsonError($packageEditorState.doc[meta.key])}
                  <button
                    type="button"
                    class="pe-json-item"
                    class:active={$packageEditorState.selectedFileKey === meta.key}
                    aria-current={$packageEditorState.selectedFileKey === meta.key ? 'true' : undefined}
                    on:click={() => packageEditorState.update((s) => ({ ...s, selectedFileKey: meta.key }))}
                  >
                    <span>{meta.filename}</span>
                    {#if hasErr}<span class="pe-json-dot" title="Invalid JSON syntax" aria-label="Invalid JSON"></span>{/if}
                  </button>
                {/if}
              {/each}
              <span class="pe-json-nav-head archive">Archive</span>
              <button
                type="button"
                class="pe-json-item"
                class:active={$packageEditorState.selectedFileKey === 'files'}
                aria-current={$packageEditorState.selectedFileKey === 'files' ? 'true' : undefined}
                on:click={() => packageEditorState.update((s) => ({ ...s, selectedFileKey: 'files' }))}
              >
                <span>All files</span>
                <small>{$packageEditorState.doc.files.length}</small>
              </button>
            </nav>

            <div class="pe-json-detail">
              {#if activeJsonMeta && $packageEditorState.doc[activeJsonMeta.key] !== null}
                {@const err = jsonError($packageEditorState.doc[activeJsonMeta.key])}
                <div class="pe-field">
                  <div class="pe-label-row">
                    <div>
                      <label for={`pe-json-${activeJsonMeta.key}`}><code>{activeJsonMeta.filename}</code></label>
                      <span class="field-hint">{activeJsonMeta.subtitle}</span>
                    </div>
                    <div class="pe-json-tools">
                      <span class="pe-origins">
                        {#each activeJsonMeta.origins as key}
                          <Badge tone={ORIGINS[key].tone}>{ORIGINS[key].label}</Badge>
                        {/each}
                      </span>
                      <Button variant="ghost" size="xs" disabled={!!err} on:click={() => formatSelectedJson(activeJsonMeta.key)}>
                        Format JSON
                      </Button>
                    </div>
                  </div>
                  <textarea
                    id={`pe-json-${activeJsonMeta.key}`}
                    rows="14"
                    class="pe-code pe-json-area"
                    spellcheck={false}
                    bind:value={$packageEditorState.doc[activeJsonMeta.key]}
                  ></textarea>
                  {#if err}<span class="pe-err" role="alert">Error: Invalid JSON — {err}</span>{/if}
                </div>
              {:else}
                <fieldset class="pe-section first">
                  <div class="pe-sec-head">
                    <legend>Package Entries ({$packageEditorState.doc.files.length})</legend>
                  </div>
                  <ul class="pe-files">
                    {#each $packageEditorState.doc.files as [rel, bytes]}
                      <li>
                        <code>{rel}</code>
                        <div class="pe-file-meta">
                          <div class="pe-origins">
                            {#each fileOrigins(rel) as key}
                              <Badge tone={ORIGINS[key].tone} title={ORIGINS[key].title}>{ORIGINS[key].label}</Badge>
                            {/each}
                          </div>
                          <span>{size(bytes)}</span>
                        </div>
                      </li>
                    {/each}
                  </ul>
                </fieldset>
              {/if}
            </div>
          </div>
        {:else}
          <div class="pe-panel">
            <section class="pe-section first" aria-label="Save package zip archive">
              <div class="pe-sec-head">
                <span class="pe-sec-title">Save Package Archive</span>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.analogue.tone}>{ORIGINS.analogue.label}</Badge>
                </div>
              </div>
              <div class="pe-export-row">
                <div class="pe-export-info">
                  <strong>Downloadable release <code>.zip</code></strong>
                  <span class="field-hint">
                    Packs <code>{defaultZipName}</code> with all manifest edits, artwork, and JSON checks
                    {$packageEditorState.doc.new_rbf_path ? '(plus raw .rbf bit-reversal).' : '.'}
                  </span>
                </div>
                <Button variant="primary" size="sm" disabled={busy} on:click={savePackage}>
                  {busy ? 'Saving…' : 'Save Package .zip…'}
                </Button>
              </div>
            </section>

            <section class="pe-section" aria-label="Export to local Builds folder">
              <div class="pe-sec-head">
                <span class="pe-sec-title">Local Iteration (Builds Folder)</span>
                <Badge tone="neutral">Test Loop</Badge>
              </div>
              <div class="pe-export-row">
                <div class="pe-export-info">
                  <strong>Fast export to your Builds folder</strong>
                  <span class="field-hint">
                    {#if buildsDir}
                      Target: <code>{buildsDir}</code>
                    {:else}
                      No Builds folder selected yet — choose one to export straight to the Builds list.
                    {/if}
                  </span>
                </div>
                <div class="pe-export-acts">
                  <Button variant="ghost" size="sm" disabled={busy} on:click={chooseBuildsFolder}>
                    Choose folder…
                  </Button>
                  <Button variant="primary" size="sm" disabled={busy} on:click={saveToBuildsFolder}>
                    {busy ? 'Exporting…' : 'Export to Builds'}
                  </Button>
                </div>
              </div>
            </section>

            {#if $packageEditorState.saveResult}
              {@const res = $packageEditorState.saveResult}
              <div class="pe-saved" role="status">
                <strong>Saved {res.zip}</strong>
                <small>
                  <code>{res.core_id}</code> · {size(res.bytes)} · sha256 <code>{res.sha256.slice(0, 16)}…</code>
                </small>
                {#if res.lint.findings.length}
                  <LintFindings lint={res.lint} />
                {:else}
                  <p class="pe-ok">{plural(res.lint.errors, 'error')} — passes Pocket pre-flight checks.</p>
                {/if}
                {#if $packageEditorState.savedToBuilds}
                  <div>
                    <Button variant="ghost" size="xs" on:click={openBuilds}>Show in Builds</Button>
                  </div>
                {/if}
              </div>
            {/if}

            <section class="pe-section" aria-label="Publish to openFPGA Library">
              <div class="pe-sec-head">
                <span class="pe-sec-title">Publish to openFPGA Library (GitHub)</span>
                <div class="pe-origins">
                  <Badge tone={ORIGINS.library.tone}>{ORIGINS.library.label}</Badge>
                  <Badge tone={ORIGINS.pocketsync.tone}>{ORIGINS.pocketsync.label}</Badge>
                  <Badge tone={ORIGINS.pupdate.tone}>{ORIGINS.pupdate.label}</Badge>
                  <Badge tone={ORIGINS.tau.tone}>{ORIGINS.tau.label}</Badge>
                </div>
              </div>

              <section class="pe-gh-card" aria-label="GitHub Account Link">
                <div class="pe-gh-head">
                  <div class="pe-gh-ident">
                    {#if ghAuth.connected && ghAuth.avatar_url}
                      <img class="pe-gh-avatar" src={ghAuth.avatar_url} alt="@{ghAuth.login}" />
                    {/if}
                    <div>
                      <strong>Your GitHub Account</strong>
                      {#if ghAuth.connected}
                        <small>
                          Linked as <strong>@{ghAuth.login}</strong> · {ghAuth.method === 'gh_cli' ? 'GitHub CLI' : ghAuth.method === 'pat' ? 'Personal Access Token' : 'GitHub OAuth Device Flow'}
                        </small>
                      {:else}
                        <small>Sign in with your own GitHub account via OAuth Device Flow to submit directly to openFPGA Library.</small>
                      {/if}
                    </div>
                  </div>
                  <div class="pe-gh-head-acts">
                    <Button
                      variant={ghAuth.connected ? 'ghost' : 'primary'}
                      size="sm"
                      disabled={authBusy}
                      on:click={() => beginOauthFlow(null)}
                    >
                      {ghAuth.connected ? 'Switch via OAuth' : 'Sign in with GitHub (OAuth)'}
                    </Button>
                    {#if ghAuth.connected && ghAuth.method !== 'gh_cli'}
                      <Button variant="ghost" size="sm" disabled={authBusy} on:click={disconnectGh}>Disconnect</Button>
                    {/if}
                  </div>
                </div>

                {#if ghAuth.oauth_configured && !deviceFlow}
                  <small class="pe-gh-hint">
                    OAuth App ID ready: <code>{ghAuth.oauth_client_id_hint}</code> ({ghAuth.oauth_source})
                  </small>
                {/if}

                {#if showOauthSetup && !deviceFlow}
                  <div class="pe-oauth-setup">
                    <p>
                      One-time setup: create a public GitHub OAuth App with <strong>Enable Device Flow</strong> checked (no client secret needed), then save its Client ID here.
                    </p>
                    <div class="pe-gh-row">
                      <input
                        autocorrect="off"
                        autocapitalize="none"
                        spellcheck={false}
                        bind:value={clientIdInput}
                        placeholder="GitHub OAuth App Client ID (e.g. Ov23li…)"
                      />
                      <Button variant="primary" size="sm" disabled={authBusy || !clientIdInput.trim()} on:click={saveClientIdAndStart}>
                        Save &amp; Sign In
                      </Button>
                      <Button variant="ghost" size="sm" on:click={() => openExternalUrl('https://github.com/settings/applications/new')}>
                        Register OAuth App…
                      </Button>
                    </div>
                  </div>
                {/if}

                {#if deviceFlow}
                  <div class="pe-device-box" role="status">
                    <div class="pe-device-top">
                      <span class="pe-device-label">Enter this verification code on GitHub</span>
                      <small>Expires in {formatCountdown(flowRemainingSecs)}</small>
                    </div>
                    <div class="pe-device-code-row">
                      <code class="pe-device-code">{deviceFlow.user_code}</code>
                      <Button variant="ghost" size="sm" on:click={copyUserCode}>
                        {codeCopied ? 'Copied' : 'Copy Code'}
                      </Button>
                      <Button variant="primary" size="sm" on:click={() => deviceFlow && openExternalUrl(deviceFlow.verification_uri)}>
                        Open GitHub
                      </Button>
                      <Button variant="ghost" size="sm" on:click={cancelDeviceFlow}>Cancel</Button>
                    </div>
                  </div>
                {/if}

                <details class="pe-gh-adv">
                  <summary>Advanced: Personal Access Token or Custom OAuth Client ID</summary>
                  <div class="pe-gh-methods">
                    <div class="pe-gh-row">
                      <input
                        type="password"
                        bind:value={patInput}
                        placeholder="Paste Personal Access Token (public_repo scope)…"
                      />
                      <Button variant="ghost" size="sm" disabled={authBusy || !patInput.trim()} on:click={connectPat}>
                        Connect PAT
                      </Button>
                    </div>
                    <div class="pe-gh-row">
                      <input
                        autocorrect="off"
                        autocapitalize="none"
                        spellcheck={false}
                        bind:value={clientIdInput}
                        placeholder="Override GitHub OAuth App Client ID…"
                      />
                      <Button variant="ghost" size="sm" disabled={authBusy || !clientIdInput.trim()} on:click={saveClientIdAndStart}>
                        Save Client ID &amp; Sign In
                      </Button>
                    </div>
                  </div>
                </details>

                {#if authError}<p class="pe-err" role="alert">{authError}</p>{/if}
              </section>

              <div class="pe-cols-2">
                <div class="pe-field">
                  <label for="pe-sub-repo">GitHub Repository</label>
                  <input
                    id="pe-sub-repo"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    bind:value={$packageEditorState.subRepo}
                    placeholder="username/openfpga-mycore"
                    on:input={refreshFormatted}
                  />
                  <span class="field-hint"><code>owner/repo</code> or full GitHub URL</span>
                </div>
                <div class="pe-field">
                  <label for="pe-sub-title">Issue Title Suffix</label>
                  <input id="pe-sub-title" bind:value={$packageEditorState.subTitle} placeholder="MyCore" on:input={refreshFormatted} />
                </div>
                <div class="pe-field">
                  <label for="pe-sub-filter">Asset Filter RegEx</label>
                  <input
                    id="pe-sub-filter"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    bind:value={$packageEditorState.subFilter}
                    placeholder="e.g. Author\\.Core_"
                    on:input={refreshFormatted}
                  />
                  <span class="field-hint">Only needed if releases have multiple zips</span>
                </div>
                <div class="pe-field">
                  <label for="pe-sub-path">Repo File Path</label>
                  <input
                    id="pe-sub-path"
                    autocorrect="off"
                    autocapitalize="none"
                    spellcheck={false}
                    bind:value={$packageEditorState.subContentPath}
                    placeholder="e.g. releases/core.zip"
                    on:input={refreshFormatted}
                  />
                  <span class="field-hint">Only if not distributing via GitHub Releases</span>
                </div>
              </div>

              <div class="pe-sub-actions">
                <Button variant="ghost" size="sm" disabled={submitBusy || !$packageEditorState.subRepo.trim()} on:click={verifyRepo}>
                  {submitBusy ? 'Checking…' : 'Verify Repo & Release'}
                </Button>
                <Button variant="primary" size="sm" disabled={submitBusy || !ghAuth.connected || !$packageEditorState.subRepo.trim()} on:click={submitDirect}>
                  Submit directly to openFPGA Library
                </Button>
                <Button variant="ghost" size="sm" disabled={!$packageEditorState.subRepo.trim()} on:click={launchBrowserForm}>
                  Open Pre-filled Form in Browser…
                </Button>
              </div>

              {#if $packageEditorState.verifyResult}
                {@const vr = $packageEditorState.verifyResult}
                <div class="pe-verify" role="status">
                  <strong>Repo verified: {vr.repository}</strong>
                  <span>
                    Branch <code>{vr.default_branch}</code>
                    {#if vr.latest_release_tag} · Latest release <code>{vr.latest_release_tag}</code>{/if}
                    {#if vr.matched_assets.length} · Assets: {vr.matched_assets.join(', ')}{/if}
                  </span>
                  {#each vr.notes as n}<p class="pe-warn">{n}</p>{/each}
                </div>
              {/if}

              {#if submitError}<p class="pe-err" role="alert">{submitError}</p>{/if}
              {#if $packageEditorState.submitResult}
                {@const sr = $packageEditorState.submitResult}
                <p class="pe-ok" role="status">
                  Submitted issue #{sr.issue_number} as @{sr.submitted_as}:
                  <button class="pe-link" on:click={() => openExternalUrl(sr.html_url)}>
                    {sr.html_url}
                  </button>
                </p>
              {/if}

              {#if $packageEditorState.formatted}
                <details class="pe-issue-preview">
                  <summary>Generated Submission Issue Payload (<code>{$packageEditorState.formatted.issue_title}</code>)</summary>
                  <pre>{$packageEditorState.formatted.issue_body}</pre>
                </details>
              {/if}
            </section>
          </div>
        {/if}
      </form>

      <aside class="pe-preview-pane" aria-label="openFPGA Library card preview">
        <article class="lib-card">
          <div class="lib-banner" class:empty={!$packageEditorState.doc.banner_preview_data_url}>
            {#if $packageEditorState.doc.banner_preview_data_url}
              <img src={$packageEditorState.doc.banner_preview_data_url} alt="Platform preview banner" />
            {:else}
              <div class="lib-banner-ph">
                <span>{$packageEditorState.doc.platform.name || $packageEditorState.doc.platform.id || 'Platform Banner'}</span>
                <small>521 × 165 monochrome</small>
              </div>
            {/if}
          </div>

          <div class="lib-body">
            <h3 class="lib-title">
              {$packageEditorState.doc.platform.name || $packageEditorState.doc.shortname || 'Core Shortname'}
            </h3>

            {#if $packageEditorState.doc.description}
              <p class="lib-desc">{$packageEditorState.doc.description}</p>
            {/if}

            <div class="lib-author">
              <div class="lib-icon" class:empty={!$packageEditorState.doc.icon_preview_data_url}>
                {#if $packageEditorState.doc.icon_preview_data_url}
                  <img src={$packageEditorState.doc.icon_preview_data_url} alt="Core preview icon" />
                {:else}
                  <Icon name="package" size={18} />
                {/if}
              </div>
              <span>{$packageEditorState.doc.author || 'author'}</span>
            </div>

            {#if $packageEditorState.doc.platform.category}
              <div class="lib-cat-row">
                <span class="lib-cat">{$packageEditorState.doc.platform.category}</span>
              </div>
            {/if}
          </div>

          <div class="lib-footer">
            <div class="lib-btn-group" role="group" aria-label="Card actions">
              <button
                type="button"
                class="lib-act-btn"
                title={$packageEditorState.doc.url.trim() ? 'Open source repository' : 'No repository URL set'}
                aria-label="Open source repository"
                disabled={!$packageEditorState.doc.url.trim()}
                on:click={() => $packageEditorState.doc?.url.trim() && openExternalUrl($packageEditorState.doc.url.trim())}
              >
                <Icon name="github-logo" size={15} />
              </button>
              <button
                type="button"
                class="lib-act-btn lib-act-sponsor"
                title="Sponsor links appear here on openFPGA Library"
                aria-label="Sponsor links preview"
                on:click={() => showToast('Sponsor links from .github/FUNDING.yml appear here on openFPGA Library.', 'info')}
              >
                <Icon name="heart" size={14} />
                <Icon name="caret-down" size={10} />
              </button>
              <button
                type="button"
                class="lib-act-btn"
                title="Save Package .zip…"
                aria-label="Download or save package zip"
                disabled={busy}
                on:click={savePackage}
              >
                <Icon name="download-simple" size={15} />
              </button>
            </div>

            <span class="lib-ver-date">
              {[$packageEditorState.doc.version, formatLibDate($packageEditorState.doc.date_release)].filter(Boolean).join(' • ')}
            </span>
          </div>
        </article>

        <div class="pe-preview-meta">
          <div class="lib-meta">
            <code>{previewCoreId}</code>
            {#if $packageEditorState.doc.platform.manufacturer || $packageEditorState.doc.platform.year}
              <span>
                {[$packageEditorState.doc.platform.manufacturer, $packageEditorState.doc.platform.year].filter(Boolean).join(' · ')}
              </span>
            {/if}
          </div>

          <div class="lib-chips">
            {#if $packageEditorState.doc.framework.version_required}<Badge>Pocket {$packageEditorState.doc.framework.version_required}+</Badge>{/if}
            {#if $packageEditorState.doc.framework.dock_supported}<Badge tone="accent">Dock</Badge>{/if}
            {#if $packageEditorState.doc.framework.dock_analog_output}<Badge>Analog Out</Badge>{/if}
            {#if $packageEditorState.doc.framework.link_port}<Badge>Link Port</Badge>{/if}
            {#if $packageEditorState.doc.framework.sleep_supported}<Badge>Sleep</Badge>{/if}
            {#if $packageEditorState.doc.framework.cartridge_adapter >= 0}<Badge>Cart #{$packageEditorState.doc.framework.cartridge_adapter}</Badge>{/if}
            {#if $packageEditorState.doc.updaters.license_filename.trim()}<Badge tone="warn">License: {$packageEditorState.doc.updaters.license_filename.trim()}</Badge>{/if}
            {#if activeAiTools.length}<Badge tone="info">AI: {activeAiTools.join(', ')}</Badge>{/if}
            {#if activePlugins.length}<Badge tone="warn">{activePlugins.length} {activePlugins.length === 1 ? 'plugin' : 'plugins'}</Badge>{/if}
            {#if $packageEditorState.doc.instance_packager_json?.trim()}<Badge tone="accent">Instance Packager</Badge>{/if}
          </div>

          {#if activePrevious.length}
            <p class="lib-replaces">
              Replaces: {activePrevious.map((p) => `${p.author || '?'}.${p.shortname || '?'}`).join(', ')}
            </p>
          {/if}

          {#if $packageEditorState.doc.assets_summary.length}
            <div class="lib-slots">
              <strong>Data Slots &amp; Required Files</strong>
              <ul>
                {#each $packageEditorState.doc.assets_summary as slot}
                  <li>
                    <span>{slot.name || 'Slot'}</span>
                    <small>
                      {slot.filename || slot.extensions.map((e) => `.${e}`).join(', ') || 'any'}
                      {#if slot.required} · required{/if}
                    </small>
                  </li>
                {/each}
              </ul>
            </div>
          {/if}

          {#if $packageEditorState.doc.info_txt.trim()}
            <pre class="lib-info">{$packageEditorState.doc.info_txt.trim()}</pre>
          {/if}
        </div>
      </aside>
    </div>
  {/if}
</section>

{#if pendingGuard}
  <Modal
    eyebrow="UNSAVED CHANGES"
    title={pendingGuard.kind === 'revert' ? 'Discard unsaved edits?' : 'Unsaved edits on current core'}
    titleId="pe-guard-title"
    ariaDescribedby="pe-guard-desc"
    role="alertdialog"
    size="sm"
    onClose={closeGuard}
  >
    <p id="pe-guard-desc" class="pe-guard-copy">
      {#if pendingGuard.kind === 'revert'}
        You have unsaved changes on <strong>{previewCoreId}</strong>. Reverting will restore the originally opened files and undo all edits.
      {:else}
        You have unsaved changes on <strong>{previewCoreId}</strong>. Switching to <strong>{pendingGuard.label}</strong> without saving will discard your current edits.
      {/if}
    </p>
    <div slot="footer" class="pe-guard-acts">
      <Button variant="danger-solid" size="sm" on:click={confirmDiscard}>
        {pendingGuard.kind === 'revert' ? 'Discard Changes' : 'Discard & Switch'}
      </Button>
      <Button variant="ghost" size="sm" autofocus={true} on:click={closeGuard}>
        Cancel
      </Button>
      {#if pendingGuard.kind === 'open'}
        <Button variant="primary" size="sm" disabled={busy} on:click={saveAndProceed}>
          Save .zip &amp; Switch
        </Button>
      {/if}
    </div>
  </Modal>
{/if}

<style>
  .pe-source-bar{display:flex;gap:12px;flex-wrap:wrap;justify-content:space-between;align-items:center;padding:0 0 14px;margin-bottom:8px;border-bottom:1px solid var(--border-subtle)}
  .pe-src-tabs,.pe-src-input{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-src-input{flex:1;min-width:260px}
  .pe-src-input input{flex:1}

  .pe-tabbar{display:flex;align-items:center;justify-content:space-between;gap:16px;border-bottom:1px solid var(--border)}
  .pe-tabbar :global(.pe-tabs-grow){flex:1;min-width:0;border-bottom:0}
  .pe-tabbar-acts{display:flex;align-items:center;gap:8px;flex:none;padding-bottom:6px}
  .pe-top-status{padding-top:10px}

  .pe-inline-step{display:flex;gap:8px;align-items:center}
  .pe-inline-step input{flex:1;min-width:0}

  .pe-extra-list{display:grid;gap:10px}
  .pe-extra-row{display:grid;grid-template-columns:minmax(0,1.1fr) auto minmax(0,1.2fr) auto;gap:8px;align-items:center}

  .pe-json-split{display:grid;grid-template-columns:172px minmax(0,1fr);gap:24px;align-items:start}
  .pe-json-nav{display:grid;gap:2px;border-right:1px solid var(--border-subtle);padding-right:14px}
  .pe-json-nav-head{font-size:10.5px;font-weight:700;letter-spacing:.08em;text-transform:uppercase;color:var(--text-muted);padding:4px 8px 6px}
  .pe-json-nav-head.archive{margin-top:10px;padding-top:12px;border-top:1px solid var(--border-subtle)}
  .pe-json-item{display:flex;align-items:center;justify-content:space-between;gap:8px;width:100%;padding:8px 10px;border:0;border-radius:7px;background:transparent;color:var(--text-secondary);font:inherit;font-size:12.5px;font-weight:500;text-align:left;cursor:pointer}
  .pe-json-item:hover{background:var(--bg-hover);color:var(--text)}
  .pe-json-item.active{background:var(--accent-soft-bg);color:var(--accent-soft-text);font-weight:600}
  .pe-json-item small{font-size:11px;color:var(--text-muted);font-variant-numeric:tabular-nums}
  .pe-json-dot{width:7px;height:7px;border-radius:999px;background:var(--danger-text);flex:none}
  .pe-json-detail{min-width:0}
  .pe-json-tools{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
  .pe-json-area{min-height:360px}

  .pe-workspace{display:grid;grid-template-columns:minmax(0,1.3fr) minmax(320px,.85fr);gap:36px;padding-top:24px;align-items:start}
  .pe-editor{display:grid;gap:20px;min-width:0}
  .pe-preview-pane{display:grid;gap:16px;align-content:start;border-left:1px solid var(--border-subtle);padding-left:28px}

  .pe-panel{display:grid;gap:22px}
  .pe-section{display:grid;gap:18px;padding-top:24px;border-top:1px solid var(--border-subtle)}
  .pe-section.first,.pe-section:first-child{border-top:0;padding-top:0}

  .pe-sec-head,.pe-label-row{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
  .pe-section legend,.pe-sec-title{padding:0;margin:0;font-size:11.5px;font-weight:700;letter-spacing:.08em;text-transform:uppercase;color:var(--text-secondary);display:inline-flex;align-items:center;gap:8px}
  .pe-section legend code,.pe-field label code,.pe-sub-group code{font-size:11px;text-transform:none;letter-spacing:0;background:var(--bg-hover);padding:2px 6px;border-radius:5px;color:var(--text)}

  .pe-cols-2{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px 20px}
  .pe-field{display:grid;gap:6px;align-content:start}
  .pe-field label,.pe-sub-group label,.pe-sublabel{font-size:13px;font-weight:500;color:var(--text);display:inline-flex;align-items:center;gap:6px;flex-wrap:wrap}
  .pe-counter{font-size:12px;color:var(--text-muted);font-variant-numeric:tabular-nums}
  .pe-counter.warn,.field-hint.warn{color:var(--warn-text)}

  .pe-export-row{display:flex;justify-content:space-between;align-items:center;gap:14px;flex-wrap:wrap}
  .pe-export-info{display:grid;gap:4px;min-width:0;flex:1}
  .pe-export-info strong{font-size:13.5px}
  .pe-export-acts{display:flex;gap:8px;align-items:center;flex-wrap:wrap}

  .pe-origins{display:flex;align-items:center;gap:5px;flex-wrap:wrap}
  .pe-subhead{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
  .pe-checks{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:12px 20px;font-size:13px;padding-top:4px}
  .pe-checks label{display:flex;gap:8px;align-items:center;cursor:pointer}

  .pe-bs-list,.pe-files,.pe-eco-grid,.pe-eco-ref{list-style:none;margin:0;padding:0;border-top:1px solid var(--border-subtle)}
  .pe-bs-list li{display:flex;gap:10px;align-items:center;padding:10px 0;border-bottom:1px solid var(--border-subtle)}
  .pe-files li{display:flex;justify-content:space-between;align-items:center;gap:10px;padding:9px 0;border-bottom:1px solid var(--border-subtle);font-size:12.5px}
  .pe-file-meta{display:flex;align-items:center;gap:10px;flex-wrap:wrap}

  .pe-art-row{display:flex;gap:16px;align-items:center}
  .pe-art-col{display:grid;gap:12px}
  .pe-art-thumb{width:48px;height:48px;background:var(--bg-card);border:1px solid var(--border);border-radius:8px;display:grid;place-items:center;color:var(--text-muted);font-size:11px;flex:none;overflow:hidden}
  .pe-art-thumb.empty{border-style:dashed}
  .pe-art-thumb img{width:36px;height:36px;image-rendering:pixelated;filter:var(--lib-art-filter)}
  .pe-art-ctrl{display:grid;gap:8px}
  .pe-art-btns{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-banner-box{background:var(--bg-card);border:1px solid var(--border);border-radius:8px;padding:0;display:block;overflow:hidden;color:var(--text-muted);font-size:12px}
  .pe-banner-box.empty{padding:24px;min-height:96px;border-style:dashed;display:flex;justify-content:center;align-items:center}
  .pe-banner-box img{width:100%;height:auto;aspect-ratio:521/165;display:block;object-fit:contain;image-rendering:pixelated;filter:var(--lib-art-filter)}

  .pe-sub-group{display:grid;gap:10px;padding-top:14px;border-top:1px solid var(--border-subtle)}
  .pe-eco-empty{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;padding:12px 0}
  .pe-presets{display:flex;align-items:center;gap:6px;flex-wrap:wrap;font-size:12px;color:var(--text-muted)}
  .pe-chip-list{list-style:none;margin:0;padding:0;display:flex;gap:8px;flex-wrap:wrap}
  .pe-chip-list li{display:inline-flex;align-items:center;gap:4px;padding:2px 6px;border-radius:8px;border:1px solid var(--border);background:var(--bg-subtle);font-size:12px}
  .pe-eco-grid li{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:10px 0;border-bottom:1px solid var(--border-subtle);font-size:13px}
  .pe-eco-grid li > div{display:grid;gap:5px}
  .pe-eco-ref li{padding:8px 0;border-bottom:1px solid var(--border-subtle);font-size:12.5px;color:var(--text-secondary)}

  .pe-code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;line-height:1.5}
  .pe-gh-card{border:1px solid var(--border-strong);border-radius:10px;padding:14px;display:grid;gap:12px;background:var(--bg-subtle)}
  .pe-gh-head{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
  .pe-gh-ident{display:flex;align-items:center;gap:10px}
  .pe-gh-avatar{width:32px;height:32px;border-radius:50%;border:1px solid var(--border)}
  .pe-gh-head-acts{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-gh-head strong{display:block;font-size:13.5px}
  .pe-gh-head small,.pe-gh-hint{font-size:12px;color:var(--text-muted)}
  .pe-oauth-setup,.pe-device-box{border:1px solid var(--border);border-radius:9px;padding:10px 12px;background:var(--bg-surface);display:grid;gap:8px}
  .pe-oauth-setup p{margin:0;font-size:12.5px;color:var(--text-secondary)}
  .pe-device-top{display:flex;justify-content:space-between;align-items:center;font-size:12px;color:var(--text-muted)}
  .pe-device-code-row{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
  .pe-device-code{font-size:18px;font-weight:700;letter-spacing:.12em;padding:6px 12px;border-radius:8px;background:var(--bg-input);border:1px solid var(--border-strong)}
  .pe-gh-adv summary{cursor:pointer;font-size:12px;color:var(--text-muted)}
  .pe-gh-methods{display:grid;gap:10px;padding-top:10px}
  .pe-gh-row{display:flex;gap:8px;align-items:center}
  .pe-gh-row input{flex:1}
  .pe-sub-actions{display:flex;gap:10px;flex-wrap:wrap;padding-top:4px}
  .pe-verify,.pe-saved{border-top:1px solid var(--border-subtle);padding:14px 0 0;display:grid;gap:6px;font-size:12.5px}
  .pe-issue-preview pre{background:var(--bg-input);border:1px solid var(--border);border-radius:8px;padding:10px;font-size:12px;overflow:auto;margin:8px 0 0}

  .lib-card{border:1px solid var(--border);border-radius:8px;overflow:hidden;background:var(--bg-card)}
  .lib-banner{padding:0;display:block;background:var(--bg-card)}
  .lib-banner.empty{margin:16px 18px 4px;padding:18px;border:1px dashed var(--border);border-radius:6px;display:flex;justify-content:center;align-items:center}
  .lib-banner img{width:100%;height:auto;aspect-ratio:521/165;display:block;object-fit:contain;image-rendering:pixelated;filter:var(--lib-art-filter)}
  .lib-banner-ph{display:grid;place-items:center;gap:2px;color:var(--text-muted);font-size:12.5px}
  .lib-body{padding:12px 18px 18px;display:grid;gap:10px}
  .lib-title{margin:0;font-size:22px;font-weight:600;line-height:1.25;letter-spacing:-.02em;color:var(--text-strong)}
  .lib-desc{margin:0;font-size:14px;line-height:1.45;color:var(--text-secondary)}
  .lib-author{display:flex;align-items:center;gap:10px;font-size:13.5px;color:var(--text-secondary)}
  .lib-icon{width:28px;height:28px;display:grid;place-items:center;flex:none;color:var(--text-muted)}
  .lib-icon.empty{border:1px dashed var(--border);border-radius:6px}
  .lib-icon img{width:28px;height:28px;image-rendering:pixelated;filter:var(--lib-art-filter)}
  .lib-cat-row{display:flex;flex-wrap:wrap;gap:6px;padding-top:2px}
  .lib-cat{display:inline-flex;align-items:center;background:var(--lib-cat-bg);color:#fff;border-radius:5px;padding:3px 9px;font-size:12px;font-weight:600;line-height:1.25}
  .lib-footer{border-top:1px solid var(--border);padding:10px 18px;display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;background:var(--bg-subtle)}
  .lib-btn-group{display:inline-flex;border-radius:6px;overflow:hidden;border:1px solid var(--border);background:var(--bg-card)}
  .lib-act-btn{display:inline-flex;align-items:center;justify-content:center;gap:4px;height:30px;padding:0 10px;border:0;border-right:1px solid var(--border);border-radius:0;background:transparent;color:var(--text-secondary);cursor:pointer}
  .lib-act-btn:last-child{border-right:0}
  .lib-act-btn:hover:not(:disabled){background:var(--bg-hover);color:var(--text)}
  .lib-act-btn:disabled{opacity:.45;cursor:not-allowed}
  .lib-ver-date{font-size:12.5px;color:var(--text-muted);font-variant-numeric:tabular-nums}

  .pe-preview-meta{display:grid;gap:10px}
  .lib-meta{font-size:12px;color:var(--text-muted);display:flex;gap:8px;flex-wrap:wrap;align-items:center}
  .lib-meta code{font-size:11.5px;background:var(--bg-hover);padding:2px 6px;border-radius:5px;color:var(--text-secondary)}
  .lib-chips{display:flex;gap:6px;flex-wrap:wrap}
  .lib-replaces{margin:0;font-size:11.5px;color:var(--text-muted)}
  .lib-slots strong{display:block;font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--text-secondary);margin-bottom:4px}
  .lib-slots ul{list-style:none;margin:0;padding:0;border:1px solid var(--border);border-radius:8px;background:var(--bg-card)}
  .lib-slots li{display:flex;justify-content:space-between;padding:6px 10px;font-size:12px;border-bottom:1px solid var(--border)}
  .lib-slots li:last-child{border:0}
  .lib-info{margin:0;padding:9px 11px;background:var(--bg-input);border:1px solid var(--border);border-radius:8px;font-size:11.5px;white-space:pre-wrap;font-family:inherit;max-height:120px;overflow:auto}

  .pe-guard-copy{margin:0;font-size:13px;line-height:1.55;color:var(--text-secondary)}
  .pe-guard-acts{display:flex;gap:8px;align-items:center;flex-wrap:wrap;justify-content:flex-end}

  .pe-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .pe-warn{color:var(--warn-text);font-size:12px;margin:0}
  .pe-ok{color:var(--accent-soft-text);font-size:12.5px;margin:0}
  .pe-link{background:none;border:0;padding:0;color:var(--accent);text-decoration:underline;cursor:pointer;font:inherit}
  @media(max-width:980px){
    .pe-tabbar{flex-wrap:wrap;padding-bottom:8px}
    .pe-workspace{grid-template-columns:1fr;gap:24px}
    .pe-preview-pane{border-left:0;border-top:1px solid var(--border-subtle);padding-left:0;padding-top:24px;position:static}
  }
  @media(max-width:680px){
    .pe-cols-2,.pe-checks,.pe-extra-row{grid-template-columns:1fr}
    .pe-json-split{grid-template-columns:1fr}
    .pe-json-nav{border-right:0;border-bottom:1px solid var(--border-subtle);padding-right:0;padding-bottom:12px}
  }
</style>
