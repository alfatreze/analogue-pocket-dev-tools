<script lang="ts">
  // Developer tools: the Builds page. A folder of test builds (zips and package folders), grouped into series by the developer's naming schemes, compared
  // with the open card. Installing opens the same reviewed plan as every other install (and the Real-card confirmation); removing older builds of a
  // series goes through the same reviewed removal, one core at a time, each backed up.
  import { onMount } from 'svelte';
  import { open as pick } from '@tauri-apps/plugin-dialog';
  import { Badge, Button, EmptyState, Modal } from '@ui';
  import { errorMessage } from './backend';
  import { buildsConfig, buildsList, buildZip, executeRemoveCore, planRemoveCore, setBuildsConfig, trySchemeOn } from './tau-api';
  import { plural, size } from './coresFormat';
  import UpdatePlanView from './UpdatePlanView.svelte';
  import CarryMedia from './CarryMedia.svelte';
  import { roleOf, refreshRole, cardLabel, confirmRealCard, localStamp } from './devStore';
  import type { BuildList, BuildRow, BuildScheme, BuildsConfig, RemovePlan, SchemeField, SchemeTry } from './types';
  export let card = '';

  let cfg: BuildsConfig | null = null; let dirInput = ''; let list: BuildList | null = null; let error = ''; let note = ''; let busy = false;
  let custom: BuildScheme[] = []; let schemeNote = ''; let schemeOpen = false;
  const FIELDS: [SchemeField, string][] = [['shortname', 'Shortname'], ['version', 'Version'], ['core_id', 'Core id'], ['file', 'File name']];
  const fieldLabel = (f: SchemeField) => FIELDS.find(([v]) => v === f)?.[1] ?? f;

  onMount(async () => { try { cfg = await buildsConfig(); dirInput = cfg.dir ?? ''; custom = cfg.custom.map((s) => ({ ...s })); if (cfg.dir) await rescan(); } catch (e) { error = errorMessage(e); } });
  $: if (card) void refreshRole(card);
  $: isTest = $roleOf.card === card && $roleOf.role === 'test';

  async function chooseFolder() { const r = await pick({ directory: true, title: 'Choose the folder your builds are in' }); if (typeof r === 'string') { dirInput = r; await useFolder(); } }
  async function useFolder() {
    error = ''; note = '';
    try { cfg = await setBuildsConfig(dirInput.trim() || null, custom); await rescan(); } catch (e) { error = errorMessage(e); }
  }
  async function rescan() {
    busy = true; error = '';
    try { list = await buildsList(card); } catch (e) { list = null; error = errorMessage(e); } finally { busy = false; }
  }
  // series groups, in the order the engine sorted them
  $: groups = (() => {
    const out: { key: string; label: string; rows: BuildRow[] }[] = [];
    for (const r of list?.rows ?? []) {
      const key = r.entry.error ? '!' : r.entry.placement?.series ?? '';
      let g = out.find((x) => x.key === key);
      if (!g) { g = { key, label: key === '!' ? 'Could not be read' : key ? key : 'Not in a series', rows: [] }; out.push(g); }
      g.rows.push(r);
    }
    return out;
  })();

  // ---- naming schemes
  let tryText: Record<number, string> = {}; let tries: Record<number, SchemeTry | null> = {};
  async function retry(i: number) {
    const s = custom[i]; const t = tryText[i] ?? '';
    if (!s || !t.trim()) { tries[i] = null; tries = tries; return; }
    try { tries[i] = await trySchemeOn(s.field, s.template, `alfatreze.${t}`, t, t, t); } catch { tries[i] = null; }
    tries = tries;
  }
  function addScheme() { custom = [...custom, { name: 'My scheme', field: 'shortname', template: '{series} {n}' }]; }
  function dropScheme(i: number) { custom = custom.filter((_, j) => j !== i); tryText = {}; tries = {}; }
  async function saveSchemes() {
    schemeNote = '';
    try { cfg = await setBuildsConfig(cfg?.dir ?? null, custom); custom = cfg.custom.map((s) => ({ ...s })); schemeNote = 'Saved.'; if (cfg.dir) await rescan(); }
    catch (e) { schemeNote = errorMessage(e); }
  }
  const sample = (p: SchemeTry | null) => (p === null ? '' : p.error ? p.error : p.placement ? `Series “${p.placement.series}”, number ${p.placement.order[3]}${p.placement.order[0] || p.placement.order[1] || p.placement.order[2] ? `, version ${p.placement.order[0]}.${p.placement.order[1]}.${p.placement.order[2]}` : ''}${p.placement.pre ? `, pre-release ${p.placement.pre}` : ''}` : 'No match: this name is not part of a series.');

  // ---- install
  let installing: { row: BuildRow | null; zips: string[]; title: string } | null = null; let installError = ''; let installedNow = false;
  /** Builds ticked to install together. */
  let picked: Record<string, boolean> = {};
  $: pickedRows = (list?.rows ?? []).filter((r) => picked[r.entry.path] && !r.entry.error);
  async function install(r: BuildRow) {
    installError = ''; installedNow = false;
    try { installing = { row: r, zips: [await buildZip(r.entry.path)], title: r.entry.shortname || r.entry.file }; } catch (e) { installError = errorMessage(e); }
  }
  async function installPicked() {
    installError = ''; installedNow = false;
    try { const zips = await Promise.all(pickedRows.map((r) => buildZip(r.entry.path))); installing = { row: pickedRows.length === 1 ? pickedRows[0] : null, zips, title: pickedRows.length === 1 ? pickedRows[0].entry.shortname : `${pickedRows.length} builds` }; }
    catch (e) { installError = errorMessage(e); }
  }
  // ---- remove older builds
  let removing: { row: BuildRow; plans: RemovePlan[] } | null = null; let removeDone = ''; let removeError = ''; let removeBusy = false;
  async function review(r: BuildRow) {
    removeError = ''; removeDone = ''; removeBusy = true;
    try { removing = { row: r, plans: await Promise.all(r.older.map((c) => planRemoveCore(card, c.id))) }; } catch (e) { removeError = errorMessage(e); } finally { removeBusy = false; }
  }
  async function removeOlder() {
    if (!removing) return; removeBusy = true; removeError = '';
    let gone = 0;
    try { for (const p of removing.plans) { await executeRemoveCore(card, p.core_id, p.id, localStamp()); gone++; } removeDone = `${plural(gone, 'older build')} removed. Their assets, saves, and settings were kept.`; removing = null; await rescan(); }
    catch (e) { removeError = `${gone ? `${plural(gone, 'build')} removed, then it stopped. ` : 'Nothing was removed. '}${errorMessage(e)}`; }
    finally { removeBusy = false; }
  }
  const REL: Record<string, string> = { not_installed: 'Not on the card', same: 'On the card', newer: 'Newer than the card', older: 'Older than the card', different: 'Different from the card' };
  const when = (t: number) => (t ? new Date(t * 1000).toLocaleDateString() : '');
