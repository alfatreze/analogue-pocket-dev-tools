export type ApiError = { code: number; message: string };

export type MountedCard = { path: string; name: string };

export type ConnectionKind = 'direct_usb' | 'card_reader' | 'unknown';
export type ConnectionInfo = { kind: ConnectionKind; detail: string };

export type ProgressEvent = {
  job_id: string;
  phase: string;
  done: number;
  total: number;
  current: string;
};

export type PlatformInfo = {
  id: string;
  name: string;
  category: string;
  manufacturer: string;
  year: number;
  has_image: boolean;
};

export type CoreRow = {
  id: string;
  shortname: string;
  author: string;
  version: string;
  platform: string;
  platforms: string[];
  missing: number;
  disabled: boolean;
};

export type PlatformNode = { platform: PlatformInfo; cores: CoreRow[] };

export type DisabledCore = {
  id: string;
  shortname: string;
  version: string;
  reasons: string[];
  disabled_at: number;
};

export type StateReport = { moved: number; caches_cleared: number };

export type PersistedSetting = { id: number; kind: string; value: unknown };

export type CheckSummary = {
  schema: number;
  passed: number;
  failed: number;
  profile: string;
  verdict: string;
  audio_sample_rate: number | null;
  peak_db: number | null;
  rms_db: number | null;
  first_fail_code: number | null;
  crc_ok: boolean;
};

export type TaudTest = {
  id: number;
  name: string;
  result: string;
  value: number;
  busy_permille: number | null;
  audio_full: boolean | null;
  changes_done?: number | null;
  queue_len?: number | null;
  lib_src?: boolean | null;
  skip_req_pending?: boolean | null;
};
export type TaudBuild = { firmware: string; bitstream: string; flags: number; heap_gap: number };
export type TaudCycles = {
  read_min: number | null;
  read_avg: number;
  read_max: number;
  write_min: number | null;
  write_avg: number;
  write_max: number;
};
export type TaudAudio = { late_underruns: number; audio_full: boolean; stall_ms: number; window_s: number };
export type TaudDecodeProfile = { h_pct: number; i_pct: number; s_pct: number; r_pct: number };
export type TaudDecodeSweepEntry = {
  track: number;
  speed_pct: number;
  h_pct: number;
  i_pct: number;
  s_pct: number;
  r_pct: number;
  title: string;
};
export type TaudHeap = { peak_bytes: number; heap_size: number; free_bytes: number };
export type TaudLoad = {
  busy_pct: number;
  busy_worst_pct: number;
  io_pct: number;
  secs: number;
  sub_fdct_pct: number;
  sub_hw_pct: number;
};
export type TaudLoad2 = {
  dec_pct: number;
  feed_pct: number;
  push_pct: number;
  ui_pct: number;
  wait_pct: number;
};
export type TaudInfoRow = { row: number; label: string; value: string };
export type TaudNowPlaying = {
  state: string;
  queue_pos: number;
  queue_len: number;
  title: string;
  artist: string;
  album: string;
};
export type TaudStack = { peak_bytes: number; stack_size: number; free_bytes: number };
export type TaudDecodeProfile2 = {
  d_pct: number;
  a_pct: number;
  x_pct: number;
  u_pct: number;
  t_pct: number;
  c1_pct: number;
  lpc_max_ms: number | null;
};
export type TaudInfoExport = {
  firmware: string;
  fpga_rev: string;
  window_read_cyc: number;
  free_ram: number;
  underruns: number;
  draw_stall_ms: number;
  load_ms: number;
  cpu_pct: number;
};
export type TaudMeterConfig = {
  meter_id: number;
  schema: number;
  preset: number | null;
  param_count: number;
  raw_hex: string;
};
export type TaudTraceFrame = { dt_ms: number; spec: number[]; wave: number[] };
export type TaudUnknownEntry = { tag: number; hex: string };

