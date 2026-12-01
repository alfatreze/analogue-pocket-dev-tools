<script lang="ts">
  import { onMount } from 'svelte';
  import { Button } from '@ui';
  import { errorMessage } from './backend';
  import { carryCandidates, carryExecute, carryPlan } from './tau-api';
  import { plural, size } from './coresFormat';
  import type { CarryCandidate, CarryPlan, InstalledCore } from './types';
  export let card = '';
  export let newId = '';
  export let newName = '';
  export let older: InstalledCore[] = [];

  let list: CarryCandidate[] | null = null;
  let error = '';
  let plans: Record<string, CarryPlan> = {};
  let msg: Record<string, string> = {};
  let busy = '';

  const key = (c: CarryCandidate) => `${c.kind}:${c.from_id}:${c.platform}`;
  onMount(async () => {
    try {
      list = await carryCandidates(
        card,
        newId,
        older.map((c) => [c.id, c.shortname]),
      );
    } catch (e) {
      error = errorMessage(e);
    }
  });
  const say = (c: CarryCandidate, m: string) => {
    msg[key(c)] = m;
    msg = msg;
  };

  async function review(c: CarryCandidate) {
    busy = key(c);
    say(c, '');
    try {
      plans[key(c)] = await carryPlan(card, c.from_id, newId, c.platform);
      plans = plans;
    } catch (e) {
      say(c, errorMessage(e));
    } finally {
      busy = '';
    }
  }

  async function carry(c: CarryCandidate) {
    const p = plans[key(c)];
    if (!p) return;
    busy = key(c);
    try {
      const r = await carryExecute(card, c.from_id, newId, c.platform, p.id);
      delete plans[key(c)];
      plans = plans;
      say(
        c,
        `Copied ${plural(r.copied, 'file')} (${size(r.bytes_written)}), verified after copying.${r.identical ? ` ${plural(r.identical, 'file')} already matched.` : ''}${r.left_different ? ` ${plural(r.left_different, 'file')} differed and were left untouched.` : ''}`,
      );
    } catch (e) {
      say(c, `Nothing more was copied. ${errorMessage(e)}`);
    } finally {
      busy = '';
    }
  }

  $: actionable = (list ?? []).filter((c) => c.kind === 'folder');
</script>

<section class="cm" aria-label="Carry assets from the previous build">
  <h3>Carry assets from the previous build</h3>
  {#if error}
    <p class="cm-err" role="alert">{error}</p>
  {:else if !list}
    <p class="cm-note" role="status">
      Checking what {older.length === 1 ? 'the older build' : 'the older builds'} kept…
    </p>
  {:else if !list.length}
    <p class="cm-note">Nothing to carry: older builds kept no separate asset folders.</p>
  {:else}
    <p class="cm-note">
      Files an older build kept in its own asset folder are not where {newName || 'the new build'} looks.
      Each carry is reviewed first and existing files are never overwritten.
    </p>
    <ul class="cm-list" aria-label="What can be carried">
      {#each list as c (key(c))}
        <li class={c.kind}>
          <div class="cm-main">
            <strong>{c.kind === 'shared' ? 'Shared folder' : 'Core assets'} <small>from {c.from_name}</small></strong>
            <span>{c.note}</span>
            {#if c.kind !== 'shared'}
              <small>{plural(c.files, 'file')} · {size(c.bytes)} · <code>{c.source_rel}</code> → <code>{c.dest_rel}</code></small>
            {/if}
          </div>
          {#if c.kind === 'folder'}
            {#if plans[key(c)]}
              <div class="cm-plan" role="status">
                <span>
                  {plans[key(c)].new_files} to copy ({size(plans[key(c)].bytes_to_write)}) · {plans[key(c)].identical} already there
                  {plans[key(c)].different ? ` · ${plans[key(c)].different} different, left as-is` : ''}
                </span>
                <Button variant="primary" disabled={!!busy || !plans[key(c)].new_files} on:click={() => carry(c)}>
                  {busy === key(c) ? 'Copying…' : `Copy ${plural(plans[key(c)].new_files, 'file')}`}
                </Button>
              </div>
            {:else}
              <Button variant="ghost" disabled={!!busy} ariaLabel={`Review carrying files from ${c.from_name}`} on:click={() => review(c)}>
                Review copy…
              </Button>
            {/if}
          {/if}
          {#if msg[key(c)]}<p class="cm-msg" role="status">{msg[key(c)]}</p>{/if}
        </li>
      {/each}
    </ul>
    {#if !actionable.length}<p class="cm-note">No per-core asset copies needed.</p>{/if}
  {/if}
</section>

<style>
  .cm{margin-top:18px;border-top:1px solid var(--border);padding-top:12px}
  .cm h3{margin:0 0 6px;font-size:11px;letter-spacing:.09em;color:var(--text-secondary);text-transform:uppercase}
  .cm-note{font-size:12.5px;color:var(--text-muted);line-height:1.55;margin:6px 0}
  .cm-err{color:var(--danger-text);font-size:12.5px}
  .cm-list{list-style:none;margin:8px 0;padding:0;border:1px solid var(--border);border-radius:10px}
  .cm-list li{display:grid;gap:8px;padding:11px 14px;border-bottom:1px solid var(--border)}
  .cm-list li:last-child{border:0}
  .cm-main{display:grid;gap:3px;font-size:12.5px}
  .cm-main strong{font-size:13.5px}
  .cm-main strong small,.cm-main>small{color:var(--text-muted);font-weight:400;font-size:12px}
  .cm-main code{font-size:11px;background:var(--bg-input);border-radius:5px;padding:1px 5px}
  .cm-plan{display:flex;gap:12px;align-items:center;justify-content:space-between;flex-wrap:wrap;font-size:12.5px;color:var(--text-secondary)}
  .cm-msg{margin:0;font-size:12.5px;color:var(--accent-soft-text)}
  li.shared .cm-main span{color:var(--accent-soft-text)}
</style>
