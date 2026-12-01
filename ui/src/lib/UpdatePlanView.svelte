<script lang="ts">
  import { createEventDispatcher } from 'svelte';
  import { Badge, Button } from '@ui';
  import { executeCoreInstall, lintPackage, planCoreInstall } from './tau-api';
  import LintFindings from './LintFindings.svelte';
  import { plural, size } from './coresFormat';
  import { errorMessage } from './backend';
  import { cardLabel, confirmRealCard, localStamp, markInstalled, refreshRole, roleOf } from './devStore';
  import type { InstallPlan, InstallReport, LintReport } from './types';

  export let cardPath = '';
  export let zips: string[] = [];

  type Row = {
    zip: string;
    plan: InstallPlan | null;
    lint: LintReport | null;
    error: string;
    report: InstallReport | null;
  };

  const dispatch = createEventDispatcher<{ installed: void }>();
  let rows: Row[] = [];
  let busy = false;
  let override = false;
  let typed = '';
  let lastKey = '';

  $: if (cardPath) void refreshRole(cardPath);
  $: needName = $confirmRealCard && !($roleOf.card === cardPath && $roleOf.role === 'test');
  $: nameOk = !needName || typed.trim().toLowerCase() === cardLabel(cardPath).toLowerCase();
  $: {
    const key = JSON.stringify([zips, cardPath]);
    if (key !== lastKey && cardPath.trim() && zips.length) {
      lastKey = key;
      void review();
    }
  }

  async function review() {
    busy = true;
    override = false;
    rows = await Promise.all(
      zips.map(async (zip) => {
        try {
          const [plan, lint] = await Promise.all([
            planCoreInstall(zip, cardPath),
            lintPackage(zip).catch(() => null),
          ]);
          return { zip, plan, lint, error: '', report: null };
        } catch (e) {
          return { zip, plan: null, lint: null, error: errorMessage(e), report: null };
        }
      }),
    );
    busy = false;
  }

  $: readyRows = rows.filter((r) => r.plan && !r.error && !r.report);
  $: hasLintErrors = readyRows.some((r) => (r.lint?.errors ?? 0) > 0);
  $: canInstall = readyRows.length > 0 && nameOk && (!hasLintErrors || override);

  async function installAll() {
    busy = true;
    const stamp = localStamp();
    for (const r of rows) {
      if (!r.plan || r.error || r.report) continue;
      try {
        const rep = await executeCoreInstall(r.zip, cardPath, r.plan.id, stamp);
        r.report = rep;
        const overrides = (r.lint?.findings ?? [])
          .filter((f) => f.severity === 'Error')
          .map((f) => f.id);
        await markInstalled(cardPath, r.zip, rep, overrides);
      } catch (e) {
        r.error = errorMessage(e);
      }
    }
    rows = rows;
    busy = false;
    if (rows.some((r) => r.report)) dispatch('installed');
  }
</script>

<div class="upv">
  {#each rows as r (r.zip)}
    <div class="upv-row">
      <div class="upv-head">
        <div>
          <strong>{r.plan?.core_id || r.zip.split(/[\\/]/).pop()}</strong>
          {#if r.plan}
            <small>
              v{r.plan.version || 'unversioned'} · {plural(r.plan.files, 'file')} · {size(r.plan.uncompressed_bytes)}
            </small>
          {/if}
        </div>
        {#if r.report}
          <Badge tone="accent">Installed ({plural(r.report.files_written, 'file')})</Badge>
        {:else if r.plan}
          <Badge tone={r.plan.already_installed ? 'warn' : 'neutral'}>
            {r.plan.already_installed ? 'Reinstall / Replace' : 'New install'}
          </Badge>
        {/if}
      </div>
      {#if r.error}<p class="upv-err" role="alert">{r.error}</p>{/if}
      {#if r.lint && r.lint.findings.length}<LintFindings lint={r.lint} />{/if}
    </div>
  {/each}

  {#if hasLintErrors && readyRows.length}
    <label class="upv-chk">
      <input type="checkbox" bind:checked={override} />
      <span>Install anyway despite core check errors</span>
    </label>
  {/if}

  {#if needName && readyRows.length}
    <label class="upv-real">
      <span>Type card name <code>{cardLabel(cardPath)}</code> to confirm installing onto a Real card</span>
      <input bind:value={typed} placeholder={cardLabel(cardPath)} />
    </label>
  {/if}

  <div class="upv-actions">
    <Button variant="primary" disabled={busy || !canInstall} on:click={installAll}>
      {busy ? 'Installing…' : `Install ${plural(readyRows.length, 'build')} to ${cardLabel(cardPath)}`}
    </Button>
  </div>
</div>

<style>
  .upv{display:grid;gap:12px}
  .upv-row{border:1px solid var(--border);border-radius:10px;padding:12px 14px;display:grid;gap:8px}
  .upv-head{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
  .upv-head strong{display:block;font-size:14px}
  .upv-head small{font-size:12px;color:var(--text-muted)}
  .upv-err{color:var(--danger-text);font-size:12.5px;margin:0}
  .upv-chk{display:flex;gap:8px;align-items:center;font-size:12.5px;color:var(--danger-text)}
  .upv-real{display:grid;gap:6px;font-size:12.5px;color:var(--text-secondary)}
  .upv-real code{background:var(--bg-input);border-radius:5px;padding:1px 5px}
  .upv-actions{display:flex;justify-content:flex-end}
</style>