export type TaudEntries = {
  build: TaudBuild | null;
  memory: number[];
  sdram: TaudCycles | null;
  sdram_raw: number[];
  psram: TaudCycles | null;
  psram_raw: number[];
  cold: number[];
  time: number[];
  audio: TaudAudio | null;
  audio_raw: number[];
  library: number[];
  settings: number[];
  errors: number[];
  notes: number[];
  decode_profile: TaudDecodeProfile | null;
  decode_profile_raw: number[];
  decode_sweep: TaudDecodeSweepEntry[];
  stack: TaudStack | null;
  stack_raw: number[];
  decode_profile2: TaudDecodeProfile2 | null;
  decode_profile2_raw: number[];
  info_export: TaudInfoExport | null;
  meter_config: TaudMeterConfig | null;
  meter_trace: TaudTraceFrame[];
  heap: TaudHeap | null;
  heap_raw: number[];
  load: TaudLoad | null;
  load_raw: number[];
  load2: TaudLoad2 | null;
  load2_raw: number[];
  info_rows: TaudInfoRow[];
  now_playing: TaudNowPlaying | null;
  blit_test?: Array<{ op: string; level: number; result: string; stall_pct: number; ops_done: number }>;
  wviz_cfg?: {
    mode: string;
    preset: number | null;
    bands: number;
    ease_mode: string;
    attack: number;
    release: number;
    peak_on: boolean;
    peak_gravity: boolean;
    peak_hold_ms: number;
    peak_fall: number;
    scope_smooth: number;
    scope_trail: number;
  } | null;
  meter_sweep?: Array<{
    meter: string;
    sdram_busy_permille: number;
    draw_stall_ms: number;
    cpu_pct: number;
    late_underruns: number;
    yield_worst_growth_s: number;
    audio_full: boolean;
  }>;
  track_info?: Array<{ which: string; field: number; label: string; value: string }>;
};

export type TaudReport = {
  format: number;
  profile: string;
  tests: TaudTest[];
  entries: TaudEntries;
  unknown: TaudUnknownEntry[];
  verdict: string;
};

export type ScreenshotEntry = {
  path: string;
  filename: string;
  bytes: number;
  captured_at: string | null;
};

export type LayoutValue = { group: string; label: string; value: number; text: string };
export type LayoutView = {
  layout: 'legacy' | 'v1' | 'v2' | 'newer';
  values: LayoutValue[];
  migrated_words: [number, number][];
};

export type DiagCore = {
  id: string;
  version: string;
  date_release: string;
  platform: string;
  persist_path: string | null;
  check: CheckSummary | null;
  check_note: string | null;
  index: { tracks: number; albums: number; artists: number; playlists: number; build_id: number } | null;
  media_files: number;
  media_bytes: number;
};

export type DiagReading = {
  total_bytes: number;
  free_bytes: number;
  cores: DiagCore[];
};

export type DiagView = { reading: DiagReading; summary: string };

export type Fit = 'contain' | 'cover' | 'stretch';
export type ImageSlot = 'icon' | 'platform_banner';

export type ImageConvertPreview = {
  slot: ImageSlot;
  width: number;
  height: number;
  bin_bytes: number;
  preview_data_url: string;
};

export type BinInspectResult = {
  slot: ImageSlot;
  width: number;
  height: number;
  bin_bytes: number;
  preview_data_url: string;
};

export type BatchItemResult = {
  source_path: string;
  dest_path: string;
  ok: boolean;
  preview: ImageConvertPreview | null;
  error: string | null;
};

export type Severity = 'Error' | 'Warning' | 'Note';

export type LintFinding = {
  id: string;
  severity: Severity;
  message: string;
  rule: string;
  fix: string;
};

export type LintReport = {
  core_id: string;
  findings: LintFinding[];
  errors: number;
  warnings: number;
  notes: number;
};

export type CheckResult = { title: string; lint: LintReport; symptoms: LintFinding[] };

export type CardCheckRow = {
  id: string;
  shortname: string;
  errors: number;
  warnings: number;
  notes: number;
};

export type SchemeField = 'shortname' | 'version' | 'core_id' | 'file';

export type BuildScheme = {
  name: string;
  field: SchemeField;
  template: string;
};

