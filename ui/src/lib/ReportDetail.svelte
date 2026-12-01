<script lang="ts">
  import { Badge, Button } from '@ui';
  import { size } from './coresFormat';
  import type { TaudReport } from './types';

  export let report: TaudReport;

  let copied: '' | 'summary' | 'json' = '';

  type KindInfo = { label: string; tone: 'accent' | 'danger' | 'info' | 'neutral'; title: string };

  function classifyReport(r: TaudReport): KindInfo {
    if (r.tests.length > 0 || (r.profile && r.profile !== 'none')) {
      const tone = r.verdict.includes('failed')
        ? 'danger'
        : r.verdict.includes('passed')
          ? 'accent'
          : 'neutral';
      return {
        label: r.verdict || 'Check run',
        tone,
        title: r.profile && r.profile !== 'none' ? r.profile : 'Check Suite Report',
      };
    }
    const e = r.entries;
    if (e.now_playing || e.info_rows.length > 0 || e.info_export) {
      return { label: 'Player / Info Report', tone: 'info', title: 'Player / Info Report' };
    }
    if (e.meter_config || e.meter_trace.length > 0) {
      return { label: 'Meter Report', tone: 'info', title: 'Audio Meter Report' };
    }
    if (e.decode_sweep.length > 0 || e.decode_profile || e.decode_profile2) {
      return { label: 'Decode Profile', tone: 'info', title: 'Decoder Stage Profile' };
    }
    return { label: 'Telemetry Report', tone: 'neutral', title: 'Pocket Telemetry Report' };
  }

  function decodeAscii(hex: string): string | null {
    if (!hex || hex.length % 2 !== 0) return null;
    let out = '';
    let printable = 0;
    for (let i = 0; i < hex.length; i += 2) {
      const code = Number.parseInt(hex.slice(i, i + 2), 16);
      if (Number.isNaN(code)) return null;
      if (code >= 0x20 && code <= 0x7e) {
        out += String.fromCharCode(code);
        printable += 1;
      } else if (code === 0) {
        out += '·';
      } else {
        return null;
      }
    }
    return printable >= 2 ? out : null;
  }

  function buildSummaryText(r: TaudReport): string {
    const cls = classifyReport(r);
    const lines: string[] = [`${cls.title} — ${cls.label} (format v${r.format})`];
    const e = r.entries;
    if (e.build) {
      lines.push(`Build: fw ${e.build.firmware} · fpga ${e.build.bitstream} · heap gap ${e.build.heap_gap} B`);
    }
    if (e.info_export) {
      lines.push(
        `Info Export: fw ${e.info_export.firmware} · fpga ${e.info_export.fpga_rev} · free RAM ${e.info_export.free_ram} B · CPU ${e.info_export.cpu_pct}%`,
      );
    }
    if (e.now_playing) {
      const q = e.now_playing.queue_len ? ` (${e.now_playing.queue_pos}/${e.now_playing.queue_len})` : '';
      lines.push(`Now Playing [${e.now_playing.state}]: ${e.now_playing.title || '—'}${q}`);
    }
    for (const row of e.info_rows) {
      lines.push(`${row.label}: ${row.value}`);
    }
    for (const t of r.tests) {
      lines.push(`[${t.result}] ${t.name}: ${t.value}`);
    }
    if (e.load) {
      lines.push(`CPU Load: busy ${e.load.busy_pct}% (worst ${e.load.busy_worst_pct}%), I/O ${e.load.io_pct}% over ${e.load.secs}s`);
    }
    if (e.audio) {
      lines.push(`Audio: ${e.audio.late_underruns} late underruns, stall ${e.audio.stall_ms} ms`);
    }
    return lines.join('\n');
  }

  async function copyKind(kind: 'summary' | 'json') {
    const text = kind === 'json' ? JSON.stringify(report, null, 2) : buildSummaryText(report);
    await navigator.clipboard?.writeText(text).catch(() => {});
    copied = kind;
    setTimeout(() => {
      copied = '';
    }, 1800);
  }

  $: kind = classifyReport(report);
  $: e = report.entries;
  $: rawArrays = (
    [
      ['Memory entries', e.memory],
      ['SDRAM raw', e.sdram_raw],
      ['PSRAM raw', e.psram_raw],
      ['Cold code timings', e.cold],
      ['Clock / time values', e.time],
      ['Audio raw', e.audio_raw],
      ['Library stats', e.library],
      ['Settings word snapshot', e.settings],
      ['Error codes', e.errors],
      ['Firmware notes', e.notes],
      ['Decode profile raw', e.decode_profile_raw],
      ['Decode profile 2 raw', e.decode_profile2_raw],
      ['Heap raw', e.heap_raw],
      ['Stack raw', e.stack_raw],
      ['Load raw', e.load_raw],
      ['Load 2 raw', e.load2_raw],
    ] as [string, number[]][]
  ).filter(([, arr]) => arr.length > 0);
  $: hasAnyContent = Boolean(
    report.tests.length ||
      e.build ||
      e.now_playing ||
      e.info_rows.length ||
      e.info_export ||
      e.audio ||
      e.load ||
      e.load2 ||
      e.heap ||
      e.stack ||
      e.sdram ||
      e.psram ||
      e.decode_profile ||
      e.decode_profile2 ||
      e.decode_sweep.length ||
      e.meter_config ||
      e.meter_trace.length ||
      rawArrays.length ||
      report.unknown.length,
  );
