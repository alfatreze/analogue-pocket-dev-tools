import { invoke } from './backend';
import type {
  AppReleaseHistoryEntry,
  AppUpdateInstallResult,
  AppUpdateStatus,
  BatchItemResult,
  BinInspectResult,
  BuildList,
  BuildPlan,
  BuildResult,
  BuildScheme,
  BuildSpec,
  BuildsConfig,
  CardCheckRow,
  CarryCandidate,
  CarryPlan,
  CarryReport,
  CheckResult,
  CheckSummary,
  DeviceFlowStart,
  DevicePollResponse,
  DiagView,
  DisabledCore,
  Fit,
  FormattedSubmission,
  GitHubAuthStatus,
  ImageConvertPreview,
  ImageSlot,
  InstallPlan,
  InstallReport,
  LayoutView,
  LearningDraft,
  LearningPreview,
  LintReport,
  McpClientEntry,
  McpServerStatus,
  MountedCard,
  NextName,
  PackageDocument,
  PackageSaveResult,
  PersistedSetting,
  PlatformNode,
  Prefs,
  RemovePlan,
  RemoveReport,
  RepoVerifyResult,
  ResultsView,
  RunNote,
  SchemeField,
  SchemeTry,
  ScreenshotEntry,
  SkillDocContent,
  SkillOverviewDto,
  SkillPrResult,
  SkillSearchHit,
  SkillSyncTarget,
  SkillUpdateResult,
  SubmissionDraft,
  SubmissionResult,
  TaudReport,
  TemplateSource,
  TemplateViewData,
} from './types';

export const getPrefs = () => invoke<Prefs>('get_prefs');
export const setRunInBackground = (enabled: boolean) =>
  invoke<boolean>('set_run_in_background', { enabled });
export const hideToBackground = () => invoke<void>('hide_to_background');
export const rememberRecentCard = (card: string) =>
  invoke<string[]>('remember_recent_card', { card });
export const mountedCards = () => invoke<MountedCard[]>('mounted_cards');
export const coresTree = (card: string) => invoke<PlatformNode[]>('platform_tree', { card });
export const disabledCores = (card: string) => invoke<DisabledCore[]>('disabled_cores', { card });

export const cardRole = (card: string) => invoke<'real' | 'test'>('card_role', { card });
export const setCardRole = (card: string, test: boolean) =>
  invoke<'real' | 'test'>('set_card_role', { card, test });
export const setConfirmRealCardPref = (confirm: boolean) =>
  invoke<void>('set_confirm_real_card', { confirm });

export const pocketImagePreview = (sourcePath: string, slot: ImageSlot, fit: Fit) =>
  invoke<ImageConvertPreview>('pocket_image_preview', { sourcePath, slot, fit });
export const pocketImageReadDataUrl = (path: string) =>
  invoke<string>('pocket_image_read_data_url', { path });
export const pocketImageConvertDataUrl = (destPath: string, dataUrl: string, slot: ImageSlot) =>
  invoke<ImageConvertPreview>('pocket_image_convert_data_url', { destPath, dataUrl, slot });
export const pocketImageSavePng = (destPath: string, dataUrl: string) =>
  invoke<string>('pocket_image_save_png', { destPath, dataUrl });
export const pocketImageConvert = (
  sourcePath: string,
  destPath: string,
  slot: ImageSlot,
  fit: Fit,
) => invoke<ImageConvertPreview>('pocket_image_convert', { sourcePath, destPath, slot, fit });
export const pocketImageBatchConvert = (
  sources: string[],
  destDir: string,
  slot: ImageSlot,
  fit: Fit,
) => invoke<BatchItemResult[]>('pocket_image_batch_convert', { sources, destDir, slot, fit });
export const pocketBinInspect = (binPath: string) =>
  invoke<BinInspectResult>('pocket_bin_inspect', { binPath });
export const pocketBinExportPng = (binPath: string, destPngPath: string) =>
  invoke<BinInspectResult>('pocket_bin_export_png', { binPath, destPngPath });