export type Placement = {
  scheme: string;
  series: string;
  order: [number, number, number, number];
  pre: string | null;
};

export type BuildsConfig = {
  dir: string | null;
  builtin: BuildScheme[];
  custom: BuildScheme[];
};

export type SchemeTry = { error: string | null; placement: Placement | null };

export type InstalledCore = { id: string; shortname: string; version: string };

export type BuildEntry = {
  path: string;
  kind: 'zip' | 'folder';
  file: string;
  core_id: string;
  shortname: string;
  version: string;
  date_release: string;
  bytes: number;
  modified: number;
  placement: Placement | null;
  lint_errors: number;
  lint_warnings: number;
  error: string | null;
};

export type BuildRelation = 'not_installed' | 'same' | 'newer' | 'older' | 'different';

export type BuildRow = { entry: BuildEntry; relation: BuildRelation; older: InstalledCore[] };

export type BuildList = { dir: string; rows: BuildRow[] };

export type CarryKind = 'folder' | 'library' | 'shared';

export type CarryCandidate = {
  kind: CarryKind;
  from_id: string;
  from_name: string;
  platform: string;
  source_rel: string;
  dest_rel: string;
  files: number;
  bytes: number;
  note: string;
};

export type CarryItem = { rel: string; bytes: number; state: 'new' | 'identical' | 'different' };

export type CarryPlan = {
  id: string;
  source_rel: string;
  dest_rel: string;
  items: CarryItem[];
  new_files: number;
  identical: number;
  different: number;
  bytes_to_write: number;
  blocked: string | null;
};

export type CarryReport = {
  copied: number;
  identical: number;
  left_different: number;
  bytes_written: number;
};

export type DiffChange = 'better' | 'worse' | 'changed';
export type DiffLine = {
  kind: 'verdict' | 'test' | 'build' | 'metric';
  label: string;
  before: string;
  after: string;
  change: DiffChange;
};

export type ResultShot = {
  filename: string;
  path: string;
  captured_at: string | null;
  bytes: number;
  since_install: boolean;
  report: TaudReport | null;
  problem: string | null;
};

export type ResultRun = {
  profile: string;
  latest: string;
  previous: string | null;
  diff: DiffLine[];
  since_install: boolean;
};

export type ResultsView = {
  since: string | null;
  shots: ResultShot[];
  runs: ResultRun[];
};

export type RunResult = {
  profile: string;
  captured_at: string;
  verdict: string;
  failing: string[];
  firmware: string;
  bitstream: string;
  changes: DiffLine[];
};

export type RunNote = {
  id: string;
  card: string;
  stamp: string;
  core_id: string;
  shortname: string;
  version: string;
  package: string;
  package_sha256: string;
  bitstreams: [string, string][];
  backup_dir: string;
  files_written: number;
  text: string;
  lint_overrides: string[];
  results: RunResult[];
  results_at: string | null;
};

export type TemplateSource =
  | { kind: 'card'; card: string; id: string }
  | { kind: 'zip'; path: string }
  | { kind: 'folder'; path: string };

export type ExtraFile = { src: string; dest: string };
export type PlatformEdit = {
  id: string;
  name: string;
  category: string;
  manufacturer: string;
  year: number | null;
};

export type TemplateEdits = {
  icon_fit: Fit;
  author: string | null;
  url: string | null;
  firmware_required: string | null;
  dock_supported: boolean | null;
  link_port: boolean | null;
  sleep_supported: boolean | null;
  platform_ids: string[] | null;
  platform: PlatformEdit | null;
  banner: { path: string; fit: Fit } | null;
};

export type BuildSpec = {
  rbf: string;
  template: TemplateSource;
  shortname: string;
  version: string;
  date_release: string;
  description: string | null;
  icon_png: string | null;
  extra: ExtraFile[];
  edits: TemplateEdits;
};

export type TemplateViewData = {
  core_id: string;
  shortname: string;
  author: string;
  description: string;
  url: string;
  version: string;
  date_release: string;
  firmware_required: string;
  dock_supported: boolean | null;
  link_port: boolean | null;
  sleep_supported: boolean | null;
  platform_ids: string[];
  platform: PlatformEdit | null;
  files: [string, number][];
  icon: string | null;
  banner: string | null;
};