</script>
<section class="page builds" aria-labelledby="builds-title">
  <header><div><p class="eyebrow">DEVELOPER</p><h1 id="builds-title">Builds</h1><p class="lede">Your test builds, grouped into series by your own naming, compared with the open card. Nothing is written until you review and confirm an install.</p></div></header>

  <div class="b-folder">
    <label class="b-in"><span>Build folder</span><input autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={dirInput} placeholder="/path/to/your/builds" on:keydown={(e) => e.key === 'Enter' && useFolder()} /></label>
    <Button variant="ghost" on:click={chooseFolder}>Choose…</Button><Button variant="primary" disabled={!dirInput.trim() || busy} on:click={useFolder}>Use this folder</Button>
    {#if list}<Button variant="ghost" disabled={busy} on:click={rescan}>Rescan</Button>{/if}
  </div>
  <p class="b-card" role="status">{card ? `Open card: ${cardLabel(card)} · ${isTest ? 'Test card' : 'Real card'}${isTest || !$confirmRealCard ? '' : ': installing will ask you to type its name'}` : 'Open a card to compare and install.'}</p>
  {#if error}<p class="b-err" role="alert">{error}</p>{/if}
  {#if installError}<p class="b-err" role="alert">{installError}</p>{/if}
  {#if removeDone}<p class="b-ok" role="status">{removeDone}</p>{/if}

  <details class="b-schemes" bind:open={schemeOpen}>
    <summary>Naming schemes <small>{custom.length ? `${plural(custom.length, 'of yours')} and ${cfg?.builtin.length ?? 0} built in` : `${cfg?.builtin.length ?? 0} built in`}</small></summary>
    <p class="b-help">A scheme reads one field of a build with a template. <code>{'{series}'}</code> names the series, <code>{'{n}'}</code> is a counter, <code>{'{major}'}</code> <code>{'{minor}'}</code> <code>{'{patch}'}</code> and <code>{'{pre}'}</code> are SemVer, <code>{'{any}'}</code> is ignored; everything else is literal text. Yours are tried first, then the built-in ones; the first that matches decides the series.</p>
    {#each custom as s, i}
      <div class="b-scheme" role="group" aria-label={`Scheme ${s.name}`}>
        <label>Name<input bind:value={s.name} /></label>
        <label>Reads<select bind:value={s.field} on:change={() => retry(i)}>{#each FIELDS as [v, l]}<option value={v}>{l}</option>{/each}</select></label>
        <label>Template<input autocorrect="off" autocapitalize="none" spellcheck={false} bind:value={s.template} on:input={() => retry(i)} aria-label={`Template for ${s.name}`} /></label>
        <label>Try a {fieldLabel(s.field).toLowerCase()}<input bind:value={tryText[i]} on:input={() => retry(i)} placeholder="TAU DEV 12" /></label>
        <Button variant="ghost" on:click={() => dropScheme(i)} ariaLabel={`Remove scheme ${s.name}`}>Remove</Button>
        {#if tries[i]}<p class="b-try" class:bad={!!tries[i]?.error} role="status">{sample(tries[i])}</p>{/if}
      </div>
    {/each}
    <div class="b-sbar"><Button variant="ghost" on:click={addScheme}>Add a scheme</Button><Button variant="primary" on:click={saveSchemes}>Save schemes</Button>{#if schemeNote}<span role="status" class="b-snote">{schemeNote}</span>{/if}</div>
    <h3>Built in</h3>
    <ul class="b-builtin" aria-label="Built-in schemes">{#each cfg?.builtin ?? [] as s}<li><strong>{s.name}</strong><small>reads {fieldLabel(s.field).toLowerCase()} · <code>{s.template}</code></small></li>{/each}</ul>
  </details>

  {#if pickedRows.length}<div class="b-pickbar" role="status"><span><strong>{plural(pickedRows.length, 'build')} selected.</strong> They are reviewed and installed together.</span><span class="b-pickbtns"><Button variant="ghost" on:click={() => (picked = {})}>Clear</Button><Button variant="primary" disabled={!card} on:click={installPicked}>{pickedRows.length === 1 ? 'Install 1 build' : `Install ${pickedRows.length} builds`}</Button></span></div>{/if}
  {#if !cfg?.dir && !list}<EmptyState title="Choose your build folder" description="Point Pocket Dev Tools at the folder your builds land in: zips and package folders are listed, never changed." />
  {:else if list && !list.rows.length}<EmptyState title="No builds in this folder" description="Pocket Dev Tools lists core zips and package folders one level down." />
  {:else}
    {#each groups as g (g.key)}
      <section class="b-group" aria-labelledby={`bg-${g.key.replace(/\W+/g, '-')}`}>
        <h2 id={`bg-${g.key.replace(/\W+/g, '-')}`}>{g.label} <small>{plural(g.rows.length, 'build')}</small></h2>
        <ul class="b-list">
          {#each g.rows as r (r.entry.path)}
            <li class="b-row" class:has-pick={!r.entry.error}>
              {#if !r.entry.error}<input type="checkbox" class="b-pick" bind:checked={picked[r.entry.path]} aria-label={`Select ${r.entry.file} to install with others`} />{/if}
              <div class="b-main"><strong>{r.entry.shortname || r.entry.file}</strong>
                <small>{r.entry.error ? r.entry.error : `${r.entry.core_id} · version ${r.entry.version || 'not stated'}${r.entry.date_release ? ' · ' + r.entry.date_release : ''} · ${size(r.entry.bytes)} · ${r.entry.file}`}</small></div>
              <div class="b-chips">
                {#if !r.entry.error}<Badge tone={r.relation === 'same' ? 'accent' : r.relation === 'older' || r.relation === 'different' ? 'warn' : 'neutral'}>{REL[r.relation]}</Badge>{/if}
                {#if r.entry.lint_errors}<Badge tone="danger" title="Core check errors">{plural(r.entry.lint_errors, 'error')}</Badge>{/if}
                {#if r.entry.lint_warnings}<Badge tone="warn" title="Core check warnings">{plural(r.entry.lint_warnings, 'warning')}</Badge>{/if}
                {#if r.entry.placement}<Badge title={`Matched by: ${r.entry.placement.scheme}`}>{r.entry.placement.pre ? `${r.entry.placement.order.slice(0, 3).join('.')}-${r.entry.placement.pre}` : r.entry.placement.order[3] ? `#${r.entry.placement.order[3]}` : r.entry.placement.order.slice(0, 3).join('.')}</Badge>{/if}
              </div>
              <div class="b-act">
                {#if !r.entry.error}<Button variant="primary" disabled={!card} ariaLabel={`Install ${r.entry.file} to the card`} on:click={() => install(r)}>{r.relation === 'same' ? 'Reinstall' : 'Install to the card'}</Button>{/if}
                {#if r.older.length}<Button variant="ghost" disabled={!card || removeBusy} ariaLabel={`Remove ${plural(r.older.length, 'older build')} of ${r.entry.shortname}`} on:click={() => review(r)}>Remove {r.older.length} older…</Button>{/if}
              </div>
            </li>
          {/each}
        </ul>
      </section>
    {/each}
  {/if}
</section>

{#if installing}
  <Modal
    eyebrow={installing.zips.length > 1 ? 'INSTALL BUILDS' : 'INSTALL A BUILD'}
    title={installing.title}
    titleId="bs-title"
    size="lg"
    closeLabel="Close"
    autofocusClose={true}
    on:close={() => { installing = null; void rescan(); }}
  >
    <UpdatePlanView zips={installing.zips} cardPath={card} on:installed={() => { installedNow = true; void rescan(); }} />
    {#if installedNow && installing.row && installing.row.older.length}{#key installing.row.entry.path}<CarryMedia {card} newId={installing.row.entry.core_id} newName={installing.row.entry.shortname} older={installing.row.older} />{/key}{/if}
  </Modal>
{/if}
{#if removing}
  <Modal
    eyebrow="REMOVE OLDER BUILDS"
    title={`${plural(removing.plans.length, 'older build')} of ${removing.row.entry.shortname}`}
    titleId="br-title"
    size="md"
    busy={removeBusy}
    closeLabel="Cancel"
    autofocusClose={true}
    on:close={() => (removing = null)}
  >
    <p class="b-help">These cores on the card belong to the same series and are older than {removing.row.entry.shortname}. Each one’s own files are removed; its music, library and settings are kept. Every file is copied to a backup folder first.</p>
    <ul class="b-rm" aria-label="Builds to remove">{#each removing.plans as p}<li><strong>{p.core_id}</strong><small>{plural(p.files_to_remove, 'file')} · {size(p.bytes_to_remove)}</small></li>{/each}</ul>
    {#if removeError}<p class="b-err" role="alert">{removeError}</p>{/if}
    <div slot="footer" class="b-actions"><Button variant="danger-solid" disabled={removeBusy} on:click={removeOlder}>{removeBusy ? 'Removing…' : `Remove ${plural(removing.plans.length, 'build')}`}</Button></div>
  </Modal>
{/if}
<style>
  .b-folder{display:flex;gap:12px;align-items:flex-end;flex-wrap:wrap;margin:0 0 10px}.b-in{display:grid;gap:6px;flex:1;min-width:260px;font-size:13px;font-weight:500;color:var(--text)}
  .b-in input,.b-scheme input,.b-scheme select{width:100%}
  .b-card{font-size:12.5px;color:var(--text-secondary);margin:4px 0 18px}.b-err{color:var(--danger-text);font-size:12.5px}.b-ok{color:var(--accent-soft-text);font-size:13px}
  .b-schemes{border-top:1px solid var(--border-subtle);border-bottom:1px solid var(--border-subtle);padding:14px 0;margin:0 0 24px}.b-schemes summary{cursor:pointer;font-size:13.5px;font-weight:600}.b-schemes summary small{font-weight:400;color:var(--text-muted);margin-left:8px}
  .b-help{font-size:12.5px;color:var(--text-secondary);line-height:1.6;margin:12px 0}.b-help code,.b-builtin code{font-size:11.5px;background:var(--bg-input);border-radius:5px;padding:1px 5px}
  .b-scheme{display:grid;grid-template-columns:1.1fr .8fr 1.2fr 1.2fr auto;gap:12px;align-items:end;border-top:1px solid var(--border-subtle);padding:14px 0;font-size:12.5px;color:var(--text)}.b-scheme label{display:grid;gap:6px}
  .b-try{grid-column:1/-1;margin:0;font-size:12.5px;color:var(--accent-soft-text)}.b-try.bad{color:var(--danger-text)}
  .b-sbar{display:flex;gap:10px;align-items:center;margin:10px 0}.b-snote{font-size:12.5px;color:var(--text-secondary)}
  .b-schemes h3{margin:16px 0 8px;font-size:11px;letter-spacing:.09em;color:var(--text-secondary);text-transform:uppercase}.b-builtin{list-style:none;margin:0;padding:0;display:grid;gap:6px}.b-builtin li{display:flex;gap:12px;align-items:baseline;font-size:13px}.b-builtin small{color:var(--text-muted);font-size:12px}
  .b-group{margin:0 0 28px}.b-group h2{font-size:15px;margin:0 0 10px;text-transform:none}.b-group h2 small{font-size:12px;font-weight:400;color:var(--text-muted);margin-left:6px}
  .b-list{list-style:none;margin:0;padding:0;border-top:1px solid var(--border-subtle)}
  .b-row{display:grid;grid-template-columns:minmax(0,1.6fr) auto auto;gap:14px;align-items:center;padding:14px 0;border-bottom:1px solid var(--border-subtle)}
  .b-main{min-width:0;display:grid;gap:3px}.b-main strong{font-size:14px}.b-main small{font-size:12px;color:var(--text-muted);overflow:hidden;text-overflow:ellipsis}
  .b-chips{display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end}.b-act{display:flex;gap:8px;flex-wrap:wrap;justify-content:flex-end}
  .b-row.has-pick{grid-template-columns:auto minmax(0,1.6fr) auto auto}.b-pick{width:16px;height:16px;accent-color:var(--accent)}
  .b-pickbar{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;margin:0 0 16px;padding:10px 14px;border:1px solid var(--border-strong);background:var(--info-bg);border-radius:10px;font-size:13px}.b-pickbtns{display:flex;gap:8px}
  .b-rm{list-style:none;margin:10px 0;padding:0;border:1px solid var(--border);border-radius:9px}.b-rm li{display:flex;justify-content:space-between;gap:10px;padding:9px 12px;border-bottom:1px solid var(--border);font-size:13px}.b-rm li:last-child{border:0}.b-rm small{color:var(--text-muted)}
  .b-actions{display:flex;justify-content:flex-end}
  @media(max-width:900px){.b-scheme{grid-template-columns:1fr 1fr}.b-row{grid-template-columns:1fr}.b-chips,.b-act{justify-content:flex-start}}
</style>