export const buildsConfig = () => invoke<BuildsConfig>('builds_config');
export const setBuildsConfig = (dir: string | null, custom: BuildScheme[]) =>
  invoke<BuildsConfig>('set_builds_config', { dir, custom });
export const trySchemeOn = (
  field: SchemeField,
  template: string,
  coreId: string,
  shortname: string,
  version: string,
  file: string,
) => invoke<SchemeTry>('try_scheme', { field, template, coreId, shortname, version, file });
export const buildsList = (card: string) => invoke<BuildList>('builds_list', { card });
export const buildZip = (path: string) => invoke<string>('build_zip', { path });
export const lintPackage = (zip: string) => invoke<LintReport>('lint_package', { zip });

export const planCoreInstall = (zip: string, card: string) =>
  invoke<InstallPlan>('plan_core_install', { zip, card });
export const executeCoreInstall = (
  zip: string,
  card: string,
  confirmation: string,
  stamp: string,
) => invoke<InstallReport>('execute_core_install', { zip, card, confirmation, stamp });
export const planRemoveCore = (card: string, coreId: string) =>
  invoke<RemovePlan>('plan_remove_core', { card, coreId });
export const executeRemoveCore = (
  card: string,
  coreId: string,
  confirmation: string,
  stamp: string,
) => invoke<RemoveReport>('execute_remove_core', { card, coreId, confirmation, stamp });

export const carryCandidates = (card: string, newId: string, older: [string, string][]) =>
  invoke<CarryCandidate[]>('carry_candidates', { card, newId, older });
export const carryPlan = (card: string, fromId: string, toId: string, platform: string) =>
  invoke<CarryPlan>('carry_plan', { card, fromId, toId, platform });
export const carryExecute = (
  card: string,
  fromId: string,
  toId: string,
  platform: string,
  confirmation: string,
) => invoke<CarryReport>('carry_execute', { card, fromId, toId, platform, confirmation });

export const checkSource = (path: string) => invoke<CheckResult>('check_source', { path });
export const checkInstalled = (card: string, coreId: string) =>
  invoke<CheckResult>('check_installed', { card, coreId });
export const checkCard = (card: string) => invoke<CardCheckRow[]>('check_card', { card });

export const resultsScan = (card: string) => invoke<ResultsView>('results_scan', { card });
export const setLastInstall = (card: string, stamp: string | null) =>
  invoke<void>('set_last_install', { card, stamp });
export const runNotesList = (card: string) => invoke<RunNote[]>('run_notes_list', { card });
export const runNoteRecord = (
  card: string,
  zip: string,
  backupDir: string,
  filesWritten: number,
  stamp: string,
  lintOverrides: string[],
) =>
  invoke<RunNote>('run_note_record', {
    card,
    zip,
    backupDir,
    filesWritten,
    stamp,
    lintOverrides,
  });
export const runNoteText = (id: string, text: string) =>
  invoke<RunNote>('run_note_text', { id, text });
export const runNoteDelete = (id: string) => invoke<void>('run_note_delete', { id });
export const runNoteAttach = (card: string, id: string, now: string) =>
  invoke<RunNote>('run_note_attach', { card, id, now });
export const runNoteReport = (id: string) => invoke<string>('run_note_report', { id });
export const runNoteExport = (id: string, destDir: string) =>
  invoke<string>('run_note_export', { id, destDir });

export const builderTemplateView = (source: TemplateSource) =>
  invoke<TemplateViewData>('builder_template_view', { source });
export const builderPreviewImage = (path: string, kind: 'icon' | 'banner', fit: Fit) =>
  invoke<string>('builder_preview_image', { path, kind, fit });
export const builderPlan = (spec: BuildSpec) => invoke<BuildPlan>('builder_plan', { spec });
export const builderBuild = (spec: BuildSpec, outDir: string | null) =>
  invoke<BuildResult>('builder_build', { spec, outDir });
export const builderNextName = (field: SchemeField, text: string) =>
  invoke<NextName | null>('builder_next_name', { field, text });

export const readPersistedSettings = (path: string) =>
  invoke<PersistedSetting[]>('read_persisted_settings', { path });