export type PlanFile = {
  rel: string;
  bytes: number;
  origin: 'bitstream' | 'template' | 'generated' | 'icon' | 'banner' | 'extra';
  sha256: string;
};

export type BuildPlan = {
  core_id: string;
  files: PlanFile[];
  raw_sha256: string;
  converted_sha256: string;
  bitstream_bytes: number;
  lint: LintReport;
  blocked: string | null;
};

export type BuildResult = {
  zip: string;
  record: string;
  zip_bytes: number;
  zip_sha256: string;
  plan: BuildPlan;
};

export type NextName = { scheme: string; next: string };

export type InstallPlan = {
  id: string;
  confirmation_token?: string;
  core_id: string;
  version: string;
  already_installed: boolean;
  files: number;
  asset_files: number;
  uncompressed_bytes: number;
};

export type InstallReport = {
  core_id: string;
  version: string;
  files_written: number;
  bytes_written: number;
  backup_dir: string;
};

export type RemovePlan = {
  id: string;
  core_id: string;
  files_to_remove: number;
  bytes_to_remove: number;
};

export type RemoveReport = {
  core_id: string;
  files_removed: number;
  backup_dir: string;
};

export type Prefs = {
  builds_dir: string | null;
  build_schemes: BuildScheme[];
  last_install: Record<string, string>;
  confirm_real_card: boolean;
  recent_cards: string[];
  mcp_auto_start?: boolean;
  mcp_expose_lan?: boolean;
  mcp_port?: number;
  skill_auto_update?: boolean;
  app_auto_update?: boolean;
  run_in_background?: boolean;
};

export type FrameworkMeta = {
  target_product: string;
  version_required: string;
  sleep_supported: boolean;
  dock_supported: boolean;
  dock_analog_output: boolean;
  link_port: boolean;
  cartridge_adapter: number;
};

export type CoreBitstreamEntry = {
  name: string;
  id: number;
  filename: string;
};

export type DataSlotSummary = {
  name: string;
  filename: string;
  extensions: string[];
  required: boolean;
};

export type PreviousCoreRef = {
  author: string;
  shortname: string;
  platform_id: string;
};

export type UpdatersMeta = {
  license_filename: string;
  previous: PreviousCoreRef[];
  plugins: string[];
  declare_ai: string[];
};

export type EcosystemSignals = {
  has_updaters_json: boolean;
  has_instance_packager: boolean;
  has_data_slot_md5: boolean;
  has_alternate_filenames: boolean;
  has_jotego_analogizer: boolean;
  has_standard_analogizer: boolean;
  has_display_modes: boolean;
  has_alternatives_folder: boolean;
  has_tau_compat: boolean;
};

export type PackageDocument = {
  source_core_id: string;
  author: string;
  shortname: string;
  description: string;
  url: string;
  version: string;
  date_release: string;
  platform_ids: string[];
  framework: FrameworkMeta;
  cores: CoreBitstreamEntry[];
  platform: PlatformEdit;
  info_txt: string;
  icon_preview_data_url: string | null;
  banner_preview_data_url: string | null;
  new_icon_path: string | null;
  new_icon_fit: Fit;
  new_banner_path: string | null;
  new_banner_fit: Fit;
  data_json: string | null;
  interact_json: string | null;
  video_json: string | null;
  audio_json: string | null;
  input_json: string | null;
  variants_json: string | null;
  updaters: UpdatersMeta;
  instance_packager_json: string | null;
  ecosystem: EcosystemSignals;
  assets_summary: DataSlotSummary[];
  files: [string, number][];
  new_rbf_path: string | null;
  extra_files: ExtraFile[];
};

export type PackageSaveResult = {
  zip: string;
  core_id: string;
  bytes: number;
  sha256: string;
  lint: LintReport;
  raw_bitstream_sha256?: string | null;
  converted_bitstream_sha256?: string | null;
};

