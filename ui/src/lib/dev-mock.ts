// Browser dev/Playwright mock for Analogue Pocket Dev Tools when running outside Tauri.

const MOCK_PREVIEW_PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACQAAAAkCAYAAADhAJiYAAAARklEQVR42u3OMQEAAAgDINc/9K3hYQcSIJp0Z2ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZg8e9wAk9WqfLAAAAABJRU5ErkJggg==';

let buildsDir: string | null = '/tmp/pocket-builds';
let cardRoleState: 'real' | 'test' = 'test';
let confirmReal = true;
let mockOauthClientId = 'Ov23liAPDT_MOCK_CID';
let mockPollCount = 0;
let mockMcpRunning = true;
let mockMcpPort = 41737;
let mockMcpExposeLan = false;
let mockMcpAutoStart = true;
let mockRunInBackground = true;
let mockAppAutoUpdate = true;
const mockMcpClients = [
  { id: 'antigravity', name: 'Antigravity', config_path: '/Users/dev/.gemini/antigravity/mcp_config.json', exists: true, parent_exists: true, supports_http: true, status: 'not_configured', configured_url: null as string | null },
  { id: 'claude-desktop', name: 'Claude Desktop', config_path: '/Users/dev/Library/Application Support/Claude/claude_desktop_config.json', exists: false, parent_exists: true, supports_http: false, status: 'not_configured', configured_url: null as string | null },
  { id: 'cursor', name: 'Cursor', config_path: '/Users/dev/.cursor/mcp.json', exists: false, parent_exists: false, supports_http: true, status: 'not_configured', configured_url: null as string | null },
];
let mockSkillAutoUpdate = true;
let mockSkillSha = 'a1b2c3d4e5f60123456789';
let mockSkillSource = 'seed';
const mockSkillDocs = [
  { path: 'SKILL.md', title: 'SKILL.md — Main Reference & Rules', kind: 'skill', kb: null },
  { path: 'references/json-files.md', title: 'JSON Configuration Files Reference', kind: 'reference', kb: null },
  {
    path: 'references/knowledge-base/entries/KB-079-interact-json-silently-caps-at-16-shown-ui-entries.md',
    title: 'interact.json silently caps at 16 shown UI entries',
    kind: 'kb',
    kb: {
      id: 'KB-079',
      path: 'references/knowledge-base/entries/KB-079-interact-json-silently-caps-at-16-shown-ui-entries.md',
      title: 'interact.json silently caps at 16 shown UI entries',
      status: 'hardware-validated',
      confidence: 'high',
      first_seen: '2026-09-30',
      last_verified: '2026-09-30',
      tags: ['interact-json', 'ui-limit'],
      applies_to: 'Analogue Pocket firmware 1.1+',
    },
  },
];
const mockSkillBodies: Record<string, string> = {
  'SKILL.md': '# Analogue Pocket openFPGA development\n\nBundled skill reference ready for MCP and local agents.',
  'references/json-files.md': '# JSON Files\n\ncore.json, data.json, interact.json, video.json, audio.json, input.json, variants.json.',
  'references/knowledge-base/entries/KB-079-interact-json-silently-caps-at-16-shown-ui-entries.md':
    '---\nid: KB-079\ntitle: interact.json silently caps at 16 shown UI entries\nstatus: hardware-validated\nconfidence: high\n---\n\n## Claim\n\nAnalogue Pocket silently caps Interact UI variables.',
  'KB-079': '---\nid: KB-079\ntitle: interact.json silently caps at 16 shown UI entries\nstatus: hardware-validated\nconfidence: high\n---\n\n## Claim\n\nAnalogue Pocket silently caps Interact UI variables.',
};
const mockSkillTargets = [
  { id: 'antigravity', name: 'Antigravity Skills', path: '/Users/dev/.gemini/antigravity/skills/analogue-pocket-dev', installed: false, parent_exists: true },
  { id: 'claude-code', name: 'Claude Code Skills', path: '/Users/dev/.claude/skills/analogue-pocket-dev', installed: false, parent_exists: false },
];
let mockLearnings: Array<Record<string, unknown>> = [
  {
    id: 'learn-1796140000-agent-finding',
    kind: 'new_entry',
    target_kb_id: null,
    title: 'TPG pixel grid captures Player Info rows identically to QR mode',
    status: 'hardware-validated',
    confidence: 'high',
    tags: ['tpg', 'diagnostics'],
    applies_to: 'Analogue Pocket 2.x',
    claim: 'Lossless RGB565 screenshot grids preserve tag 26 info_rows and tag 27 now_playing.',
    evidence: 'Verified against 20261201_114847.png capture.',
    how_to_validate: 'Capture a screenshot from Player 2 Report and decode via apdt report-code.',
    sources: ['first-hand hardware capture'],
    created_at: 1796140000,
    created_by: 'mcp-agent',
    pr_url: null,
    pr_number: null,
    assigned_kb_id: null,
  },
];
const mockSkillOverviewDto = () => ({
  overview: {
    root: '/Users/dev/Library/Application Support/com.alfatreze.analogue-pocket-dev-tools/skills/analogue-pocket-dev',
    sync: {
      repo: 'alfatreze/analogue-pocket-dev-skill',
      branch: 'main',
      commit_sha: mockSkillSha,
      commit_date: '2026-11-26T12:53:23Z',
      commit_message: 'Add KB-260 macOS SDKROOT finding',
      synced_at: 1796144000,
      source: mockSkillSource,
    },
    total_docs: mockSkillDocs.length,
    kb_count: 1,
    docs: mockSkillDocs,
    status_counts: { 'hardware-validated': 1 },
  },
  auto_update: mockSkillAutoUpdate,
  skill_url: `http://127.0.0.1:${mockMcpPort}/skill/SKILL.md`,
  learnings: [...mockLearnings],
  installed_targets: mockSkillTargets.map((t) => ({ ...t })),
});
const EMPTY_ENTRIES = {
  build: null,
  memory: [],
  sdram: null,
  sdram_raw: [],
  psram: null,
  psram_raw: [],
  cold: [],
  time: [],
  audio: null,
  audio_raw: [],
  library: [],
  settings: [],
  errors: [],
  notes: [],
  decode_profile: null,
  decode_profile_raw: [],
  decode_sweep: [],
  stack: null,
  stack_raw: [],
  decode_profile2: null,
  decode_profile2_raw: [],
  info_export: null,
  meter_config: null,
  meter_trace: [],
  heap: null,
  heap_raw: [],
  load: null,
  load_raw: [],
  load2: null,
  load2_raw: [],
  info_rows: [],
  now_playing: null,
};
const MOCK_PLAYER_REPORT = {
  format: 1,
  profile: 'none',
  tests: [],
  verdict: 'no result',
  unknown: [],
  entries: {
    ...EMPTY_ENTRIES,
    build: { firmware: '0.9.4', bitstream: 'A1B2C3D4', flags: 0, heap_gap: 18432 },
    now_playing: { state: 'playing', queue_pos: 3, queue_len: 12, title: 'Sunset Bridge.flac', artist: 'Tau Test', album: 'QA Suite' },
    info_rows: [
      { row: 0, label: 'Codec', value: 'FLAC 44.1 kHz / 16-bit' },
      { row: 1, label: 'SDRAM', value: '18 avg / 26 max cyc' },
    ],
    load: { busy_pct: 24, busy_worst_pct: 31, io_pct: 4, secs: 15, sub_fdct_pct: 0, sub_hw_pct: 0 },
  },
};
const mockMcpStatus = () => ({
  running: mockMcpRunning,
  host: mockMcpExposeLan ? '0.0.0.0' : '127.0.0.1',
  port: mockMcpPort,
  url: `http://127.0.0.1:${mockMcpPort}/mcp`,
  expose_lan: mockMcpExposeLan,
  auth_required: mockMcpExposeLan,
  auth_token: mockMcpExposeLan ? 'mock-lan-bearer-token-0123456789abcdef' : null,
  auto_start: mockMcpAutoStart,
  started_at: mockMcpRunning ? 1796144000 : 0,
  request_count: mockMcpRunning ? 2 : 0,
  discovery_file: '/Users/dev/Library/Application Support/com.alfatreze.analogue-pocket-dev-tools/mcp-server.json',
  last_error: null,
  macos_folder_permissions: true,
  recent_requests: mockMcpRunning
    ? [
        { timestamp: 1796144002, method: 'tools/list', tool_name: null, ok: true, detail: 'ok' },
        { timestamp: 1796144001, method: 'initialize', tool_name: null, ok: true, detail: 'ok' },
      ]
    : [],
  tools: [
    { name: 'pocket_package_open', description: 'Open and inspect an Analogue Pocket package' },
    { name: 'pocket_reverse_bitstream', description: 'Convert raw Quartus .rbf to bit-reversed .rbf_r' },
    { name: 'pocket_lint_package', description: 'Run Pocket pre-flight checks' },
  ],
  resources: [
    { uri: 'apdt://specs/pocket-limits', name: 'Pocket Hardware & Package Limits', description: 'Hardware & FAT32 constraints' },
  ],
  prompts: [
    { name: 'build-and-lint-core', description: 'Convert a raw Quartus .rbf bitstream and assemble a package' },
  ],
});
let mockGhAuth = {
  connected: true,
  method: 'gh_cli',
  login: 'developer',
  name: 'Pocket Developer',
  avatar_url: '',
  gh_cli_available: true,
  oauth_configured: true,
  oauth_source: 'saved',
  oauth_client_id_hint: 'Ov23…_CID',
};