</script>

<div class="rd">
  <div class="rd-head">
    <div class="rd-title">
      <Badge tone={kind.tone}>{kind.label}</Badge>
      <strong>{kind.title}</strong>
      <small>TAUD v{report.format}</small>
    </div>
    <div class="rd-acts">
      <Button variant="ghost" size="xs" on:click={() => copyKind('summary')}>
        {copied === 'summary' ? 'Copied summary' : 'Copy summary'}
      </Button>
      <Button variant="ghost" size="xs" on:click={() => copyKind('json')}>
        {copied === 'json' ? 'Copied JSON' : 'Copy JSON'}
      </Button>
    </div>
  </div>

  {#if !hasAnyContent}
    <p class="rd-muted">Report decoded cleanly with an empty payload.</p>
  {/if}

  {#if e.now_playing}
    <section class="rd-sec" aria-label="Now Playing">
      <h4>Now Playing</h4>
      <div class="rd-np">
        <Badge tone={e.now_playing.state === 'playing' ? 'accent' : 'neutral'}>{e.now_playing.state}</Badge>
        <div class="rd-np-meta">
          <strong>{e.now_playing.title || 'Untitled track'}</strong>
          {#if e.now_playing.artist || e.now_playing.album}
            <small>{[e.now_playing.artist, e.now_playing.album].filter(Boolean).join(' · ')}</small>
          {/if}
        </div>
        {#if e.now_playing.queue_len > 0}
          <span class="rd-num">Track {e.now_playing.queue_pos}/{e.now_playing.queue_len}</span>
        {/if}
      </div>
    </section>
  {/if}

  {#if e.info_rows.length}
    <section class="rd-sec" aria-label="Info Screen Rows">
      <h4>On-Screen Info Rows ({e.info_rows.length})</h4>
      <ul class="rd-kv">
        {#each e.info_rows as row}
          <li>
            <span>{row.label || `Row ${row.row}`}</span>
            <code>{row.value}</code>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if e.info_export}
    <section class="rd-sec" aria-label="Info Export">
      <h4>Player Info Snapshot</h4>
      <ul class="rd-kv">
        <li><span>Firmware / FPGA</span><code>{e.info_export.firmware} · {e.info_export.fpga_rev}</code></li>
        <li><span>Window Read Cost</span><code>{e.info_export.window_read_cyc} cycles</code></li>
        <li><span>Free RAM</span><code>{size(e.info_export.free_ram)}</code></li>
        <li><span>CPU Busy</span><code>{e.info_export.cpu_pct}%</code></li>
        <li><span>Underruns / Draw Stall / Load</span><code>{e.info_export.underruns} · {e.info_export.draw_stall_ms} ms · {e.info_export.load_ms} ms</code></li>
      </ul>
    </section>
  {/if}

  {#if report.tests.length}
    <section class="rd-sec" aria-label="Check Suite Tests">
      <h4>Check Tests ({report.tests.length})</h4>
      <ul class="rd-kv">
        {#each report.tests as t}
          <li>
            <span>{t.name}</span>
            <span class="rd-test-val">
              <Badge tone={t.result === 'PASS' ? 'accent' : t.result === 'FAIL' ? 'danger' : 'neutral'}>{t.result}</Badge>
              <code>{t.value}</code>
              {#if t.busy_permille !== null}<small>{(t.busy_permille / 10).toFixed(1)}% SDRAM busy</small>{/if}
              {#if t.audio_full !== null}<small>{t.audio_full ? 'audio ok' : 'audio drop'}</small>{/if}
            </span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if e.build || e.load || e.load2 || e.audio || e.heap || e.stack || e.sdram || e.psram}
    <section class="rd-sec" aria-label="Runtime & Hardware Telemetry">
      <h4>Hardware &amp; Runtime Telemetry</h4>
      <ul class="rd-kv">
        {#if e.build}
          <li>
            <span>Build Identity</span>
            <code>fw {e.build.firmware} · fpga {e.build.bitstream} · flags 0x{e.build.flags.toString(16)} · heap gap {size(e.build.heap_gap)}</code>
          </li>
        {/if}
        {#if e.load}
          <li>
            <span>CPU Load ({e.load.secs}s)</span>
            <code>busy {e.load.busy_pct}% (worst {e.load.busy_worst_pct}%) · I/O {e.load.io_pct}%{e.load.sub_fdct_pct || e.load.sub_hw_pct ? ` · fdct ${e.load.sub_fdct_pct}% hw ${e.load.sub_hw_pct}%` : ''}</code>
          </li>
        {/if}
        {#if e.load2}
          <li>
            <span>Loop Stage Split</span>
            <code>decode {e.load2.dec_pct}% · feed {e.load2.feed_pct}% · push {e.load2.push_pct}% · UI {e.load2.ui_pct}% · wait {e.load2.wait_pct}%</code>
          </li>
        {/if}
        {#if e.audio}
          <li>
            <span>Audio Window ({e.audio.window_s}s)</span>
            <code>{e.audio.late_underruns} underruns · {e.audio.audio_full ? 'continuous' : 'dropped'} · stall {e.audio.stall_ms} ms</code>
          </li>
        {/if}
        {#if e.heap}
          <li>
            <span>Heap Peak</span>
            <code>{size(e.heap.peak_bytes)} / {size(e.heap.heap_size)} ({size(e.heap.free_bytes)} free)</code>
          </li>
        {/if}
        {#if e.stack}
          <li>
            <span>Stack Peak</span>
            <code>{size(e.stack.peak_bytes)} / {size(e.stack.stack_size)} ({size(e.stack.free_bytes)} free)</code>
          </li>
        {/if}
        {#if e.sdram}
          <li>
            <span>SDRAM Cycles</span>
            <code>read {e.sdram.read_min !== null ? `${e.sdram.read_min}/` : ''}{e.sdram.read_avg}/{e.sdram.read_max} · write {e.sdram.write_min !== null ? `${e.sdram.write_min}/` : ''}{e.sdram.write_avg}/{e.sdram.write_max}</code>
          </li>
        {/if}
        {#if e.psram}
          <li>
            <span>PSRAM Cycles</span>
            <code>read {e.psram.read_min !== null ? `${e.psram.read_min}/` : ''}{e.psram.read_avg}/{e.psram.read_max} · write {e.psram.write_min !== null ? `${e.psram.write_min}/` : ''}{e.psram.write_avg}/{e.psram.write_max}</code>
          </li>
        {/if}
      </ul>
    </section>
  {/if}

  {#if e.decode_profile || e.decode_profile2 || e.decode_sweep.length}
    <section class="rd-sec" aria-label="Decoder Profile">
      <h4>Decoder Profile</h4>
      <ul class="rd-kv">
        {#if e.decode_profile}
          <li><span>Stages</span><code>H {e.decode_profile.h_pct}% · I {e.decode_profile.i_pct}% · S {e.decode_profile.s_pct}% · R {e.decode_profile.r_pct}%</code></li>
        {/if}
        {#if e.decode_profile2}
          <li><span>Fine Split</span><code>d {e.decode_profile2.d_pct}% · a {e.decode_profile2.a_pct}% · x {e.decode_profile2.x_pct}% · u {e.decode_profile2.u_pct}% · t {e.decode_profile2.t_pct}% · c1 {e.decode_profile2.c1_pct}%{e.decode_profile2.lpc_max_ms !== null ? ` · LPC max ${e.decode_profile2.lpc_max_ms} ms` : ''}</code></li>
        {/if}
        {#each e.decode_sweep as sw}
          <li><span>#{sw.track} {sw.title}</span><code>{sw.speed_pct}% speed · H {sw.h_pct} I {sw.i_pct} S {sw.s_pct} R {sw.r_pct}</code></li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if e.meter_config || e.meter_trace.length}
    <section class="rd-sec" aria-label="Audio Meter Data">
      <h4>Meter Config &amp; Trace</h4>
      <ul class="rd-kv">
        {#if e.meter_config}
          <li>
            <span>Meter #{e.meter_config.meter_id} (schema {e.meter_config.schema})</span>
            <code>{e.meter_config.preset !== null ? `preset ${e.meter_config.preset}` : 'custom'} · {e.meter_config.param_count} params · {e.meter_config.raw_hex || '—'}</code>
          </li>
        {/if}
        {#if e.meter_trace.length}
          <li>
            <span>Recorded Trace</span>
            <code>{e.meter_trace.length} frames (total {e.meter_trace.reduce((acc, f) => acc + f.dt_ms, 0)} ms)</code>
          </li>
        {/if}
      </ul>
    </section>
  {/if}

  {#if rawArrays.length}
    <section class="rd-sec" aria-label="Additional Numeric Entries">
      <h4>Additional Entries</h4>
      <ul class="rd-kv">
        {#each rawArrays as [label, vals]}
          <li><span>{label}</span><code>[{vals.join(', ')}]</code></li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if report.unknown.length}
    <section class="rd-sec" aria-label="Unrecognized Telemetry Tags">
      <h4>Unrecognized Tags ({report.unknown.length})</h4>
      <ul class="rd-kv">
        {#each report.unknown as u}
          {@const ascii = decodeAscii(u.hex)}
          <li>
            <span>Tag {u.tag}</span>
            <code>{ascii ? `"${ascii}" (0x${u.hex})` : `0x${u.hex}`}</code>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <details class="rd-raw">
    <summary>Raw Decoded Record JSON</summary>
    <pre>{JSON.stringify(report, null, 2)}</pre>
  </details>
</div>

<style>
  .rd{display:grid;gap:14px}
  .rd-head{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap;padding-bottom:10px;border-bottom:1px solid var(--border-subtle)}
  .rd-title{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
  .rd-title strong{font-size:14px}
  .rd-title small,.rd-muted,.rd-num{font-size:12px;color:var(--text-muted);font-variant-numeric:tabular-nums}
  .rd-acts{display:flex;gap:6px}
  .rd-sec{display:grid;gap:6px;padding-top:10px;border-top:1px solid var(--border-subtle)}
  .rd-sec:first-of-type{border-top:0;padding-top:0}
  .rd-sec h4{margin:0;font-size:11px;font-weight:700;letter-spacing:.08em;text-transform:uppercase;color:var(--text-secondary)}
  .rd-np{display:flex;align-items:center;gap:10px;flex-wrap:wrap;padding:6px 0}
  .rd-np-meta{flex:1;min-width:0;display:grid;gap:2px}
  .rd-np-meta strong{font-size:13.5px}
  .rd-np-meta small{font-size:12px;color:var(--text-muted)}
  .rd-kv{list-style:none;margin:0;padding:0}
  .rd-kv li{display:flex;justify-content:space-between;align-items:baseline;gap:14px;padding:6px 0;border-bottom:1px solid var(--border-subtle);font-size:12.5px}
  .rd-kv li:last-child{border-bottom:0}
  .rd-kv span{color:var(--text-secondary)}
  .rd-kv code{font-size:11.5px;background:var(--bg-input);border-radius:5px;padding:1px 6px;overflow-wrap:anywhere;text-align:right}
  .rd-test-val{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
  .rd-test-val small{font-size:11.5px;color:var(--text-muted)}
  .rd-raw summary{cursor:pointer;font-size:12px;color:var(--text-muted)}
  .rd-raw pre{margin:8px 0 0;padding:10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-input);font-size:11.5px;overflow:auto;max-height:260px}
</style>