export type McpRequestLog = {
  timestamp: number;
  method: string;
  tool_name: string | null;
  ok: boolean;
  detail: string;
};

export type McpToolInfo = { name: string; description: string };
export type McpResourceInfo = { uri: string; name: string; description: string };
export type McpPromptInfo = { name: string; description: string };

export type McpServerStatus = {
  running: boolean;
  host: string;
  port: number;
  url: string;
  expose_lan: boolean;
  auth_required?: boolean;
  auth_token?: string | null;
  auto_start: boolean;
  started_at: number;
  request_count: number;
  discovery_file: string;
  last_error: string | null;
  macos_folder_permissions?: boolean;
  recent_requests: McpRequestLog[];
  tools: McpToolInfo[];
  resources: McpResourceInfo[];
  prompts: McpPromptInfo[];
};

export type McpClientEntry = {
  id: string;
  name: string;
  config_path: string;
  exists: boolean;
  parent_exists: boolean;
  supports_http?: boolean;
  status: 'connected_http' | 'connected_stdio' | 'not_configured';
  configured_url: string | null;
};

export type SkillSyncMeta = {
  repo: string;
  branch: string;
  commit_sha: string;
  commit_date: string;
  commit_message: string;
  synced_at: number;
  source: string;
};

export type KbEntrySummary = {
  id: string;
  path: string;
  title: string;
  status: string;
  confidence: string;
  first_seen: string;
  last_verified: string;
  tags: string[];
  applies_to: string;
};

export type SkillDocSummary = {
  path: string;
  title: string;
  kind: 'skill' | 'reference' | 'kb';
  kb: KbEntrySummary | null;
};

export type SkillSearchHit = {
  path: string;
  title: string;
  kind: string;
  id: string | null;
  status: string | null;
  confidence: string | null;
  tags: string[];
  score: number;
  excerpt: string;
};

export type SkillOverviewData = {
  root: string;
  sync: SkillSyncMeta;
  total_docs: number;
  kb_count: number;
  docs: SkillDocSummary[];
  status_counts: Record<string, number>;
};

export type SkillSyncTarget = {
  id: string;
  name: string;
  path: string;
  installed: boolean;
  parent_exists: boolean;
};

export type LearningKind = 'new_entry' | 'evidence_update';

export type LearningDraft = {
  id: string;
  kind: LearningKind;
  target_kb_id: string | null;
  title: string;
  status: string;
  confidence: string;
  tags: string[];
  applies_to: string;
  claim: string;
  evidence: string;
  how_to_validate: string;
  sources: string[];
  created_at: number;
  created_by: string;
  pr_url: string | null;
  pr_number: number | null;
  assigned_kb_id: string | null;
  local_only?: boolean;
  project_note?: string | null;
  title_contains?: string | null;
};

export type SkillOverviewDto = {
  overview: SkillOverviewData;
  auto_update: boolean;
  skill_url: string;
  learnings: LearningDraft[];
  installed_targets: SkillSyncTarget[];
};

export type SkillDocContent = { path: string; content: string };

export type SkillUpdateResult = {
  updated: boolean;
  commit_sha: string;
  commit_message: string;
  overview: SkillOverviewDto;
};

export type LearningPreview = {
  filename: string;
  markdown: string;
  duplicates: SkillSearchHit[];
};

export type SkillPrResult = {
  pr_number: number;
  html_url: string;
  branch: string;
  kb_id: string;
  learning: LearningDraft;
};

export type SubmissionDraft = {
  repository: string;
  title: string;
  asset_filter: string | null;
  content_path: string | null;
};

export type FormattedSubmission = {
  repository: string;
  issue_title: string;
  issue_body: string;
  browser_url: string;
};

export type OAuthClientIdSource = 'explicit' | 'env' | 'saved' | 'builtin' | 'none';

export type GitHubAuthStatus = {
  connected: boolean;
  method: 'gh_cli' | 'pat' | 'device_oauth' | 'none';
  login: string;
  name: string;
  avatar_url: string;
  gh_cli_available: boolean;
  oauth_configured: boolean;
  oauth_source: OAuthClientIdSource;
  oauth_client_id_hint: string;
};