export const readCheckSummary = (path: string) =>
  invoke<CheckSummary | null>('read_check_summary', { path });
export const readQrReport = (path: string) => invoke<TaudReport | null>('read_qr_report', { path });
export const listScreenshots = (card: string) =>
  invoke<ScreenshotEntry[]>('list_screenshots', { card });
export const readImageDataUrl = (path: string) => invoke<string>('read_image_data_url', { path });
export const diagRead = (card: string) => invoke<DiagView>('diag_read', { card });
export const diagZip = (card: string, destDir: string) =>
  invoke<string>('diag_zip', { card, destDir });
export const describePersistedLayout = (path: string) =>
  invoke<LayoutView | null>('describe_persisted_layout', { path });

export const pkgEditorOpen = (source: TemplateSource) =>
  invoke<PackageDocument>('pkg_editor_open', { source });
export const pkgEditorSaveZip = (source: TemplateSource, edits: PackageDocument, destZip: string) =>
  invoke<PackageSaveResult>('pkg_editor_save_zip', { source, edits, destZip });
export const pkgEditorSaveToBuilds = (
  source: TemplateSource,
  edits: PackageDocument,
  outDir?: string | null,
) => invoke<PackageSaveResult>('pkg_editor_save_to_builds', { source, edits, outDir: outDir ?? null });
export const pkgEditorPreviewIcon = (sourcePath: string, fit: Fit) =>
  invoke<ImageConvertPreview>('pkg_editor_preview_icon', { sourcePath, fit });
export const pkgEditorPreviewBanner = (sourcePath: string, fit: Fit) =>
  invoke<ImageConvertPreview>('pkg_editor_preview_banner', { sourcePath, fit });
export const openfpgaPrefilledUrl = (draft: SubmissionDraft) =>
  invoke<FormattedSubmission>('openfpga_prefilled_url', { draft });

export const githubAuthStatus = () => invoke<GitHubAuthStatus>('github_auth_status');
export const githubSaveOauthClientId = (clientId: string | null) =>
  invoke<GitHubAuthStatus>('github_save_oauth_client_id', { clientId });
export const githubConnectPat = (token: string) => invoke<GitHubAuthStatus>('github_connect_pat', { token });
export const githubDisconnect = () => invoke<GitHubAuthStatus>('github_disconnect');
export const githubDeviceStart = (clientId?: string | null) =>
  invoke<DeviceFlowStart>('github_device_start', { clientId: clientId ?? null });
export const githubDevicePoll = (deviceCode: string, currentInterval?: number, clientId?: string | null) =>
  invoke<DevicePollResponse>('github_device_poll', {
    clientId: clientId ?? null,
    deviceCode,
    currentInterval: currentInterval ?? null,
  });
export const githubVerifySubmissionRepo = (
  repository: string,
  assetFilter: string | null,
  contentPath: string | null,
) => invoke<RepoVerifyResult>('github_verify_submission_repo', { repository, assetFilter, contentPath });
export const githubSubmitOpenfpgaCore = (draft: SubmissionDraft) =>
  invoke<SubmissionResult>('github_submit_openfpga_core', { draft });
export const openExternalUrl = (url: string) => invoke<void>('open_external_url', { url });

export const mcpServerStatus = () => invoke<McpServerStatus>('mcp_server_status');
export const mcpServerStart = (port: number, exposeLan: boolean, autoStart: boolean) =>
  invoke<McpServerStatus>('mcp_server_start', { port, exposeLan, autoStart });
export const mcpServerStop = () => invoke<McpServerStatus>('mcp_server_stop');
export const mcpServerSetAutostart = (autoStart: boolean) =>
  invoke<McpServerStatus>('mcp_server_set_autostart', { autoStart });
export const mcpClientsList = () => invoke<McpClientEntry[]>('mcp_clients_list');
export const mcpClientConfigure = (clientId: string, mode: 'http' | 'stdio' | 'remove') =>
  invoke<McpClientEntry[]>('mcp_client_configure', { clientId, mode });
