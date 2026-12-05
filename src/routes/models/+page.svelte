<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { beforeNavigate, goto } from '$app/navigation';
  import AnimatedNumber from '$lib/AnimatedNumber.svelte';
  import Spark from '$lib/Spark.svelte';
  import { api, type DailyModelRow, type ModelStatsRow, type LeaderboardEvent } from '$lib/api';
  import { clearModelsScroll, saveModelsScroll, takeModelsScroll } from '$lib/modelsScroll';
  import {
    fmtCost,
    fmtCostExact,
    fmtTokens,
    fmtTokensExact,
    fmtTokensSplit,
    sourceSwatch,
    sourceLabel,
    modelSwatch,
    modelFlat,
  } from '$lib/format';
  import { readPref, writePref } from '$lib/prefs';

  const RANGES: [number, string][] = [
    [7, '7D'],
    [30, '30D'],
    [90, '90D'],
    [3650, 'ALL'],
  ];

  const METRICS: ['tokens' | 'cost' | 'calls', string][] = [
    ['tokens', 'Tokens'],
    ['cost', 'Cost'],
    ['calls', 'Calls'],
  ];

  const RANGE_LABEL: Record<number, string> = { 7: '7 days', 30: '30 days', 90: '90 days', 3650: 'all time' };

  const PREF_DAYS = 'tt.models.days';
  const PREF_METRIC = 'tt.models.metric';

  let days = $state(readPref(PREF_DAYS, 90, (v) => RANGES.some(([d]) => d === v)));
  let metric = $state(
    readPref<'tokens' | 'cost' | 'calls'>(PREF_METRIC, 'tokens', (v) => METRICS.some(([m]) => m === v)),
  );
  let rows = $state<ModelStatsRow[]>([]);
  let trendRows = $state<DailyModelRow[]>([]);
  let events = $state<LeaderboardEvent[]>([]);
  let activeDays = $state(0);
  let error = $state('');

  function metricVal(r: ModelStatsRow): number {
    if (metric === 'tokens') return r.tokens;
    if (metric === 'cost') return r.cost_usd ?? 0;
    return r.events;
  }

  function fmtMetric(n: number): string {
    if (metric === 'tokens') return fmtTokens(n);
    if (metric === 'cost') return fmtCost(n);
    return n.toLocaleString();
  }

  function fmtMetricExact(n: number): string {
    if (metric === 'tokens') return `${fmtTokensExact(n)} tokens`;
    if (metric === 'cost') return `${fmtCostExact(n)} est.`;
    return `${n.toLocaleString()} calls`;
  }

  // Commands run in parallel, so a load for an earlier range can resolve after
  // the current one; only the latest may write.
  let loadSeq = 0;

  async function load() {
    const seq = ++loadSeq;
    try {
      const [rs, trends, evs, ad] = await Promise.all([
        api.modelStats(days),
        api.dailyByModel(90),
        api.leaderboardEvents(days),
        api.activeDays(days),
      ]);
      if (seq !== loadSeq) return;
      rows = rs;
      trendRows = trends;
      events = evs;
      activeDays = ad;
      error = '';
      // Coming back from a model card: put the scroll where it was, in the same
      // frame the rows paint. Later loads (range pills, sync refreshes) never move it.
      if (pendingRestore) {
        pendingRestore = false;
        await tick();
        if (!destroyed && restoredY) window.scrollTo(0, restoredY);
      }
    } catch (e) {
      if (seq === loadSeq) error = String(e);
    }
  }

  // Only a return from a model card ("← All models" / history Back) lands back
  // where the reader stood without replaying the entrance. Visiting from any
  // other page — or clicking "Models" in the top nav — starts fresh at the top.
  const restoredY = takeModelsScroll();
  const returning = restoredY !== null;
  let pendingRestore = returning;
  let destroyed = false;

  beforeNavigate((nav) => {
    if (!nav.to) return; // the window is closing
    if (nav.to.route.id === '/models') return; // staying on the list
    pendingRestore = false;
    if (nav.to.route.id === '/models/[model]') {
      saveModelsScroll(window.scrollY);
    } else {
      clearModelsScroll();
    }
  });

  // Also the first load on mount — onMount only wires the sync refresh.
  $effect(() => {
    days;
    load();
  });

  // remember the chosen range / metric across visits
  $effect(() => {
    writePref(PREF_DAYS, days);
    writePref(PREF_METRIC, metric);
  });

  onMount(() => {
    const h = () => load();
    window.addEventListener('tt-sync', h);
    return () => {
      destroyed = true;
      window.removeEventListener('tt-sync', h);
    };
  });

  const sorted = $derived(
    metric === 'tokens'
      ? [...rows].sort((a, b) => b.tokens - a.tokens)
      : metric === 'cost'
        ? [...rows].sort((a, b) => (b.cost_usd ?? 0) - (a.cost_usd ?? 0))
        : [...rows].sort((a, b) => b.events - a.events),
  );

  const totalMetric = $derived(sorted.reduce((s, r) => s + metricVal(r), 0));
  const totalTokens = $derived(rows.reduce((s, r) => s + r.tokens, 0));
  const totalCost = $derived(rows.reduce((s, r) => s + (r.cost_usd ?? 0), 0));
  const totalEvents = $derived(rows.reduce((s, r) => s + r.events, 0));
  const totalOutput = $derived(rows.reduce((s, r) => s + r.output_tokens, 0));
  const costliest = $derived([...rows].sort((a, b) => (b.cost_usd ?? 0) - (a.cost_usd ?? 0))[0]);
  const metricLabel = $derived(metric === 'tokens' ? 'tokens' : metric === 'cost' ? 'cost' : 'calls');

  // per-model 90-day series for the trend sparkline column
  const trendByModel = $derived.by(() => {
    const map = new Map<string, Map<string, number>>();
    for (const r of trendRows) {
      let m = map.get(r.model);
      if (!m) {
        m = new Map();
        map.set(r.model, m);
      }
      m.set(r.date, r.tokens);
    }
    const out = new Map<string, number[]>();
    for (const [model, m] of map) {
      out.set(model, [...m.entries()].sort((a, b) => (a[0] < b[0] ? -1 : 1)).map(([, v]) => v));
    }
    return out;
  });

  const top6 = $derived(sorted.slice(0, 6));
  const maxTop6 = $derived(Math.max(1, ...top6.map(metricVal)));

  const topModelShare = $derived.by(() => {
    if (!sorted.length || !totalMetric) return null;
    const top = sorted[0];
    const val = metricVal(top);
    if (!val) return null;
    return {
      model: top.model,
      pct: Math.round((val / totalMetric) * 100),
      label: metric === 'tokens' ? 'tokens' : metric === 'cost' ? 'estimated spend' : 'model calls',
    };
  });

  function modelUrl(name: string): string {
    return '/models/' + encodeURIComponent(name);
  }

  function chipLabel(kind: LeaderboardEvent['kind']): string {
    switch (kind) {
      case 'overtake':
        return 'OVERTAKE';
      case 'record':
        return 'RECORD';
      case 'debut':
        return 'DEBUT';
      case 'first_seen':
        return 'SIGHTED';
      case 'promotion':
        return 'BIG 6';
      case 'demotion':
        return 'EXIT';
    }
  }

  function formatAction(ev: LeaderboardEvent): string {
    switch (ev.kind) {
      case 'overtake':
        return `passed ${ev.other_model ?? 'rival'} for #${ev.rank ?? '?'}`;
      case 'record':
        return 'new daily peak';
      case 'debut':
        return `entered top 5`;
      case 'first_seen':
        return 'first sighting';
      case 'promotion':
        return `enters Big 6 at #${ev.rank ?? '?'}${ev.other_model ? `, displacing ${ev.other_model}` : ''}`;
      case 'demotion':
        return `exits Big 6${ev.other_model ? ` (displaced by ${ev.other_model})` : ''}`;
    }
  }

  function formatStat(ev: LeaderboardEvent): string {
    switch (ev.kind) {
      case 'overtake':
        return `+${fmtTokens(ev.tokens)}`;
      case 'record':
        return `${fmtTokens(ev.tokens)}/d`;
      case 'debut':
        return fmtTokens(ev.tokens);
      case 'first_seen':
        return fmtTokens(ev.tokens);
      case 'promotion':
        return fmtTokens(ev.tokens);
      case 'demotion':
        return ev.tenure_days != null ? `${ev.tenure_days}d in Big 6` : fmtTokens(ev.tokens);
    }
  }

  interface SingleFeedItem {
    type: 'single';
    id: string;
    event: LeaderboardEvent;
  }

  interface GroupedOvertakeItem {
    type: 'grouped_overtake';
    id: string;
    model: string;
    date: string;
    tokens: number;
    overtakes: LeaderboardEvent[];
  }

  type FeedItem = SingleFeedItem | GroupedOvertakeItem;

  let expandedGroups = $state<Record<string, boolean>>({});

  function toggleGroup(id: string) {
    expandedGroups[id] = !expandedGroups[id];
  }

  // Let clicks on nested <a> links bubble to SvelteKit's client router instead of
  // calling stopPropagation() on the link (which forces a full document reload and
  // wipes session state like the saved scroll position).
  function fromLink(target: EventTarget | null): boolean {
    const el =
      target instanceof Element
        ? target
        : target instanceof Node
          ? target.parentElement
          : null;
    return Boolean(el?.closest('a'));
  }

  const feedItems = $derived.by(() => {
    const items: FeedItem[] = [];
    let i = 0;
    while (i < events.length) {
      const ev = events[i];
      if (ev.kind === 'overtake') {
        let j = i + 1;
        const group: LeaderboardEvent[] = [ev];
        while (
          j < events.length &&
          events[j].kind === 'overtake' &&
          events[j].date === ev.date &&
          events[j].model === ev.model
        ) {
          group.push(events[j]);
          j++;
        }

        if (group.length > 1) {
          const maxTokens = Math.max(...group.map((g) => g.tokens));
          items.push({
            type: 'grouped_overtake',
            id: `grp-${ev.model}-${ev.date}`,
            model: ev.model,
            date: ev.date,
            tokens: maxTokens,
            overtakes: group,
          });
          i = j;
        } else {
          items.push({
            type: 'single',
            id: `ev-${ev.model}-${ev.date}-${i}`,
            event: ev,
          });
          i++;
        }
      } else {
        items.push({
          type: 'single',
          id: `ev-${ev.model}-${ev.date}-${i}`,
          event: ev,
        });
        i++;
      }
    }
    return items;
  });

  function formatDateShort(d: string): string {
    if (!d) return '—';
    const parts = d.split('-');
    if (parts.length === 3) {
      const monthNames = ['JAN', 'FEB', 'MAR', 'APR', 'MAY', 'JUN', 'JUL', 'AUG', 'SEP', 'OCT', 'NOV', 'DEC'];
      const m = parseInt(parts[1], 10) - 1;
      const day = parseInt(parts[2], 10);
      if (m >= 0 && m < 12 && !isNaN(day)) {
        return `${monthNames[m]} ${day}`;
      }
    }
    return d;
  }