export type DeviceFlowStart = {
  user_code: string;
  verification_uri: string;
  device_code: string;
  expires_in: number;
  interval: number;
  client_id_used: string;
};

export type DevicePollResponse = {
  status: 'pending' | 'slow_down' | 'authorized';
  interval: number;
  auth: GitHubAuthStatus | null;
};

export type RepoVerifyResult = {
  repository: string;
  default_branch: string;
  is_private: boolean;
  latest_release_tag: string | null;
  matched_assets: string[];
  content_path_found: boolean | null;
  notes: string[];
};

export type SubmissionResult = {
  issue_number: number;
  html_url: string;
  title: string;
  submitted_as: string;
};

export type AppUpdateStatus = {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  auto_check: boolean;
  release_url: string;
  release_title: string;
  release_notes: string;
  published_at: string;
  asset_name: string | null;
  asset_size: number | null;
  can_install_in_place: boolean;
  checked_at: number;
  error: string | null;
};

export type AppUpdateProgress = {
  stage: string;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
  message: string;
};

export type AppUpdateInstallResult = {
  installed_in_place: boolean;
  relaunching: boolean;
  downloaded_path: string | null;
  message: string;
};

export type AppReleaseHistoryEntry = {
  tag_name: string;
  version: string;
  title: string;
  notes: string;
  html_url: string;
  published_at: string;
  prerelease: boolean;
  is_current: boolean;
  is_newer: boolean;
};

export type QuartusVmConfig = {
  host: string | null;
  port: number | null;
  identity_file: string | null;
  remote_base_dir: string | null;
  quartus_bin_dir: string | null;
  lock_file: string | null;
  jobs_dir: string | null;
  sync_excludes: string[];
  /** Fixed cap on concurrent fits; null sizes it from the VM's cores and memory. */
  max_concurrent?: number | null;
  /** Estimated peak memory of one fit in MB (default 6144). */
  mem_per_fit_mb?: number | null;
  mem_reserve_mb?: number | null;
  cores_per_fit?: number | null;
};

/** What the VM could take on now: fits running vs allowed, free memory and the next fit's outlook. */
export type CapacityStatus = {
  max_concurrent: number;
  auto_max_concurrent: number;
  max_is_configured: boolean;
  running: number;
  running_own: number;
  running_external: number;
  queued: number;
  cpu_cores: number;
  mem_total_mb: number | null;
  mem_available_mb: number | null;
  mem_per_fit_mb: number;
  mem_reserve_mb: number;
  mem_committed_mb: number;
  can_start: boolean;
  reason: string | null;
};

export type VmProbeResult = {
  reachable: boolean;
  uname: string | null;
  has_flock: boolean;
  has_rsync: boolean;
  quartus_sh_path: string | null;
  quartus_version: string | null;
  error: string | null;
};

export type VmConfigResult = {
  config_path: string;
  config: QuartusVmConfig;
  probe?: VmProbeResult | null;
};

export type FitJobSummary = {
  job_id: string;
  state: string;
  label: string | null;
  agent?: string | null;
  project_name?: string | null;
  git_branch?: string | null;
  remote_dir: string | null;
  queued_at: string | null;
  started_at: string | null;
  finished_at: string | null;
  exit_code: number | null;
  /** Paused now: a queued job held out of the line, or a running one frozen. */
  paused?: boolean;
  /** Total seconds spent paused (including the current pause). */
  paused_secs?: number;
  /** Position set by drag and drop / `quartus-fit reorder` (1 = next in line). */
  queue_rank?: number;
  /** The job's own script understands Hold and queue order (older queued jobs ignore both). */
  queue_ctl?: boolean;
};

export type VmProcessInfo = {
  pid: number;
  user: string;
  cpu_percent: number;
  mem_percent: number;
  elapsed: string;
  command: string;
  source: 'apdt' | 'external' | string;
  job_id?: string | null;
  job_label?: string | null;
};

