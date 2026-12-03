<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import { onMount } from 'svelte';
  import { Button, Select, Tabs, ToggleSwitch } from '@ui';
  import { errorMessage } from './backend';
  import {
    quartusNotifyPermission,
    quartusNotifySettingsGet,
    quartusNotifySettingsSet,
    quartusWidgetSettingsGet,
    quartusWidgetSettingsSet,
  } from './tau-api';
  import {
    ACCENT_PRESETS,
    accentPreference,
    setAccentPreset,
    setThemePreference,
    themePreference,
    type ThemePreference,
  } from './themeStore';
  import type { AppUpdateStatus, QuartusNotifySettings, QuartusWidgetSettings } from './types';

  export let runInBackground = true;
  export let onToggleBackground: (enabled: boolean) => void = () => {};
  export let updateStatus: AppUpdateStatus | null = null;
  export let onToggleAutoCheck: (enabled: boolean) => void = () => {};
  export let onCheckUpdates: () => void = () => {};
  export let onOpenChangelog: () => void = () => {};

  let trayPoll = false;
  let notify: QuartusNotifySettings | null = null;
  let notifyPermission = 'granted';
  let widget: QuartusWidgetSettings | null = null;
  let busy = false;
  let error = '';

  const THEME_TABS: { id: string; label: string }[] = [
    { id: 'system', label: 'System' },
    { id: 'light', label: 'Light' },
    { id: 'dark', label: 'Dark' },
  ];

  onMount(async () => {
    try {
      const s = await invoke<{ background_poll: boolean }>('tray_popover_settings_get');
      trayPoll = s.background_poll;
    } catch {
      /* optional */
    }
    try {
      notify = await quartusNotifySettingsGet();
      notifyPermission = await quartusNotifyPermission();
    } catch {
      notify = null;
    }
    try {
      widget = await quartusWidgetSettingsGet();
    } catch {
      widget = null;
    }
  });

  async function toggleTrayPoll() {
    error = '';
    try {
      const s = await invoke<{ background_poll: boolean }>('tray_popover_set_background_poll', {
        enabled: !trayPoll,
      });
      trayPoll = s.background_poll;
    } catch (e) {
      error = errorMessage(e);
    }
  }

  async function toggleWidget() {
    busy = true;
    error = '';
    try {
      widget = await quartusWidgetSettingsSet(!(widget?.enabled ?? false));
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function saveNotify(enabled: boolean, scope: string) {
    busy = true;
    error = '';
    try {
      notify = await quartusNotifySettingsSet(enabled, scope);
      notifyPermission = await quartusNotifyPermission();
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }
</script>

<section class="page settings-page" aria-labelledby="settings-title">
  <header>
    <div>
      <p class="eyebrow">PREFERENCES</p>
      <h1 id="settings-title">Settings</h1>
      <p class="lede">App behaviour, appearance, notifications and updates in one place.</p>
    </div>
  </header>

  {#if error}<p class="st-err" role="alert">{error}</p>{/if}

  <div class="st-group" id="settings-background">
    <h2>Background</h2>
    <div class="st-row">
      <div>
        <strong>Run in background</strong>
        <p class="st-hint">
          Closing the window keeps the app running in the menu bar or tray, so the MCP server, Quartus
          notifications and the core-count badge stay alive.
        </p>
      </div>
      <ToggleSwitch
        checked={runInBackground}
        label="Run in background"
        on:click={() => onToggleBackground(!runInBackground)}
      />
    </div>
    <div class="st-row">
      <div>
        <strong>Keep core count updating while the popover is closed</strong>
        <p class="st-hint">Polls the Pocket cores so the Dock badge stays current without opening the popover.</p>
      </div>
      <ToggleSwitch checked={trayPoll} label="Background polling" on:click={toggleTrayPoll} />
    </div>
  </div>

  <div class="st-group" id="settings-appearance">
    <h2>Appearance</h2>
    <div class="st-row">
      <div><strong>Theme</strong></div>
      <Tabs
        items={THEME_TABS}
        value={$themePreference}
        variant="pill"
        ariaLabel="Theme"
        idPrefix="st-theme"
        onChange={(id) => setThemePreference(id as ThemePreference)}
      />
    </div>
    <div class="st-row">
      <div><strong>Accent</strong></div>
      <div class="st-accents" role="radiogroup" aria-label="Accent colour">
        {#each ACCENT_PRESETS as a}
          <button
            type="button"
            class="st-swatch"
            class:on={$accentPreference.id === a.id}
            role="radio"
            aria-checked={$accentPreference.id === a.id}
            aria-label={a.label}
            title={a.label}
            style={`--sw:${a.swatchLight}`}
            on:click={() => setAccentPreset(a.id)}
          ></button>
        {/each}
      </div>
    </div>
  </div>

  <div class="st-group" id="settings-notifications">
    <h2>Quartus notifications</h2>
    {#if notify}
      <div class="st-row">
        <div>
          <strong>Notify about Quartus jobs</strong>
          <p class="st-hint">
            Off by default. Polls every {notify.poll_secs}s while the app runs. Notifies on job end and critical alerts.
            {#if notifyPermission === 'denied'}
              <em>System notifications are blocked for this app.</em>
            {/if}
            {#if notify.last_error}<em> Last poll failed: {notify.last_error}</em>{/if}
          </p>
        </div>
        <ToggleSwitch
          checked={notify.enabled}
          disabled={busy}
          label="Notify about Quartus jobs"
          on:click={() => saveNotify(!(notify?.enabled ?? false), notify?.scope ?? 'mine')}
        />
      </div>
      <div class="st-row">
        <div><strong>Which jobs</strong></div>
        <Select
          size="sm"
          ariaLabel="Notification scope"
          value={notify.scope}
          disabled={busy || !notify.enabled}
          on:change={(e) => saveNotify(notify?.enabled ?? false, e.currentTarget.value)}
        >
          <option value="mine">Only jobs started here</option>
          <option value="all">All jobs on the VM</option>
        </Select>
      </div>
    {:else}
      <p class="st-hint">Notification settings are unavailable.</p>
    {/if}
  </div>

  {#if widget?.available}
    <div class="st-group" id="settings-widget">
      <h2>macOS widget</h2>
      <div class="st-row">
        <div>
          <strong>Share Quartus fits with the widget</strong>
          <p class="st-hint">
            Off by default. Polls the VM every minute while the app runs and writes the fits in progress to
            <code>{widget.snapshot_path}</code> for the Quartus fits widget. Add the widget from Edit Widgets.
          </p>
        </div>
        <ToggleSwitch
          checked={widget.enabled}
          disabled={busy}
          label="Share Quartus fits with the widget"
          on:click={toggleWidget}
        />
      </div>
    </div>
  {/if}

  <div class="st-group" id="settings-updates">
    <h2>Updates</h2>
    <div class="st-row">
      <div>
        <strong>Check for updates automatically</strong>
        <p class="st-hint">
          Version {updateStatus?.current_version ?? '—'}{updateStatus?.update_available
            ? ` · v${updateStatus.latest_version} available`
            : ''}
        </p>
      </div>
      <ToggleSwitch
        checked={updateStatus?.auto_check ?? true}
        label="Check for updates automatically"
        on:click={() => onToggleAutoCheck(!(updateStatus?.auto_check ?? true))}
      />
    </div>
    <div class="st-actions">
      <Button variant="ghost" size="sm" on:click={onCheckUpdates}>Check now</Button>
      <Button variant="ghost" size="sm" on:click={onOpenChangelog}>Release history</Button>
    </div>
  </div>
</section>

<style>
  .settings-page {
    max-width: 720px;
  }
  .st-group {
    margin-top: 28px;
  }
  .st-group h2 {
    margin: 0 0 4px;
    font-size: 13px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--muted, inherit);
  }
  .st-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 24px;
    padding: 12px 0;
    border-bottom: 1px solid var(--border, rgba(128, 128, 128, 0.2));
  }
  .st-hint {
    margin: 4px 0 0;
    font-size: 12px;
    opacity: 0.7;
    max-width: 52ch;
  }
  .st-actions {
    display: flex;
    gap: 8px;
    padding-top: 12px;
    margin-left: -10px; /* ghost buttons carry their own inner padding; align the text with the rows */
  }
  .st-accents {
    display: flex;
    gap: 8px;
  }
  .st-swatch {
    width: 20px;
    height: 20px;
    padding: 0;
    border-radius: 50%;
    border: 2px solid transparent;
    background: var(--sw);
    cursor: pointer;
    box-shadow: 0 0 0 1px rgba(128, 128, 128, 0.35);
  }
  .st-swatch.on {
    border-color: var(--bg, #fff);
    box-shadow: 0 0 0 2px var(--sw);
  }
  .st-err {
    color: var(--danger, #c0392b);
    font-size: 13px;
  }
</style>