export const openMacosFolderPermissions = () => invoke<void>('open_macos_folder_permissions');
export const quartusVmConfigGet = () => invoke<import('./types').VmConfigResult>('quartus_vm_config_get');
export const quartusVmConfigSave = (input: import('./types').QuartusVmSaveArgs) =>
  invoke<import('./types').VmConfigResult>('quartus_vm_config_save', { input });
export const quartusVmStatus = () => invoke<import('./types').FitStatusResult>('quartus_vm_status');
export const quartusNotifySettingsGet = () =>
  invoke<import('./types').QuartusNotifySettings>('quartus_notify_settings_get');
export const quartusNotifySettingsSet = (enabled: boolean, scope: string) =>
  invoke<import('./types').QuartusNotifySettings>('quartus_notify_settings_set', { enabled, scope });
export const quartusWidgetSettingsGet = () =>
  invoke<import('./types').QuartusWidgetSettings>('quartus_widget_settings_get');
export const quartusWidgetSettingsSet = (enabled: boolean) =>
  invoke<import('./types').QuartusWidgetSettings>('quartus_widget_settings_set', { enabled });
export const quartusNotifyPermission = () => invoke<string>('quartus_notify_permission');
export const quartusNotifyTakeFocus = () => invoke<string | null>('quartus_notify_take_focus');
export const quartusVmCancelJob = (jobId: string) =>
  invoke<import('./types').FitStatusResult>('quartus_vm_cancel_job', { jobId });
export const quartusVmReorderQueue = (jobIds: string[]) =>
  invoke<import('./types').FitStatusResult>('quartus_vm_reorder_queue', { jobIds });
export const quartusVmPauseJob = (jobId: string, resume: boolean) =>
  invoke<import('./types').FitStatusResult>('quartus_vm_pause_job', { jobId, resume });
export const quartusVmStartJobNow = (jobId: string) =>
  invoke<import('./types').FitStatusResult>('quartus_vm_start_job_now', { jobId });
export const quartusVmJobEvents = (jobId: string) =>
  invoke<import('./types').FitEventsResult>('quartus_vm_job_events', { jobId });

export const skillOverview = () => invoke<SkillOverviewDto>('skill_overview');
export const skillReadDoc = (target: string) => invoke<SkillDocContent>('skill_read_doc', { target });
export const skillSearch = (query: string, status?: string | null) =>
  invoke<SkillSearchHit[]>('skill_search', { query, status: status ?? null });
export const skillCheckUpdate = (force: boolean) =>
  invoke<SkillUpdateResult>('skill_check_update', { force });
export const skillSetAutoUpdate = (enabled: boolean) =>
  invoke<SkillOverviewDto>('skill_set_auto_update', { enabled });
export const skillSyncTarget = (targetId: string, remove: boolean) =>
  invoke<SkillSyncTarget[]>('skill_sync_target', { targetId, remove });
export const skillLearningsList = () => invoke<LearningDraft[]>('skill_learnings_list');
export const skillLearningSave = (draft: LearningDraft) =>
  invoke<LearningDraft>('skill_learning_save', { draft });
export const skillLearningDelete = (id: string) =>
  invoke<LearningDraft[]>('skill_learning_delete', { id });
export const skillLearningPreview = (draft: LearningDraft) =>
  invoke<LearningPreview>('skill_learning_preview', { draft });
export const skillLearningSubmitPr = (id: string) =>
  invoke<SkillPrResult>('skill_learning_submit_pr', { id });

export const appUpdateStatus = () => invoke<AppUpdateStatus>('app_update_status');
export const appUpdateCheck = () => invoke<AppUpdateStatus>('app_update_check');
export const appUpdateSetAutoCheck = (enabled: boolean) =>
  invoke<AppUpdateStatus>('app_update_set_auto_check', { enabled });
export const appUpdateHistory = (forceRefresh = false) =>
  invoke<AppReleaseHistoryEntry[]>('app_update_history', { forceRefresh });
export const appUpdateInstall = () => invoke<AppUpdateInstallResult>('app_update_install');
export const cliSyncStatus = () => invoke<import('./types').CliSyncStatus>('cli_sync_status');
export const cliSyncNow = () => invoke<import('./types').CliSyncStatus>('cli_sync_now');