export type VmFolderUsage = {
  path: string;
  name: string;
  size_kb: number;
};

export type VmResources = {
  cpu_cores?: number | null;
  load_1m?: number | null;
  load_5m?: number | null;
  load_15m?: number | null;
  mem_total_mb?: number | null;
  mem_used_mb?: number | null;
  mem_available_mb?: number | null;
  swap_total_mb?: number | null;
  swap_used_mb?: number | null;
  disk_mount?: string | null;
  disk_path?: string | null;
  disk_total_kb?: number | null;
  disk_used_kb?: number | null;
  disk_avail_kb?: number | null;
  disk_used_percent?: number | null;
  folders?: VmFolderUsage[];
};

export type FitPhaseInfo = {
  id: string;
  label: string;
  state: 'done' | 'running' | 'pending' | 'failed' | 'skipped' | string;
  elapsed?: string | null;
  elapsed_secs?: number | null;
  avg_processors?: string | null;
  peak_memory?: string | null;
  detail?: string | null;
};

export type FitDetailItem = {
  label: string;
  value: string;
};

export type ActiveFitSummary = {
  source: 'apdt' | 'external' | string;
  items_label?: string | null;
  items_done?: number | null;
  items_total?: number | null;
  waiting_on?: string | null;
  job_id?: string | null;
  label?: string | null;
  agent?: string | null;
  project_name?: string | null;
  git_branch?: string | null;
  project?: string | null;
  revision?: string | null;
  owner: string;
  remote_dir?: string | null;
  state: string;
  current_phase?: string | null;
  current_phase_label?: string | null;
  current_step?: string | null;
  total_elapsed?: string | null;
  total_elapsed_secs?: number | null;
  total_cpu_percent: number;
  total_mem_percent: number;
  process_count: number;
  started_at?: string | null;
  phases: FitPhaseInfo[];
  details?: FitDetailItem[];
  log_tail?: string[];
  pids?: number[];
};

export type FitStatusResult = {
  host: string;
  vm_busy: boolean;
  lock_busy: boolean;
  lock_holder: string | null;
  capacity?: CapacityStatus | null;
  external_quartus_procs?: string[];
  active_processes?: VmProcessInfo[];
  active_fits?: ActiveFitSummary[];
  resources?: VmResources | null;
  job?: FitJobSummary | null;
  log_tail: string[];
  recent_jobs?: FitJobSummary[];
  /** Duration estimates (always labelled `est`) for queued/running jobs, keyed by job id. */
  eta_by_job?: Record<string, FitEta>;
  /** Single-job status only: batch progress from opt-in APDT_ITEM markers. */
  items?: FitItemsProgress | null;
};

export type FitEvent = {
  kind: string;
  ts: string;
  msg?: string;
  severity?: string;
  data?: Record<string, unknown>;
};

export type FitEventsResult = {
  events: FitEvent[];
  terminal?: boolean;
};

export type FitEta = {
  finish_at: string;
  remaining_secs: number;
  basis: string;
  label: 'est' | string;
};

export type FitItemsProgress = {
  total: number | null;
  started: number;
  done: number;
  failed: number;
  running: string[];
};

export type QuartusNotifySettings = {
  enabled: boolean;
  scope: 'mine' | 'all' | string;
  poll_secs: number;
  last_error: string | null;
};

export type QuartusWidgetSettings = {
  available: boolean;
  enabled: boolean;
  snapshot_path: string;
};

export type QuartusVmSaveArgs = {
  config: QuartusVmConfig;
  test?: boolean;
  clear?: boolean;
};

export type CliSyncStatus = {
  app_version: string;
  bundled_available: boolean;
  bundled_path: string | null;
  primary_path: string | null;
  installed_paths: string[];
  installed_version: string | null;
  in_sync: boolean;
  auto_synced_on_launch: boolean;
  error: string | null;
  path_copies: CliPathCopy[];
  path_mismatch: boolean;
  path_first_mismatch: string | null;
};

export type CliPathCopy = {
  path: string;
  first: boolean;
  matches_bundled: boolean;
  version: string | null;
};