</script>

<div class="mframe" class:no-anim={returning}>
  <!-- header -->
  <div class="thd">
    <div class="hdtitle up">
      <h1>Models</h1>
      <div class="sub">{rows.length} models · {totalEvents.toLocaleString()} calls · {RANGE_LABEL[days]}</div>
    </div>

    {#if rows.length}
      <div class="hdstats up" style="animation-delay:60ms">
        <div class="hs hl">
          <div class="k">Top model</div>
          <div class="v name ell" title={sorted[0]?.model}>{sorted[0]?.model ?? '—'}</div>
          <div class="h ell">
            {totalMetric ? ((metricVal(sorted[0]) / totalMetric) * 100).toFixed(1) : 0}% of {metricLabel}
          </div>
        </div>
        <div class="hs">
          <div class="k">Costliest</div>
          <div class="v name ell" title={costliest?.model}>{costliest?.model ?? '—'}</div>
          <div class="h ell">{fmtCost(costliest?.cost_usd ?? null)} est.</div>
        </div>
        <div class="hs">
          <div class="k">Est. cost</div>
          <div class="v"><AnimatedNumber value={totalCost} format={fmtCost} /></div>
          <div class="h ell">{fmtTokens(totalTokens)} tokens</div>
        </div>
        <div class="hs">
          <div class="k">Avg tok / day</div>
          <div class="v">
            <AnimatedNumber value={activeDays ? totalTokens / activeDays : 0} format={(n) => fmtTokensSplit(n).value} />
            {#if activeDays}
              <span class="unit">{fmtTokensSplit(totalTokens / activeDays).unit || ' '}</span>
            {/if}
          </div>
          <div class="h ell">{activeDays} active day{activeDays !== 1 ? 's' : ''}</div>
        </div>
      </div>
    {/if}

    <div class="pillsrow up" style="animation-delay:120ms">
      <div class="pills">
        {#each RANGES as [d, label]}
          <button class="pill" class:on={days === d} onclick={() => (days = d)}>{label}</button>
        {/each}
      </div>
      <div class="pills">
        {#each METRICS as [m, label]}
          <button class="pill" class:on={metric === m} onclick={() => (metric = m)}>{label}</button>
        {/each}
      </div>
    </div>
  </div>

  {#if error}
    <div class="errpad"><p class="error">{error}</p></div>
  {:else if !rows.length}
    <div class="loading">no models recorded yet</div>
  {:else}
    <!-- bars + donut -->
    <div class="mcharts">
      <div class="mbars">
        <h3><span>{metricLabel === 'calls' ? 'Call share' : metricLabel === 'cost' ? 'Cost share' : 'Token share'} — top 6</span></h3>
        {#each top6 as r, i}
          <div class="rankbar up" style="animation-delay:{i * 50}ms">
            <span class="chip" style="background:{modelSwatch(r.model, i)}">{i + 1}</span>
            <span class="nm" title={r.model}>{r.model}</span>
            <span class="tr" data-tip="{r.model} · {fmtMetricExact(metricVal(r))}">
              <div
                class="gw"
                style="width:{Math.max(2, Math.round((metricVal(r) / maxTop6) * 100))}%;background:{modelSwatch(r.model, i)};animation-delay:{100 + i * 50}ms"
              ></div>
            </span>
            <b><AnimatedNumber value={metricVal(r)} format={fmtMetric} duration={1100} /></b>
            <span class="pct">{totalMetric ? ((metricVal(r) / totalMetric) * 100).toFixed(0) : 0}%</span>
          </div>
        {/each}
      </div>
      <div class="feed">
        <div class="feedhd">
          <h3>
            <span class="live-tag"><i class="live-dot"></i>LEADERBOARD</span>
            <span class="range-sub">· {RANGE_LABEL[days]}</span>
          </h3>
        </div>
        {#if !events.length}
          <div class="loading feed-empty">no leaderboard events in this period</div>
        {:else}
          <div class="feedlist">
            {#each feedItems as item, i}
              {#if item.type === 'single'}
                {@const ev = item.event}
                <div class="feedrow up" style="animation-delay:{Math.min(300, i * 25)}ms">
                  <span class="fchip {ev.kind}">{chipLabel(ev.kind)}</span>
                  <span class="fbody">
                    {#if ev.kind === 'overtake'}
                      <a class="fmodel" style="color:{modelFlat(ev.model, 0)}" href={modelUrl(ev.model)} title={ev.model}>{ev.model}</a>
                      <span class="fverb">passed</span>
                      {#if ev.other_model}
                        <a class="fother" style="color:{modelFlat(ev.other_model, 1)}" href={modelUrl(ev.other_model)} title={ev.other_model}>{ev.other_model}</a>
                      {/if}
                    {:else if ev.kind === 'promotion'}
                      <a class="fmodel" style="color:{modelFlat(ev.model, 0)}" href={modelUrl(ev.model)} title={ev.model}>{ev.model}</a>
                      <span class="fact">enters Big 6 at #{ev.rank ?? '?'}</span>
                      {#if ev.other_model}
                        <span class="fverb">displacing</span>
                        <a class="fother" style="color:{modelFlat(ev.other_model, 1)}" href={modelUrl(ev.other_model)} title={ev.other_model}>{ev.other_model}</a>
                      {/if}
                    {:else if ev.kind === 'demotion'}
                      <a class="fmodel" style="color:{modelFlat(ev.model, 0)}" href={modelUrl(ev.model)} title={ev.model}>{ev.model}</a>
                      <span class="fact">exits Big 6</span>
                      {#if ev.other_model}
                        <span class="fverb">displaced by</span>
                        <a class="fother" style="color:{modelFlat(ev.other_model, 1)}" href={modelUrl(ev.other_model)} title={ev.other_model}>{ev.other_model}</a>
                      {/if}
                    {:else}
                      <a class="fmodel" style="color:{modelFlat(ev.model, 0)}" href={modelUrl(ev.model)} title={ev.model}>{ev.model}</a>
                      <span class="fact">{formatAction(ev)}</span>
                    {/if}
                  </span>
                  <span class="fstat" class:plus={ev.kind === 'overtake'}>
                    {formatStat(ev)}
                  </span>
                  <span class="fdate">{formatDateShort(ev.date)}</span>
                </div>
              {:else}
                <!-- Grouped multi-overtake summary row -->
                <div
                  class="feedrow up grp-row"
                  class:expanded={expandedGroups[item.id]}
                  style="animation-delay:{Math.min(300, i * 25)}ms"
                  onclick={(e) => {
                    if (!fromLink(e.target)) toggleGroup(item.id);
                  }}
                  role="button"
                  tabindex="0"
                  onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && toggleGroup(item.id)}
                >
                  <span class="fchip overtake">OVERTAKE</span>
                  <span class="fbody">
                    <a
                      class="fmodel"
                      style="color:{modelFlat(item.model, 0)}"
                      href={modelUrl(item.model)}
                      title={item.model}
                    >
                      {item.model}
                    </a>
                    <span class="fverb">passed {item.overtakes.length} models</span>
                    <span class="fchevron" class:open={expandedGroups[item.id]}>▶</span>
                  </span>
                  <span class="fstat plus">+{fmtTokens(item.tokens)}</span>
                  <span class="fdate">{formatDateShort(item.date)}</span>
                </div>

                <!-- Tree branches for individual passed models -->
                {#if expandedGroups[item.id]}
                  <div class="tree-container up">
                    {#each item.overtakes as sub}
                      <div class="tree-row">
                        <span class="fverb">passed</span>
                        {#if sub.other_model}
                          <a
                            class="fother"
                            style="color:{modelFlat(sub.other_model, 1)}"
                            href={modelUrl(sub.other_model)}
                            title={sub.other_model}
                          >
                            {sub.other_model}
                          </a>
                        {/if}
                        <span class="fstat sub-stat plus">+{fmtTokens(sub.tokens)}</span>
                      </div>
                    {/each}
                  </div>
                {/if}
              {/if}
            {/each}
          </div>
        {/if}
      </div>
    </div>

    <!-- dense table -->
    <div class="tw">
      <table>
        <thead>
          <tr>
            <th>#</th>
            <th>Model</th>
            <th>Sources</th>
            <th class="num">Calls</th>
            <th class="num">Tokens</th>
            <th class="num">In / Out</th>
            <th class="num">Avg/day</th>
            <th>90d trend</th>
            <th class="num">Est. cost</th>
            <th class="num">Share</th>
          </tr>
        </thead>
        <tbody>
          {#each sorted as r, i}
            {@const trend = trendByModel.get(r.model)}
            {@const color = modelSwatch(r.model, i)}
            <tr
              class="up"
              style="animation-delay:{i * 45}ms; cursor:pointer"
              onclick={(e) => {
                if (!fromLink(e.target)) goto(modelUrl(r.model));
              }}
            >
              <td class="rk"><span class="chip" style="background:{color}">{i + 1}</span></td>
              <td>
                <a class="modellink" href={modelUrl(r.model)}>{r.model}</a>
                {#if r.sources.length}
                  <div class="tagrow">
                    {#each r.sources as s}
                      <span class="stag"><i style="background:{sourceSwatch(s)}"></i>{sourceLabel(s)}</span>
                    {/each}
                  </div>
                {/if}
              </td>
              <td class="srccount">{r.sources.length} src</td>
              <td class="num">{r.events.toLocaleString()}</td>
              <td class="num">
                {fmtTokens(r.tokens)}
                <div class="breakdown">{r.sessions.toLocaleString()} sessions</div>
              </td>
              <td class="num inout">
                {fmtTokens(r.input_tokens)} in<br />{fmtTokens(r.output_tokens)} out
              </td>
              <td class="num">{r.active_days ? fmtTokens(r.tokens / r.active_days) : '—'}</td>
              <td>
                {#if trend && trend.length > 1}
                  <Spark values={trend} width={94} height={20} color={modelFlat(r.model, i)} delay={200 + i * 45} animate={!returning} />
                {:else}
                  <span class="dim">—</span>
                {/if}
              </td>
              <td class="num">{fmtCost(r.cost_usd)}</td>
              <td class="num">
                <span class="shbar">
                  <div class="gw" style="width:{totalMetric ? Math.max(2, (metricVal(r) / totalMetric) * 100) : 0}%;background:{color};animation-delay:{i * 45}ms"></div>
                </span>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>

    <!-- note band -->
    {#if topModelShare !== null}
      <div class="noteband up" style="animation-delay:400ms">
        <span class="fg">NOTE</span>
        <p><b>{topModelShare.model}</b> accounts for <b>{topModelShare.pct}%</b> of your {topModelShare.label} in this period.</p>
      </div>
    {/if}
  {/if}
</div>

<style>
  .mframe {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  /* a return lands instantly where the reader stood; the staggered entrance
     would hide the rows they came back to for over a second */
  .mframe.no-anim .up,
  .mframe.no-anim .gw {
    animation: none;
  }

  .thd {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: end;
    column-gap: clamp(18px, 1.6vw, 30px);
    padding: 13px clamp(22px, 1.8vw, 40px) 12px;
    border-bottom: 2px solid var(--ink);
  }
  /* the title block spans the row so its two lines land on the stat stack's
     label and hint rows instead of floating between them */
  .hdtitle {
    align-self: stretch;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
  }
  .hdtitle h1 { font-size: clamp(28px, 2vw, 40px); letter-spacing: -0.8px; margin: 0; }
  .hdtitle .sub {
    font: 400 clamp(9.5px, 0.72vw, 11px)/1.3 var(--font-mono);
    opacity: 0.55;
    margin: 7px 0 0;
    letter-spacing: 0.6px;
  }

  .hdstats {
    display: grid;
    grid-template-columns: 1.35fr 1.35fr 0.9fr 1fr;
    min-width: 0;
  }
  .hs {
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    min-width: 0;
    padding-left: clamp(12px, 1.1vw, 18px);
    border-left: 1px solid var(--hair);
  }
  .hs.hl { border-left: 2px solid var(--org); }
  .hs .k {
    font: 600 clamp(9px, 0.7vw, 11px)/1 var(--font-ui);
    letter-spacing: 1.3px;
    text-transform: uppercase;
    opacity: 0.55;
  }
  .hs .v {
    font: 400 clamp(20px, 1.5vw, 26px)/1 var(--font-disp);
    min-height: clamp(20px, 1.5vw, 26px);
    margin-top: 6px;
    letter-spacing: -0.5px;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .hs .v.name {
    font-family: var(--font-ui);
    font-weight: 700;
    font-size: clamp(12px, 0.95vw, 15px);
    line-height: clamp(20px, 1.5vw, 26px);
    letter-spacing: 0;
  }
  .hs .v .unit { color: var(--org); font-size: 0.6em; }
  .hs .h { font: 400 clamp(9.5px, 0.72vw, 11px)/1.3 var(--font-mono); margin-top: 5px; opacity: 0.45; }

  .pillsrow { display: flex; gap: 12px; flex-wrap: wrap; justify-content: flex-end; align-self: center; }

  .errpad { padding: 20px 22px; }

  .mcharts { display: grid; grid-template-columns: 1.3fr 0.7fr; border-bottom: 2px solid var(--ink); }
  .mbars { padding: 14px clamp(22px, 1.8vw, 40px) 15px; border-right: 2px solid var(--ink); }
  .mbars h3 {
    font: 600 11px/1 var(--font-ui);
    letter-spacing: 1.6px;
    text-transform: uppercase;
    margin: 0 0 11px;
    display: flex;
    justify-content: space-between;
  }
  .feed { padding: 14px 18px 10px; display: flex; flex-direction: column; min-height: 0; max-height: 240px; }
  .feedhd {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 8px;
    gap: 8px;
  }
  .feedhd h3 {
    font: 600 11px/1 var(--font-ui);
    letter-spacing: 1.6px;
    text-transform: uppercase;
    margin: 0;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .live-tag {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--ink);
    font-weight: 700;
  }
  .live-dot {
    width: 6px;
    height: 6px;
    background: var(--org);
    display: inline-block;
    animation: tt-pulse 1.8s cubic-bezier(0.4, 0, 0.6, 1) infinite;
  }
  .range-sub {
    font: 500 10px/1 var(--font-mono);
    color: var(--dim);
    letter-spacing: 0.8px;
  }

  .feedlist { flex: 1; min-height: 0; overflow-y: auto; overflow-x: hidden; }
  .feed-empty { padding: 30px 10px; }

  .feedrow {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 32px;
    padding: 0 6px;
    border-bottom: 1px solid var(--hair);
    font-size: 11.5px;
    border-left: 2px solid transparent;
    transition: background 0.12s, border-left-color 0.12s;
  }
  .feedrow:last-child { border-bottom: none; }
  .feedrow:hover {
    background: rgba(13, 13, 11, 0.04);
    border-left-color: var(--org);
  }

  .fchip {
    font: 700 8.5px/1 var(--font-mono);
    letter-spacing: 0.6px;
    text-transform: uppercase;
    padding: 3px 5px;
    flex: none;
    width: 70px;
    text-align: center;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .fchip.overtake { background: var(--mag); color: #fff; }
  .fchip.record { background: var(--acd); color: var(--ink); }
  .fchip.debut { background: var(--vio); color: #fff; }
  .fchip.first_seen { background: var(--cyn); color: var(--ink); }
  .fchip.promotion { background: var(--blu); color: #fff; }
  .fchip.demotion { background: #6b7280; color: #fff; }

  .fbody {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
  }
  .fmodel {
    font: 700 12px/1.2 var(--font-ui);
    text-decoration: none;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    flex-shrink: 0;
    max-width: 140px;
  }
  .fmodel:hover { text-decoration: underline; }

  .fverb {
    font: 600 11px/1 var(--font-ui);
    color: var(--ink);
    opacity: 0.82;
    flex: none;
    letter-spacing: 0.2px;
  }
  .fother {
    font: 600 11.5px/1.2 var(--font-ui);
    text-decoration: none;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    flex-shrink: 1;
    min-width: 0;
    opacity: 0.8;
  }
  .fother:hover { opacity: 1; text-decoration: underline; }

  .fact {
    font: 600 11px/1 var(--font-ui);
    color: var(--ink);
    opacity: 0.82;
    letter-spacing: 0.2px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    flex-shrink: 1;
    min-width: 0;
  }

  .fstat {
    font: 600 11px/1 var(--font-mono);
    color: var(--ink);
    text-align: right;
    flex: none;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .fstat.plus { color: var(--ink); }

  .fdate {
    font: 500 9.5px/1 var(--font-mono);
    color: var(--dim);
    flex: none;
    text-align: right;
    margin-left: 2px;
    white-space: nowrap;
    letter-spacing: 0.4px;
    width: 44px;
  }

  .grp-row {
    cursor: pointer;
    user-select: none;
  }
  .grp-row.expanded {
    background: rgba(13, 13, 11, 0.03);
    border-left-color: var(--mag);
  }

  .fchevron {
    font-size: 7.5px;
    color: var(--dim);
    display: inline-block;
    transition: transform 0.15s ease, color 0.15s;
    margin-left: 2px;
    line-height: 1;
    flex: none;
  }
  .fchevron.open {
    transform: rotate(90deg);
    color: var(--ink);
  }

  /* Tree container & branches */
  .tree-container {
    position: relative;
    background: rgba(13, 13, 11, 0.025);
    border-bottom: 1px solid var(--hair);
  }
  .tree-container::before {
    content: '';
    position: absolute;
    left: 18px;
    top: 0;
    bottom: 14px;
    width: 1.5px;
    background: var(--hair);
  }
  .tree-row {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 28px;
    padding: 0 10px 0 34px;
    font-size: 11px;
  }
  .tree-row::before {
    content: '';
    position: absolute;
    left: 18px;
    top: 13.5px;
    width: 10px;
    height: 1.5px;
    background: var(--hair);
  }
  .tree-row:hover {
    background: rgba(13, 13, 11, 0.03);
  }
  .sub-stat {
    margin-left: auto;
    font-size: 10.5px;
  }

  .tw { flex: 1; min-height: 0; overflow: auto; }
  .tw td { padding: clamp(8px, 1vh, 17px) 12px; }

  .rk { width: 34px; text-align: center; padding-left: 6px; padding-right: 6px; }
  .srccount { font: 500 11px var(--font-mono); opacity: 0.6; }
  .inout { font-size: 10.5px; line-height: 1.5; }
  .breakdown { font: 400 9px/1 var(--font-mono); opacity: 0.45; margin-top: 3px; letter-spacing: 0.3px; }
  .dim { opacity: 0.35; }

  .stag {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font: 600 9px/1 var(--font-mono);
    letter-spacing: 0.6px;
    text-transform: uppercase;
    padding: 3px 6px;
    border: 1px solid var(--hair);
    background: rgba(13, 13, 11, 0.05);
    color: var(--ink);
  }
  .stag i {
    width: 6px;
    height: 6px;
    display: inline-block;
    flex: none;
  }

  .shbar { height: 9px; background: var(--hair); width: 64px; display: inline-block; vertical-align: middle; }
  .shbar > div { height: 100%; }

  .modellink { color: var(--ink); font-weight: 600; font-size: 12.5px; text-decoration: none; }
  .modellink:hover { color: var(--org); text-decoration: underline; }

  .noteband {
    border-left: none;
    border-right: none;
    border-bottom: none;
    border-top: 2px solid var(--ink);
  }

  @media (max-width: 1200px) {
    .thd { grid-template-columns: minmax(0, 1fr) auto; row-gap: 12px; }
    .hdtitle { grid-column: 1; grid-row: 1; }
    .pillsrow { grid-column: 2; grid-row: 1; }
    .hdstats { grid-column: 1 / -1; grid-row: 2; border-top: 1px solid var(--hair); padding-top: 11px; }
  }

  @media (max-width: 900px) {
    .mcharts { grid-template-columns: 1fr; }
    .mbars { border-right: none; border-bottom: 2px solid var(--ink); }
    .feed { border-bottom: 2px solid var(--ink); max-height: 280px; }
  }
</style>