export function installDevMock(): void {
  const w = window as unknown as {
    __TAURI_INTERNALS__?: Record<string, unknown>;
    __TAURI_EVENT_PLUGIN_INTERNALS__?: Record<string, unknown>;
  };
  if (w.__TAURI_INTERNALS__) return;
  // `unlisten()` from @tauri-apps/api/event calls this when a view stops listening.
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };

  w.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      switch (cmd) {
        case 'ui_painted':
          return null;
        case 'get_prefs':
          return {
            builds_dir: buildsDir,
            build_schemes: [],
            last_install: {},
            confirm_real_card: confirmReal,
            mcp_auto_start: mockMcpAutoStart,
            mcp_expose_lan: mockMcpExposeLan,
            mcp_port: mockMcpPort,
            skill_auto_update: mockSkillAutoUpdate,
            app_auto_update: mockAppAutoUpdate,
            run_in_background: mockRunInBackground,
            recent_cards: ['/Volumes/POCKET_DEV'],
          };
        case 'set_run_in_background':
          mockRunInBackground = Boolean(args.enabled);
          return mockRunInBackground;
        case 'hide_to_background':
          return null;
        case 'remember_recent_card':
          return [String(args.card || '/Volumes/POCKET_DEV')];
        case 'mounted_cards':
          return [{ path: '/Volumes/POCKET_DEV', name: 'POCKET_DEV' }];
        case 'platform_tree':
          return [
            {
              platform: {
                id: 'gba',
                name: 'Game Boy Advance',
                category: 'Handheld',
                manufacturer: 'Nintendo',
                year: 2001,
                has_image: true,
              },
              cores: [
                {
                  id: 'spiritualized.GBA',
                  shortname: 'GBA',
                  author: 'spiritualized',
                  version: '1.2.0',
                  platform: 'gba',
                  platforms: ['gba'],
                  missing: 0,
                  disabled: false,
                },
              ],
            },
          ];
        case 'disabled_cores':
          return [];
        case 'card_role':
          return cardRoleState;
        case 'set_card_role':
          cardRoleState = args.test ? 'test' : 'real';
          return cardRoleState;
        case 'set_confirm_real_card':
          confirmReal = Boolean(args.confirm);
          return null;
        case 'pocket_image_read_data_url':
          return MOCK_PREVIEW_PNG;
        case 'pocket_image_convert_data_url': {
          const isIcon = args.slot === 'icon';
          return {
            slot: isIcon ? 'icon' : 'platform_banner',
            width: isIcon ? 36 : 521,
            height: isIcon ? 36 : 165,
            bin_bytes: isIcon ? 2592 : 171930,
            preview_data_url: MOCK_PREVIEW_PNG,
          };
        }
        case 'pocket_image_save_png':
          return args.destPath;
        case 'pocket_image_preview':
        case 'pocket_image_convert': {
          const isIcon = args.slot === 'icon';
          return {
            slot: isIcon ? 'icon' : 'platform_banner',
            width: isIcon ? 36 : 521,
            height: isIcon ? 36 : 165,
            bin_bytes: isIcon ? 2592 : 171930,
            preview_data_url: MOCK_PREVIEW_PNG,
          };
        }
        case 'pocket_image_batch_convert': {
          const sources = (args.sources as string[]) ?? [];
          const isIcon = args.slot === 'icon';
          return sources.map((src) => ({
            source_path: src,
            dest_path: `${args.destDir}/${src.split('/').pop()}.bin`,
            ok: true,
            preview: {
              slot: isIcon ? 'icon' : 'platform_banner',
              width: isIcon ? 36 : 521,
              height: isIcon ? 36 : 165,
              bin_bytes: isIcon ? 2592 : 171930,
              preview_data_url: MOCK_PREVIEW_PNG,
            },
            error: null,
          }));
        }
        case 'pocket_bin_inspect':
        case 'pocket_bin_export_png':
          return {
            slot: 'icon',
            width: 36,
            height: 36,
            bin_bytes: 2592,
            preview_data_url: MOCK_PREVIEW_PNG,
          };
        case 'builds_config':
          return {
            dir: buildsDir,
            builtin: [{ name: 'Dev build', field: 'shortname', template: '{series} DEV {n}' }],
            custom: [],
          };
        case 'set_builds_config':
          buildsDir = (args.dir as string | null) ?? null;
          return {
            dir: buildsDir,
            builtin: [{ name: 'Dev build', field: 'shortname', template: '{series} DEV {n}' }],
            custom: args.custom ?? [],
          };
        case 'builds_list':
          return {
            dir: buildsDir ?? '',
            rows: [],
          };
        case 'check_card':
          return [
            {
              core_id: 'spiritualized.GBA',
              shortname: 'GBA',
              version: '1.2.0',
              errors: 0,
              warnings: 0,
              notes: 1,
              in_menu: true,
              findings: [],
            },
          ];
        case 'results_scan':
          return { since: null, shots: [], runs: [] };
        case 'run_notes_list':
          return [];
        case 'list_screenshots':
          return [
            { path: '/Volumes/POCKET_DEV/Memories/Screenshots/20261201_114847.png', filename: '20261201_114847.png', bytes: 24512, captured_at: '2026-12-01T11:48:47' },
          ];
        case 'read_qr_report':
          return MOCK_PLAYER_REPORT;
        case 'read_image_data_url':
          return MOCK_PREVIEW_PNG;
        case 'diag_read':
          return {
            reading: { total_bytes: 64_000_000_000, free_bytes: 42_000_000_000, cores: [] },
            summary: '# Analogue Pocket Diagnostics\n\n- Card: `/Volumes/POCKET_DEV`\n- Cores inspected: 1\n',
          };
        case 'pkg_editor_open':
          return {
            source_core_id: 'developer.ExampleCore',
            author: 'developer',
            shortname: 'ExampleCore',
            description: 'Clean openFPGA core build for Analogue Pocket',
            url: 'https://github.com/developer/openfpga-example',
            version: '1.0.0',
            date_release: '2026-12-01',
            platform_ids: ['gba'],
            framework: {
              target_product: 'Analogue Pocket',
              version_required: '1.1',
              sleep_supported: true,
              dock_supported: true,
              dock_analog_output: false,
              link_port: false,
              cartridge_adapter: -1,
            },
            cores: [{ name: 'default', id: 0, filename: 'bitstream.rbf_r' }],
            platform: {
              id: 'gba',
              name: 'Game Boy Advance',
              category: 'Handheld',
              manufacturer: 'Nintendo',
              year: 2001,
            },
            info_txt: 'Place BIOS files in Assets/gba/common/.',
            icon_preview_data_url: MOCK_PREVIEW_PNG,
            banner_preview_data_url: MOCK_PREVIEW_PNG,
            new_icon_path: null,
            new_icon_fit: 'contain',
            new_banner_path: null,
            new_banner_fit: 'contain',
            data_json: JSON.stringify({
              data: {
                magic: 'APF_VER_1',
                data_slots: [
                  { name: 'ROM', id: 0, filename: '', extensions: ['gba'], required: true },
                  { name: 'GBA BIOS', id: 1, filename: 'gba_bios.bin', extensions: ['bin'], required: true },
                ],
              },
            }, null, 2),
            interact_json: JSON.stringify({ interact: { magic: 'APF_VER_1', variables: [] } }, null, 2),
            video_json: JSON.stringify({ video: { magic: 'APF_VER_1' } }, null, 2),
            audio_json: JSON.stringify({ audio: { magic: 'APF_VER_1' } }, null, 2),
            input_json: JSON.stringify({ input: { magic: 'APF_VER_1' } }, null, 2),
            variants_json: JSON.stringify({ variants: { magic: 'APF_VER_1', variant_list: [] } }, null, 2),
            updaters: {
              license_filename: '',
              previous: [],
              plugins: [],
              declare_ai: [],
            },
            instance_packager_json: null,
            ecosystem: {
              has_updaters_json: false,
              has_instance_packager: false,
              has_data_slot_md5: false,
              has_alternate_filenames: false,
              has_jotego_analogizer: false,
              has_standard_analogizer: false,
              has_display_modes: false,
              has_alternatives_folder: false,
              has_tau_compat: false,
            },
            assets_summary: [
              { name: 'ROM', filename: '', extensions: ['gba'], required: true },
              { name: 'GBA BIOS', filename: 'gba_bios.bin', extensions: ['bin'], required: true },
            ],
            files: [
              ['Cores/developer.ExampleCore/core.json', 890],
              ['Cores/developer.ExampleCore/data.json', 320],
              ['Cores/developer.ExampleCore/variants.json', 64],
              ['Cores/developer.ExampleCore/bitstream.rbf_r', 2_400_000],
              ['Platforms/gba.json', 140],
            ],
            new_rbf_path: null,
            extra_files: [],
          };
        case 'pkg_editor_save_zip':
        case 'pkg_editor_save_to_builds': {
          const edits = (args.edits as { author?: string; shortname?: string; version?: string; new_rbf_path?: string }) ?? {};
          const coreId = `${edits.author || 'developer'}.${edits.shortname || 'ExampleCore'}`;
          const destZip =
            cmd === 'pkg_editor_save_to_builds'
              ? `${buildsDir || '/tmp/pocket-builds'}/${coreId}_${edits.version || '1.0.0'}.zip`
              : String(args.destZip || `/tmp/${coreId}.zip`);
          return {
            zip: destZip,
            core_id: coreId,
            bytes: 1_240_500,
            sha256: 'a'.repeat(64),
            lint: { core_id: coreId, findings: [], errors: 0, warnings: 0, notes: 0 },
            raw_bitstream_sha256: edits.new_rbf_path ? 'b'.repeat(64) : null,
            converted_bitstream_sha256: edits.new_rbf_path ? 'c'.repeat(64) : null,
          };
        }
        case 'builder_next_name': {
          const field = String(args.field || 'version');
          const txt = String(args.text || '1.0.0');
          if (field === 'version') return { scheme: 'SemVer', next: `${txt.split('.').slice(0, 2).join('.') || '1.0'}.${(Number(txt.split('.')[2]) || 0) + 1}` };
          return { scheme: 'Dev build', next: `${txt} 2` };
        }
        case 'pkg_editor_preview_icon':
          return { slot: 'icon', width: 36, height: 36, bin_bytes: 2592, preview_data_url: MOCK_PREVIEW_PNG };
        case 'pkg_editor_preview_banner':
          return { slot: 'platform_banner', width: 521, height: 165, bin_bytes: 171930, preview_data_url: MOCK_PREVIEW_PNG };
        case 'openfpga_prefilled_url': {
          const d = (args.draft as { repository?: string; title?: string; asset_filter?: string; content_path?: string }) ?? {};
          const repo = String(d.repository || 'developer/openfpga-example')
            .replace(/^https?:\/\/github\.com\//, '')
            .replace(/\/$/, '');
          const title = `[New Core]: ${d.title || repo}`;
          const body = `### GitHub Repository\n\n${repo}\n\n### Asset Filter\n\n${d.asset_filter || '_No response_'}\n\n### Path\n\n${d.content_path || '_No response_'}\n`;
          return {
            repository: repo,
            issue_title: title,
            issue_body: body,
            browser_url: `https://github.com/openfpga-library/analogue-pocket/issues/new?template=new-core.yml&title=${encodeURIComponent(title)}&repository=${encodeURIComponent(repo)}`,
          };
        }
        case 'github_auth_status':
          return { ...mockGhAuth };
        case 'github_save_oauth_client_id': {
          const cid = typeof args.clientId === 'string' ? args.clientId.trim() : '';
          mockOauthClientId = cid;
          mockGhAuth = {
            ...mockGhAuth,
            oauth_configured: cid.length > 0,
            oauth_source: cid.length > 0 ? 'saved' : 'none',
            oauth_client_id_hint: cid.length > 8 ? `${cid.slice(0, 4)}…${cid.slice(-4)}` : cid,
          };
          return { ...mockGhAuth };
        }
        case 'github_device_start': {
          const explicit = typeof args.clientId === 'string' ? args.clientId.trim() : '';
          const used = explicit || mockOauthClientId;
          if (!used) {
            throw new Error('No GitHub OAuth App Client ID configured yet.');
          }
          mockPollCount = 0;
          return {
            user_code: 'APDT-7429',
            verification_uri: 'https://github.com/login/device',
            device_code: 'devcode_apdt_mock',
            expires_in: 900,
            interval: 1,
            client_id_used: used,
          };
        }
        case 'github_device_poll': {
          mockPollCount += 1;
          if (mockPollCount < 2) {
            return { status: 'pending', interval: 1, auth: null };
          }
          mockGhAuth = {
            ...mockGhAuth,
            connected: true,
            method: 'device_oauth',
            login: 'oauth-dev',
            name: 'OAuth Developer',
            avatar_url: '',
          };
          return { status: 'authorized', interval: 1, auth: { ...mockGhAuth } };
        }
        case 'github_connect_pat':
          mockGhAuth = {
            ...mockGhAuth,
            connected: true,
            method: 'pat',
            login: 'pat-user',
            name: 'PAT User',
            avatar_url: '',
          };
          return { ...mockGhAuth };
        case 'github_disconnect':
          mockGhAuth = {
            ...mockGhAuth,
            connected: false,
            method: 'none',
            login: '',
            name: '',
            avatar_url: '',
          };
          return { ...mockGhAuth };
        case 'github_verify_submission_repo':
          return {
            repository: String(args.repository || 'developer/openfpga-example'),
            default_branch: 'main',
            is_private: false,
            latest_release_tag: 'v1.0.0',
            matched_assets: ['developer.ExampleCore_1.0.0.zip'],
            content_path_found: null,
            notes: [],
          };
        case 'github_submit_openfpga_core': {
          const d = (args.draft as { title?: string }) ?? {};
          return {
            issue_number: 4242,
            html_url: 'https://github.com/openfpga-library/analogue-pocket/issues/4242',
            title: `[New Core]: ${d.title || 'ExampleCore'}`,
            submitted_as: mockGhAuth.login || 'developer',
          };
        }
        case 'mcp_server_status':
          return mockMcpStatus();
        case 'mcp_server_start':
          mockMcpPort = Number(args.port) || 41737;
          mockMcpExposeLan = Boolean(args.exposeLan);
          mockMcpAutoStart = Boolean(args.autoStart);
          mockMcpRunning = true;
          return mockMcpStatus();
        case 'mcp_server_stop':
          mockMcpRunning = false;
          return mockMcpStatus();
        case 'mcp_server_set_autostart':
          mockMcpAutoStart = Boolean(args.autoStart);
          return mockMcpStatus();
        case 'mcp_clients_list':
          return mockMcpClients.map((c) => ({ ...c }));
        case 'open_macos_folder_permissions':
          return null;
        case 'cli_sync_status':
        case 'cli_sync_now':
          return {
            app_version: '0.3.2',
            bundled_available: true,
            bundled_path: '/Applications/Analogue Pocket Dev Tools.app/Contents/MacOS/apdt',
            primary_path: '/Users/dev/.cargo/bin/apdt',
            installed_paths: ['/Users/dev/.cargo/bin/apdt'],
            installed_version: '0.3.2',
            in_sync: true,
            auto_synced_on_launch: true,
            error: null,
            path_copies: [
              { path: '/Users/dev/.cargo/bin/apdt', first: true, matches_bundled: true, version: '0.3.2' },
            ],
            path_mismatch: false,
            path_first_mismatch: null,
          };
        case 'quartus_vm_config_get':
          return {
            config_path: '~/.config/analogue-pocket-dev-tools/quartus_vm.json',
            config: {
              host: 'taualpha@127.0.0.1',
              port: 2222,
              identity_file: '~/.ssh/id_ed25519',
              remote_base_dir: '/home/taualpha/fpga-builds',
              quartus_bin_dir: null,
              lock_file: '/tmp/apdt-quartus-fit.lock',
              jobs_dir: '/tmp/apdt-quartus-jobs',
              sync_excludes: [],
              max_concurrent: null,
              mem_per_fit_mb: null,
              mem_reserve_mb: null,
              cores_per_fit: null,
            },
            probe: null,
          };
        case 'quartus_vm_config_save': {
          const inp = (args.input as Record<string, unknown>) ?? {};
          const clear = Boolean(inp.clear);
          const test = Boolean(inp.test);
          const cfg = clear
            ? {
                host: null,
                port: null,
                identity_file: null,
                remote_base_dir: null,
                quartus_bin_dir: null,
                lock_file: null,
                jobs_dir: null,
                sync_excludes: [],
              }
            : (inp.config as Record<string, unknown>);
          return {
            config_path: '~/.config/analogue-pocket-dev-tools/quartus_vm.json',
            config: cfg,
            probe: test
              ? {
                  reachable: true,
                  uname: 'Linux 6.8 aarch64',
                  has_flock: true,
                  has_rsync: true,
                  quartus_sh_path: '/opt/intelFPGA/quartus/bin/quartus_sh',
                  quartus_version: '22.1std',
                  error: null,
                }
              : null,
          };
        }
        case 'quartus_notify_settings_get':
        case 'quartus_notify_settings_set':
          return { enabled: Boolean(args.enabled), scope: (args.scope as string) ?? 'mine', poll_secs: 60, last_error: null };
        case 'quartus_widget_settings_get':
        case 'quartus_widget_settings_set':
          return {
            available: true,
            enabled: cmd === 'quartus_widget_settings_set' ? Boolean(args.enabled) : false,
            snapshot_path: '~/Library/Application Support/com.alfatreze.analogue-pocket-dev-tools/widget-snapshot.json',
          };
        case 'quartus_notify_permission':
          return 'granted';
        case 'quartus_notify_take_focus':
          return null;
        case 'quartus_vm_status':
          return {
            host: 'taualpha@127.0.0.1',
            vm_busy: true,
            lock_busy: false,
            lock_holder: 'fit-1796220100-gpu_int5_l1n_area90 gpu_int5_l1n_area90 2026-12-03T11:34:00Z 205422',
            capacity: {
              max_concurrent: 4,
              auto_max_concurrent: 4,
              max_is_configured: false,
              running: 3,
              running_own: 1,
              running_external: 2,
              queued: 0,
              cpu_cores: 16,
              mem_total_mb: 32768,
              mem_available_mb: 14336,
              mem_per_fit_mb: 6144,
              mem_reserve_mb: 3276,
              mem_committed_mb: 4096,
              can_start: true,
              reason: null,
            },
            external_quartus_procs: [
              '205422 quartus_sh --flow compile probe.qpf -c probe',
              '258692 quartus_sta --ipc_flow=15 --ipc_mode --smart probe -c probe',
              '5012 quartus_map spectrumdeck-m0-map',
            ],
            active_processes: [
              {
                pid: 205422,
                user: 'taualpha',
                cpu_percent: 0.1,
                mem_percent: 1.8,
                elapsed: '01:03:30',
                command: 'quartus_sh --flow compile probe.qpf -c probe',
                source: 'apdt',
                job_id: 'fit-1796220100-gpu_int5_l1n_area90',
                job_label: 'gpu_int5_l1n_area90',
              },
              {
                pid: 258692,
                user: 'taualpha',
                cpu_percent: 152.0,
                mem_percent: 13.0,
                elapsed: '01:46',
                command: 'quartus_sta --ipc_flow=15 --ipc_mode --smart probe -c probe',
                source: 'apdt',
                job_id: 'fit-1796220100-gpu_int5_l1n_area90',
                job_label: 'gpu_int5_l1n_area90',
              },
              {
                pid: 5012,
                user: 'otherdev',
                cpu_percent: 98.1,
                mem_percent: 14.5,
                elapsed: '18:02',
                command: 'quartus_map spectrumdeck-m0-map',
                source: 'external',
                job_id: null,
                job_label: null,
              },
            ],
            active_fits: [
              {
                source: 'apdt',
                job_id: 'fit-1796220100-gpu_int5_l1n_area90',
                label: 'gpu_int5_l1n_area90',
                agent: 'claude-code',
                project_name: 'dethrace-clash',
                git_branch: 'feat/gpu-int5-l1n',
                project: 'probe.qpf',
                revision: 'probe',
                owner: 'taualpha',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int5_l1n_area90/src/fpga',
                state: 'running',
                current_phase: 'sta',
                current_phase_label: 'Timing Analyzer',
                current_step: 'Running Timing Analyzer (--ipc_mode --smart)',
                total_elapsed: '01:03:30',
                total_elapsed_secs: 3810,
                total_cpu_percent: 152.1,
                total_mem_percent: 14.8,
                process_count: 2,
                started_at: '2026-12-03T11:34:00Z',
                phases: [
                  {
                    id: 'map',
                    label: 'Analysis & Synthesis',
                    state: 'done',
                    elapsed: '03:18',
                    elapsed_secs: 198,
                    avg_processors: '3.4',
                    peak_memory: '5180 MB',
                    detail: '0 errors, 14 warnings',
                  },
                  {
                    id: 'fit',
                    label: 'Fitter',
                    state: 'done',
                    elapsed: '57:54',
                    elapsed_secs: 3474,
                    avg_processors: '2.9',
                    peak_memory: '7420 MB',
                    detail: '0 errors, 3 warnings',
                  },
                  {
                    id: 'asm',
                    label: 'Assembler',
                    state: 'done',
                    elapsed: '00:22',
                    elapsed_secs: 22,
                    avg_processors: '1.0',
                    peak_memory: '4910 MB',
                    detail: '0 errors, 0 warnings',
                  },
                  {
                    id: 'sta',
                    label: 'Timing Analyzer',
                    state: 'running',
                    elapsed: '01:46',
                    elapsed_secs: 106,
                    detail: 'Analyzing Multi-Corner timing models',
                  },
                ],
                details: [
                  { label: 'Job ID', value: 'fit-1796220100-gpu_int5_l1n_area90' },
                  { label: 'Build Directory', value: '/home/taualpha/fpga-builds/gpu_int5_l1n_area90/src/fpga' },
                  { label: 'Started At', value: '2026-12-03T11:34:00Z' },
                  { label: 'Fitter Preparation', value: '00:00:08' },
                  { label: 'Fitter Placement', value: '00:11:42' },
                  { label: 'Fitter Routing', value: '00:45:19' },
                  { label: 'Flow Command', value: 'quartus_sh --flow compile probe.qpf -c probe' },
                ],
                log_tail: [
                  'Info: Quartus Prime Fitter was successful. 0 errors, 3 warnings',
                  'Info: Elapsed time: 00:57:54',
                  'Info: Running Quartus Prime Assembler',
                  'Info: Quartus Prime Assembler was successful. 0 errors, 0 warnings',
                  'Info: Running Quartus Prime Timing Analyzer',
                  'Info (332104): Reading SDC File: probe.sdc',
                ],
                pids: [205422, 258692],
              },
              {
                source: 'external',
                job_id: null,
                label: null,
                agent: null,
                project_name: 'spectrumdeck-m0',
                git_branch: 'main',
                project: 'spectrumdeck-m0-map',
                revision: null,
                owner: 'otherdev',
                remote_dir: '/home/otherdev/spectrumdeck-m0',
                state: 'running',
                current_phase: 'map',
                current_phase_label: 'Analysis & Synthesis',
                current_step: null,
                total_elapsed: '18:02',
                total_elapsed_secs: 1082,
                total_cpu_percent: 98.1,
                total_mem_percent: 14.5,
                process_count: 1,
                started_at: null,
                phases: [
                  {
                    id: 'map',
                    label: 'Analysis & Synthesis',
                    state: 'running',
                    elapsed: '18:02',
                    elapsed_secs: 1082,
                    detail: 'Running Analysis & Synthesis',
                  },
                ],
                details: [{ label: 'Working Directory', value: '/home/otherdev/spectrumdeck-m0' }],
                log_tail: [],
                pids: [5012],
              },
              // Second external fit of the same owner and project (same list key before the fix).
              {
                source: 'external',
                job_id: null,
                label: null,
                agent: null,
                project_name: 'spectrumdeck-m0',
                git_branch: 'main',
                project: 'spectrumdeck-m0-map',
                revision: null,
                owner: 'otherdev',
                remote_dir: '/home/otherdev/spectrumdeck-m0',
                state: 'running',
                current_phase: 'map',
                current_phase_label: 'Analysis & Synthesis',
                current_step: null,
                total_elapsed: '18:02',
                total_elapsed_secs: 1082,
                total_cpu_percent: 98.1,
                total_mem_percent: 14.5,
                process_count: 1,
                started_at: null,
                phases: [
                  {
                    id: 'map',
                    label: 'Analysis & Synthesis',
                    state: 'running',
                    elapsed: '18:02',
                    elapsed_secs: 1082,
                    detail: 'Running Analysis & Synthesis',
                  },
                ],
                details: [{ label: 'Working Directory', value: '/home/otherdev/spectrumdeck-m0' }],
                log_tail: [],
                pids: [5013],
              },
            ],
            resources: {
              cpu_cores: 4,
              load_1m: 3.12,
              load_5m: 2.65,
              load_15m: 1.98,
              mem_total_mb: 16384,
              mem_used_mb: 10840,
              mem_available_mb: 5544,
              swap_total_mb: 2048,
              swap_used_mb: 192,
              disk_mount: '/',
              disk_path: '/home/taualpha/fpga-builds',
              disk_total_kb: 67108864,
              disk_used_kb: 50987008,
              disk_avail_kb: 16121856,
              disk_used_percent: 76,
              folders: [
                { path: '/home/taualpha/fpga-builds/gpu_int5n', name: 'gpu_int5n', size_kb: 4403200 },
                { path: '/home/taualpha/fpga-builds/spectrumdeck-m0', name: 'spectrumdeck-m0', size_kb: 3125000 },
                { path: '/home/taualpha/fpga-builds/gpu_int4', name: 'gpu_int4', size_kb: 1840000 },
                { path: '/tmp/apdt-quartus-jobs', name: 'apdt-quartus-jobs', size_kb: 148000 },
              ],
            },
            log_tail: [],
            recent_jobs: [
              {
                job_id: 'fit-1796220100-gpu_int5_l1n_area90',
                state: 'running',
                label: 'gpu_int5_l1n_area90',
                agent: 'claude-code',
                project_name: 'dethrace-clash',
                git_branch: 'feat/gpu-int5-l1n',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int5_l1n_area90',
                queued_at: '2026-12-03T11:34:00Z',
                started_at: '2026-12-03T11:34:02Z',
                finished_at: null,
                exit_code: null,
              },
              {
                job_id: 'fit-1796221000-gpu_int6_seed2',
                state: 'queued',
                label: 'gpu_int6_seed2',
                agent: 'codex',
                project_name: 'dethrace-clash',
                git_branch: 'feat/gpu-int6',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int6_seed2',
                queued_at: '2026-12-03T11:40:00Z',
                started_at: null,
                finished_at: null,
                exit_code: null,
                queue_rank: 2,
                queue_ctl: false,
              },
              {
                job_id: 'fit-1796220900-gpu_int6_seed1',
                state: 'queued',
                label: 'gpu_int6_seed1',
                agent: 'claude-code',
                project_name: 'dethrace-clash',
                git_branch: 'feat/gpu-int6',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int6_seed1',
                queued_at: '2026-12-03T11:38:00Z',
                started_at: null,
                finished_at: null,
                exit_code: null,
                queue_rank: 1,
                queue_ctl: true,
              },
              {
                job_id: 'fit-1796221500-gpu_int7_hold',
                state: 'queued',
                label: 'gpu_int7_hold',
                agent: 'claude-code',
                project_name: 'dethrace-clash',
                git_branch: 'feat/gpu-int7',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int7_hold',
                queued_at: '2026-12-03T11:45:00Z',
                started_at: null,
                finished_at: null,
                exit_code: null,
                paused: true,
                paused_secs: 190,
                queue_ctl: true,
              },
              {
                job_id: 'fit-1796215200-gpu_int5m',
                state: 'succeeded',
                label: 'gpu_int5m',
                agent: 'codex',
                project_name: 'dethrace-clash',
                git_branch: 'feat/sequencer-opt',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int5m',
                queued_at: '2026-12-02T15:20:00Z',
                started_at: '2026-12-02T15:20:04Z',
                finished_at: '2026-12-02T16:18:10Z',
                exit_code: 0,
              },
              {
                job_id: 'fit-1796210000-gpu_int5_trial',
                state: 'lost',
                label: 'gpu_int5_trial',
                agent: 'antigravity',
                project_name: 'spectrumdeck',
                git_branch: 'fix/m10k-packing',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int5_trial',
                queued_at: '2026-12-02T14:00:00Z',
                started_at: null,
                finished_at: null,
                exit_code: null,
              },
            ],
          };
        case 'quartus_vm_job_events':
          return {
            events: [
              { kind: 'queued', ts: '2026-12-02T15:20:00Z', data: {} },
              { kind: 'started', ts: '2026-12-02T15:24:10Z', data: { queue_wait_secs: 250 } },
              { kind: 'phase_started', ts: '2026-12-02T15:24:10Z', data: { phase: 'map' } },
              { kind: 'phase_finished', ts: '2026-12-02T15:31:02Z', data: { phase: 'map', elapsed_secs: 412, peak_memory: '2204 MB' } },
              { kind: 'phase_started', ts: '2026-12-02T15:31:02Z', data: { phase: 'fit' } },
              { kind: 'phase_finished', ts: '2026-12-02T16:22:40Z', data: { phase: 'fit', elapsed_secs: 3098, peak_memory: '5310 MB' } },
              { kind: 'phase_started', ts: '2026-12-02T16:22:40Z', data: { phase: 'asm' } },
              { kind: 'phase_finished', ts: '2026-12-02T16:23:30Z', data: { phase: 'asm', elapsed_secs: 50, peak_memory: '1180 MB' } },
              { kind: 'phase_started', ts: '2026-12-02T16:23:30Z', data: { phase: 'sta' } },
              { kind: 'phase_finished', ts: '2026-12-02T16:26:10Z', data: { phase: 'sta', elapsed_secs: 160, peak_memory: '1650 MB' } },
              { kind: 'succeeded', ts: '2026-12-02T16:26:12Z', data: { exit_code: 0, duration_secs: 4322 } },
            ],
            terminal: true,
          };
        case 'quartus_vm_start_job_now':
        case 'quartus_vm_pause_job':
        case 'quartus_vm_reorder_queue':
        case 'quartus_vm_cancel_job':
          return {
            host: 'taualpha@127.0.0.1',
            vm_busy: false,
            lock_busy: false,
            lock_holder: null,
            external_quartus_procs: [],
            active_processes: [],
            resources: {
              cpu_cores: 4,
              load_1m: 0.42,
              load_5m: 1.15,
              load_15m: 1.48,
              mem_total_mb: 16384,
              mem_used_mb: 2450,
              mem_available_mb: 13934,
              swap_total_mb: 2048,
              swap_used_mb: 0,
              disk_mount: '/',
              disk_path: '/home/taualpha/fpga-builds',
              disk_total_kb: 67108864,
              disk_used_kb: 50987008,
              disk_avail_kb: 16121856,
              disk_used_percent: 76,
              folders: [
                { path: '/home/taualpha/fpga-builds/gpu_int5n', name: 'gpu_int5n', size_kb: 4403200 },
              ],
            },
            log_tail: [],
            recent_jobs: [
              {
                job_id: String(args.jobId || 'fit-1796220100-gpu_int5n'),
                state: 'canceled',
                label: 'gpu_int5n',
                remote_dir: '/home/taualpha/fpga-builds/gpu_int5n',
                queued_at: '2026-12-02T16:40:00Z',
                started_at: null,
                finished_at: null,
                exit_code: null,
              },
            ],
          };
        case 'mcp_client_configure': {
          const target = mockMcpClients.find((c) => c.id === args.clientId);
          if (target) {
            if (args.mode === 'http') {
              target.status = 'connected_http';
              target.configured_url = `http://127.0.0.1:${mockMcpPort}/mcp`;
              target.exists = true;
            } else if (args.mode === 'stdio') {
              target.status = 'connected_stdio';
              target.configured_url = null;
              target.exists = true;
            } else {
              target.status = 'not_configured';
              target.configured_url = null;
            }
          }
          return mockMcpClients.map((c) => ({ ...c }));
        }
        case 'skill_overview':
          return mockSkillOverviewDto();
        case 'skill_read_doc': {
          const target = String(args.target || 'SKILL.md');
          return {
            path: target === 'KB-079' ? mockSkillDocs[2].path : target,
            content: mockSkillBodies[target] ?? `# ${target}\n\nMock skill document content.`,
          };
        }
        case 'skill_search': {
          const q = String(args.query || '').toLowerCase();
          return mockSkillDocs
            .filter((d) => !q || d.title.toLowerCase().includes(q) || d.path.toLowerCase().includes(q))
            .map((d) => ({
              path: d.path,
              title: d.title,
              kind: d.kind,
              id: d.kb?.id ?? null,
              status: d.kb?.status ?? null,
              confidence: d.kb?.confidence ?? null,
              tags: d.kb?.tags ?? [],
              score: 50,
              excerpt: 'Matched Analogue Pocket skill reference.',
            }));
        }
        case 'skill_check_update':
          mockSkillSha = 'f9e8d7c6b5a49876543210';
          mockSkillSource = 'github';
          return {
            updated: true,
            commit_sha: mockSkillSha,
            commit_message: 'Sync latest upstream KB updates',
            overview: mockSkillOverviewDto(),
          };
        case 'skill_set_auto_update':
          mockSkillAutoUpdate = Boolean(args.enabled);
          return mockSkillOverviewDto();
        case 'skill_sync_target': {
          const t = mockSkillTargets.find((x) => x.id === args.targetId);
          if (t) t.installed = !args.remove;
          return mockSkillTargets.map((x) => ({ ...x }));
        }
        case 'skill_learnings_list':
          return [...mockLearnings];
        case 'skill_learning_save': {
          const draft = (args.draft as Record<string, unknown>) ?? {};
          const id = String(draft.id || `learn-${Date.now()}`);
          const saved = {
            local_only: false,
            ...draft,
            id,
            created_at: draft.created_at || 1796144000,
            created_by: draft.created_by || 'user',
          };
          const idx = mockLearnings.findIndex((x) => x.id === id);
          if (idx >= 0) mockLearnings[idx] = saved;
          else mockLearnings = [saved, ...mockLearnings];
          return saved;
        }
        case 'skill_learning_delete':
          mockLearnings = mockLearnings.filter((x) => x.id !== args.id);
          return [...mockLearnings];
        case 'skill_learning_preview': {
          const draft = (args.draft as { title?: string }) ?? {};
          return {
            filename: 'references/knowledge-base/entries/KB-261-new-learning.md',
            markdown: `---\nid: KB-261\ntitle: ${draft.title || 'New Learning'}\n---\n\n## Claim\n\nPreview claim.`,
            duplicates: [],
          };
        }
        case 'skill_learning_submit_pr': {
          const idx = mockLearnings.findIndex((x) => x.id === args.id);
          const item: Record<string, unknown> = idx >= 0 ? { ...mockLearnings[idx] } : { id: String(args.id) };
          if (item.local_only) {
            throw new Error('Draft is marked local_only and cannot be submitted as a public Pull Request.');
          }
          item.pr_number = 77;
          item.pr_url = 'https://github.com/alfatreze/analogue-pocket-dev-skill/pull/77';
          item.assigned_kb_id = 'KB-261';
          if (idx >= 0) mockLearnings[idx] = item;
          return {
            pr_number: 77,
            html_url: 'https://github.com/alfatreze/analogue-pocket-dev-skill/pull/77',
            branch: 'learn/kb-261-finding',
            kb_id: 'KB-261',
            learning: item,
          };
        }
        case 'plugin:event|listen':
          return 1;
        case 'plugin:event|unlisten':
          return null;
        case 'open_external_url':
        case 'tray_open_main':
        case 'tray_popover_hide':
          return null;
        case 'tray_popover_settings_get':
        case 'tray_popover_set_background_poll':
          return { background_poll: false };
        case 'app_update_status':
        case 'app_update_check':
        case 'app_update_set_auto_check': {
          if (cmd === 'app_update_set_auto_check') {
            mockAppAutoUpdate = Boolean(args.enabled);
          }
          const mockAvailable =
            typeof window !== 'undefined' &&
            new URLSearchParams(window.location.search).get('mockUpdate') === 'available';
          const checkedAt = cmd === 'app_update_status' ? 1796144000 : 1796144100;
          if (mockAvailable) {
            return {
              current_version: '0.2.3',
              latest_version: '0.3.0',
              update_available: true,
              auto_check: mockAppAutoUpdate,
              release_url: 'https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.3.0',
              release_title: 'Analogue Pocket Dev Tools v0.3.0',
              release_notes:
                'Highlights on top of **v0.2.3**:\n\n### What\'s New in v0.3.0\n- **Isolated Quartus VM View & Live Monitor:** Dedicated sidebar view with CPU/RAM/disk meters, folder space breakdown, active process owner attribution (`apdt` vs External), alerts, and job cancel controls.\n- **Remote Quartus Fit Queue (`apdt quartus-fit`):** Disconnect-proof SSH/flock builds with `--virtual-pins`, `--top`, `--seed`, `--optimization-mode`, `--set-global`, `--sanitize-identifiers`, and `--if-busy queue|refuse`.\n- **Actionable Quartus Reports & Renamed RAM Diffs:** Noise-suppressed RAM warnings, Registers + MLAB highlights, `--entries`, and Clash renumbered RAM rename detection.',
              published_at: '2026-12-02T17:00:00Z',
              asset_name: 'Analogue.Pocket.Dev.Tools_0.3.0_aarch64.dmg',
              asset_size: 18_700_000,
              can_install_in_place: true,
              checked_at: checkedAt,
              error: null,
            };
          }
          return {
            current_version: '0.3.0',
            latest_version: '0.3.0',
            update_available: false,
            auto_check: mockAppAutoUpdate,
            release_url: 'https://github.com/alfatreze/analogue-pocket-dev-tools/releases',
            release_title: 'Analogue Pocket Dev Tools v0.3.0',
            release_notes:
              cmd === 'app_update_check'
                ? 'You are on the latest available release.'
                : cmd === 'app_update_status'
                  ? 'Running the latest release.'
                  : '',
            published_at: cmd === 'app_update_check' ? '2026-12-02T17:00:00Z' : '',
            asset_name: cmd === 'app_update_set_auto_check' ? null : 'Analogue Pocket Dev Tools_0.3.0_aarch64.dmg',
            asset_size: cmd === 'app_update_set_auto_check' ? null : 18_700_000,
            can_install_in_place: true,
            checked_at: checkedAt,
            error: null,
          };
        }
        case 'app_update_history':
          return [
            {
              tag_name: 'v0.3.0',
              version: '0.3.0',
              title: 'Analogue Pocket Dev Tools v0.3.0',
              notes:
                '### Highlights\n- Dedicated **Quartus VM** monitor view (CPU/RAM/disk meters, folder usage, process owner attribution, alerts, job cancellation)\n- Disconnect-proof remote SSH/flock Quartus fit orchestrator (`apdt quartus-fit` & `pocket_quartus_fit_*` MCP tools)\n- Grouped actionable `.map.rpt` RAM diagnostics, `--entries` per-RAM table, and Clash renumbered RAM rename detection',
              html_url: 'https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.3.0',
              published_at: '2026-12-02T17:00:00Z',
              prerelease: false,
              is_current: true,
              is_newer: false,
            },
            {
              tag_name: 'v0.2.3',
              version: '0.2.3',
              title: 'Analogue Pocket Dev Tools v0.2.3',
              notes:
                '### Highlights\n- New `pocket_quartus_compare` MCP tool & CLI parity (`apdt quartus-compare`, `apdt quartus-report`)\n- `Fitter RAM Summary` parsing and compact `summary: true` mode in `pocket_quartus_report`\n- Redesigned App Updates popover UI + macOS Files & Folders permission shortcut',
              html_url: 'https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.3',
              published_at: '2026-12-02T13:00:00Z',
              prerelease: false,
              is_current: false,
              is_newer: false,
            },
            {
              tag_name: 'v0.2.2',
              version: '0.2.2',
              title: 'Analogue Pocket Dev Tools v0.2.2',
              notes:
                '### Highlights\n- In-app Release History & Changelog viewer inside App Updates\n- macOS TCC fast-fail guard for `~/Downloads`, `~/Desktop`, `~/Documents`, and `/Volumes/*`\n- Multi-resolution `pocket-testkit` report-code decoding (`pocket_decode_report_code`) and `pocket_card_eject`',
              html_url: 'https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.2',
              published_at: '2026-12-02T09:45:00Z',
              prerelease: false,
              is_current: false,
              is_newer: false,
            },
            {
              tag_name: 'v0.2.1',
              version: '0.2.1',
              title: 'Analogue Pocket Dev Tools v0.2.1',
              notes: '### Bug Fixes\n- Support Latin-1 characters in Quartus `.rpt` reports',
              html_url: 'https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.1',
              published_at: '2026-12-02T05:00:00Z',
              prerelease: false,
              is_current: false,
              is_newer: false,
            },
          ];
        case 'app_update_install':
          return {
            installed_in_place: false,
            relaunching: false,
            downloaded_path: null,
            message: 'Already on latest version v0.3.0.',
          };
        default:
          return null;
      }
    },
    transformCallback: () => 0,
  };
}
