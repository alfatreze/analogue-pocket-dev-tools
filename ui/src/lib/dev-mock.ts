// Browser dev/Playwright mock for Analogue Pocket Dev Tools when running outside Tauri.

const MOCK_PREVIEW_PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACQAAAAkCAYAAADhAJiYAAAARklEQVR42u3OMQEAAAgDINc/9K3hYQcSIJp0Z2ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZg8e9wAk9WqfLAAAAABJRU5ErkJggg==';

let buildsDir: string | null = '/tmp/pocket-builds';
let cardRoleState: 'real' | 'test' = 'test';
let confirmReal = true;
let mockOauthClientId = 'Ov23liAPDT_MOCK_CID';
let mockPollCount = 0;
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
  const w = window as unknown as { __TAURI_INTERNALS__?: Record<string, unknown> };
  if (w.__TAURI_INTERNALS__) return;

  w.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      switch (cmd) {
        case 'get_prefs':
          return {
            builds_dir: buildsDir,
            build_schemes: [],
            last_install: {},
            confirm_real_card: confirmReal,
            recent_cards: ['/Volumes/POCKET_DEV'],
          };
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
          return [];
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
            assets_summary: [
              { name: 'ROM', filename: '', extensions: ['gba'], required: true },
              { name: 'GBA BIOS', filename: 'gba_bios.bin', extensions: ['bin'], required: true },
            ],
            files: [
              ['Cores/developer.ExampleCore/core.json', 890],
              ['Cores/developer.ExampleCore/data.json', 320],
              ['Cores/developer.ExampleCore/bitstream.rbf_r', 2_400_000],
              ['Platforms/gba.json', 140],
            ],
          };
        case 'pkg_editor_save_zip': {
          const edits = (args.edits as { author?: string; shortname?: string }) ?? {};
          const coreId = `${edits.author || 'developer'}.${edits.shortname || 'ExampleCore'}`;
          return {
            zip: String(args.destZip || `/tmp/${coreId}.zip`),
            core_id: coreId,
            bytes: 1_240_500,
            sha256: 'a'.repeat(64),
            lint: { core_id: coreId, findings: [], errors: 0, warnings: 0, notes: 0 },
          };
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
        case 'open_external_url':
          return null;
        default:
          return null;
      }
    },
    transformCallback: () => 0,
  };
}
