<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { beforeNavigate } from '$app/navigation';
  import { page } from '$app/stores';
  import type { EChartsOption } from 'echarts';
  import Chart from '$lib/Chart.svelte';
  import AnimatedNumber from '$lib/AnimatedNumber.svelte';
  import AchievementIcon from '$lib/AchievementIcon.svelte';
  import { api, type ModelDetail, type Achievement, type Big6History } from '$lib/api';
  import { armModelsScroll, clearModelsScroll } from '$lib/modelsScroll';
  import {
    fmtCost,
    fmtDate,
    fmtDateTime,
    fmtTokens,
    familyFor,
    modelColor,
    MIX_COLORS,
    REASONING_COLOR,
    sourceSwatch,
    sourceLabel,
    basename,
    achColor,
    markedColors,
  } from '$lib/format';
  import { TOOLTIP, ANIM, donutSeries } from '$lib/chartTheme';
  import { singleDailyColumns, singleDailyOption } from '$lib/dailyColumns';
  import { readPref, writePref } from '$lib/prefs';

  const RANGES: [number, string][] = [
    [7, '7D'],
    [30, '30D'],
    [90, '90D'],
    [3650, 'ALL'],
  ];

  const RANGE_LABEL: Record<number, string> = {
    7: '7-day',
    30: '30-day',
    90: '90-day',
    3650: 'all-time',
  };

  const PREF_DAYS = 'tt.models.days';

  let days = $state(readPref(PREF_DAYS, 90, (v) => RANGES.some(([d]) => d === v)));
  let detail = $state<ModelDetail | null>(null);
  let achievements = $state<Achievement[]>([]);
  let big6 = $state<Big6History | null>(null);
  let projectColors = $state<Record<string, string>>({});
  let error = $state('');
  let loading = $state(true);

  const name = $derived($page.params.model ?? '');

  // Commands run in parallel, so the model just left (or an earlier range) can
  // resolve after the current one; only the latest load may write.
  let loadSeq = 0;

  async function load() {
    if (!name) return;
    const seq = ++loadSeq;
    if (!detail) loading = true;
    try {
      const [d, achs, b6, colors] = await Promise.all([
        api.modelDetail(name, days),
        api.modelAchievements(name),
        api.modelBig6(name),
        api.projectColors(),
      ]);
      if (seq !== loadSeq) return;
      detail = d;
      achievements = achs;
      big6 = b6;
      projectColors = markedColors(colors);
      error = '';
    } catch (e) {
      if (seq === loadSeq) error = String(e);
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  $effect(() => {
    name;
    days;
    untrack(() => {
      // must not be reactive dependencies: load() assigns a fresh `detail`
      // object every call, which would re-run this effect forever
      if (detail && detail.model !== name) {
        detail = null;
        achievements = [];
        big6 = null;
      }
      load();
    });
  });

  $effect(() => {
    writePref(PREF_DAYS, days);
  });

  function isBacklinkClick(target: EventTarget | null): boolean {
    const el =
      target instanceof Element
        ? target
        : target instanceof Node
          ? target.parentElement
          : null;
    return Boolean(el?.closest('a[data-models-back]'));
  }

  // Only the in-page "← All models" link (or history Back) restores the list's
  // scroll position. Clicking "Models" in the top nav — or leaving for another
  // section — clears the bookmark so the list opens at the top.
  beforeNavigate((nav) => {
    if (!nav.to) return;
    if (nav.to.route.id === '/models/[model]') return;
    if (nav.to.route.id === '/models') {
      const fromBacklink = nav.type === 'link' && isBacklinkClick(nav.event?.target ?? null);
      if (fromBacklink || nav.type === 'popstate') {
        armModelsScroll();
      } else {
        clearModelsScroll();
      }
    } else {
      clearModelsScroll();
    }
  });

  onMount(() => {
    const h = () => load();
    window.addEventListener('tt-sync', h);
    return () => window.removeEventListener('tt-sync', h);
  });

  const usagePct = $derived.by(() => {
    if (!detail || !detail.total_window_tokens) return null;
    return ((detail.tokens / detail.total_window_tokens) * 100).toFixed(1);
  });

  const donutOption = $derived.by(() => {
    if (!detail || !detail.tokens) return undefined;
    const reasoning = detail.reasoning_tokens ?? 0;
    const textOutput = Math.max(0, detail.output_tokens - reasoning);
    const data = [
      { name: 'Input', value: detail.input_tokens, itemStyle: { color: MIX_COLORS[0] } },
      { name: 'Output', value: textOutput, itemStyle: { color: MIX_COLORS[1] } },
      { name: 'Reasoning', value: reasoning, itemStyle: { color: REASONING_COLOR } },
    ].filter((d) => d.value > 0);
    if (!data.length) return undefined;
    return {
      backgroundColor: 'transparent',
      ...ANIM,
      tooltip: {
        ...TOOLTIP,
        formatter: (p: any) => `${p.name}<br/>${fmtTokens(p.value)} (${p.percent}%)`,
      },
      series: [donutSeries(data)],
    } satisfies EChartsOption;
  });

  // Big-6 run dates are UTC calendar days ("YYYY-MM-DD"), same as the leaderboard.
  function fmtDay(d: string): string {
    return new Date(`${d}T00:00:00Z`).toLocaleDateString(undefined, {
      day: 'numeric',
      month: 'short',
      year: 'numeric',
      timeZone: 'UTC',
    });
  }

  // All-time Big-6 record — kept here because the leaderboard feed ages a
  // model's entry/exit events out once newer ones crowd them past its limit.
  const big6Card = $derived.by(() => {
    if (!big6 || !big6.stints.length) return null;
    const last = big6.stints[big6.stints.length - 1];
    const runs = big6.stints.length;
    const status = last.exited ? `out since ${fmtDay(last.exited)}` : `in now · since ${fmtDay(last.entered)}`;
    const extra = runs > 1 ? ` · ${runs} runs, longest ${big6.longest_days}d` : '';
    const tip = big6.stints
      .map((s) => `${fmtDay(s.entered)} → ${s.exited ? fmtDay(s.exited) : 'now'} · ${s.days}d`)
      .join('\n');
    return { current: !last.exited, total: big6.total_days, hint: status + extra, tip };
  });

  const dayCols = $derived(singleDailyColumns(detail?.daily ?? []));
  const dailyOption = $derived(
    detail ? singleDailyOption(dayCols, modelColor(detail.model, 0)) : undefined,
  );
</script>

<div class="mcframe">
  {#if error}
    <div class="errpad"><p class="error">{error}</p></div>
  {:else if loading}
    <div class="loading" style="padding:40px">loading model card…</div>
  {:else if !detail}
    <div class="thd">
      <div class="up">
        <a class="backlink" href="/models" data-models-back>← All models</a>
        <h1>{name}</h1>
        <div class="sub">No usage recorded for this model</div>
      </div>
    </div>
  {:else}
    <!-- Header -->
    <div class="thd">
      <div class="up">
        <a class="backlink" href="/models" data-models-back>← All models</a>
        <h1>{detail.model}</h1>
        <div class="sub">
          {detail.events.toLocaleString()} calls across
          {detail.by_source.length} harness{detail.by_source.length !== 1 ? 'es' : ''}
          ·
          <a class="familylink" href={'/families/' + encodeURIComponent(familyFor(detail.model))}>
            {familyFor(detail.model)} family
          </a>
          {#if detail.first_ts}
            · since {fmtDate(detail.first_ts)}
          {/if}
        </div>
      </div>
      <div class="pills up">
        {#each RANGES as [d, label]}
          <button class="pill" class:on={days === d} onclick={() => (days = d)}>{label}</button>
        {/each}
      </div>
    </div>

    <!-- Cards Row 1 -->
    <div class="mcards">
      <div class="mc up">
        <div class="k">Total tokens</div>
        <div class="v"><AnimatedNumber value={detail.tokens} format={fmtTokens} /></div>
        <div class="h">
          {fmtTokens(detail.input_tokens)} in · {fmtTokens(detail.output_tokens)} out{#if detail.reasoning_tokens} · {fmtTokens(detail.reasoning_tokens)} reasoning{/if}
        </div>
      </div>
      <div class="mc up" style="animation-delay:60ms">
        <div class="k">Est. cost</div>
        <div class="v"><AnimatedNumber value={detail.cost_usd ?? 0} format={fmtCost} /></div>
        <div class="h">API list price equivalent</div>
      </div>
      <div class="mc up" style="animation-delay:120ms">
        <div class="k">Calls</div>
        <div class="v"><AnimatedNumber value={detail.events} /></div>
        <div class="h">{detail.sessions.toLocaleString()} session{detail.sessions !== 1 ? 's' : ''}</div>
      </div>
      <div class="mc up" style="animation-delay:180ms">
        <div class="k">Avg tok / day</div>
        <div class="v">
          <AnimatedNumber value={detail.active_days ? detail.tokens / detail.active_days : 0} format={fmtTokens} />
        </div>
        <div class="h">{detail.active_days} active day{detail.active_days !== 1 ? 's' : ''}</div>
      </div>
      {#if usagePct !== null}
        <div class="mc hl up" style="animation-delay:240ms">
          <div class="k">Share of usage</div>
          <div class="v"><AnimatedNumber value={Number(usagePct)} format={(n) => `${n.toFixed(1)}%`} /></div>
          <div class="h">of {RANGE_LABEL[days] ?? `${days}-day`} tokens</div>
        </div>
      {/if}
    </div>

    <!-- Cards Row 2 -->
    <div class="mcards subcards">
      <div class="mc up">
        <div class="k">First recorded</div>
        <div class="v sm">{fmtDateTime(detail.first_ts)}</div>
      </div>
      <div class="mc up" style="animation-delay:60ms">
        <div class="k">Last used</div>
        <div class="v sm">{fmtDateTime(detail.last_ts)}</div>
      </div>
      <div class="mc up" style="animation-delay:120ms">
        <div class="k">Active days</div>
        <div class="v sm"><AnimatedNumber value={detail.active_days} /></div>
        <div class="h">{detail.current_streak}d streak · {detail.longest_streak}d peak</div>
      </div>
      {#if big6Card}
        <div class="mc up" style="animation-delay:180ms" title={`All-time Big 6 runs\n${big6Card.tip}`}>
          <div class="k">Time in Big 6</div>
          <div class="v sm">
            <AnimatedNumber value={big6Card.total} format={(n) => `${Math.round(n)}d`} />{#if big6Card.current}<span class="b6now">IN</span>{/if}
          </div>
          <div class="h">{big6Card.hint}</div>
        </div>
      {/if}
      {#if detail.peak_day}
        <div class="mc up" style="animation-delay:240ms">
          <div class="k">Peak day</div>
          <div class="v sm">{detail.peak_day}</div>
          <div class="h">{fmtTokens(detail.peak_day_tokens)} tokens</div>
        </div>
      {/if}
    </div>

    <!-- Charts -->
    <div class="mcharts">
      <div class="mplot up">
        <h2>Daily usage</h2>
        {#if dailyOption}
          <Chart option={dailyOption} height={260} />
        {:else}
          <div class="loading">no data</div>
        {/if}
      </div>
      <div class="mdonut up" style="animation-delay:80ms">
        <h2>Token mix</h2>
        {#if donutOption}
          <Chart option={donutOption} height={230} />
        {:else}
          <div class="loading">no data</div>
        {/if}
      </div>
    </div>

    <!-- By harness table -->
    {#if detail.by_source.length}
      <div class="dtable-sec up">
        <h2>By harness</h2>
        <div class="tw">
          <table>
            <thead>
              <tr>
                <th>Source</th>
                <th class="num">Tokens</th>
                <th class="num">Calls</th>
                <th class="num">Sessions</th>
                <th class="num">Est. cost</th>
              </tr>
            </thead>
            <tbody>
              {#each detail.by_source as s}
                <tr>
                  <td>
                    <span class="stag"><i style="background:{sourceSwatch(s.source)}"></i>{sourceLabel(s.source)}</span>
                  </td>
                  <td class="num">{fmtTokens(s.tokens)}</td>
                  <td class="num">{s.events.toLocaleString()}</td>
                  <td class="num">{s.sessions.toLocaleString()}</td>
                  <td class="num">{fmtCost(s.cost_usd)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}

    <!-- Projects table -->
    {#if detail.by_project.length}
      <div class="dtable-sec up">
        <h2>Projects worked on</h2>
        <div class="tw">
          <table>
            <thead>
              <tr>
                <th>Project</th>
                <th class="num">Tokens</th>
                <th class="num">Calls</th>
                <th class="num">Sessions</th>
                <th class="num">Est. cost</th>
                <th class="num">First used</th>
                <th class="num">Last used</th>
              </tr>
            </thead>
            <tbody>
              {#each detail.by_project as p}
                <tr>
                  <td>
                    <div class="pname">
                      {#if projectColors[p.project]}
                        <span class="pchip" style="background:{projectColors[p.project]}"></span>
                      {/if}
                      {basename(p.project)}
                    </div>
                    {#if p.project !== basename(p.project)}
                      <div class="path ell">{p.project}</div>
                    {/if}
                  </td>
                  <td class="num">{fmtTokens(p.tokens)}</td>
                  <td class="num">{p.events.toLocaleString()}</td>
                  <td class="num">{p.sessions.toLocaleString()}</td>
                  <td class="num">{fmtCost(p.cost_usd)}</td>
                  <td class="num muted">{fmtDate(p.first_ts)}</td>
                  <td class="num muted">{fmtDate(p.last_ts)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}

    <!-- Achievements -->
    {#if achievements.length}
      <div class="dtable-sec up">
        <h2>Achievements</h2>
        <div class="ach-grid">
          {#each achievements as a, i}
            <div
              class="ach-card up"
              style="border-left-color: {achColor(a)}; animation-delay: {Math.min(i * 40, 400)}ms"
            >
              <div class="ach-head">
                <span class="ach-icon-wrap" style="color: {achColor(a)}">
                  <AchievementIcon kind={a.kind} size={15} />
                </span>
                <span class="ach-title">{a.title}</span>
              </div>
              <div class="ach-val" title={a.value}>
                {a.kind === 'first_project' ? basename(a.value) : a.value}
              </div>
              <div class="ach-date">
                {#if a.earned_ts}
                  Earned {fmtDate(a.earned_ts)}
                {:else}
                  Current standing
                {/if}
              </div>
            </div>
          {/each}
        </div>
      </div>
    {/if}
  {/if}
</div>

<style>
  .mcframe {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  .thd {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
    padding: 16px clamp(22px, 1.8vw, 40px) 14px;
    border-bottom: 2px solid var(--ink);
    flex-wrap: wrap;
  }
  .backlink {
    display: inline-block;
    font: 600 10px/1 var(--font-mono);
    letter-spacing: 1px;
    text-transform: uppercase;
    color: var(--dim);
    margin-bottom: 8px;
  }
  .backlink:hover {
    color: var(--org);
  }
  .familylink {
    color: inherit;
    text-decoration: none;
    border-bottom: 1px solid currentColor;
  }
  .familylink:hover {
    color: var(--org);
    border-color: var(--org);
  }
  .thd h1 {
    margin: 0;
    font-size: clamp(24px, 2.2vw, 36px);
    line-height: 1.15;
    letter-spacing: -0.5px;
    word-break: break-all;
  }
  .thd .sub {
    font: 400 11px/1 var(--font-mono);
    opacity: 0.55;
    margin-top: 6px;
    letter-spacing: 0.6px;
    margin-bottom: 0;
  }

  .errpad { padding: 20px 22px; }

  .mcards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
    border-bottom: 2px solid var(--ink);
  }
  .mc {
    padding: clamp(12px, 1.2vh, 20px) clamp(16px, 1.2vw, 24px);
    border-right: 2px solid var(--ink);
    min-width: 0;
  }
  .mc:last-child { border-right: none; }
  .mc .k { font: 600 clamp(9px, 0.7vw, 12px)/1 var(--font-ui); letter-spacing: 1.3px; text-transform: uppercase; opacity: 0.55; }
  .mc .v { font: 400 clamp(24px, 2vw, 40px)/1 var(--font-disp); margin-top: 8px; letter-spacing: -1px; font-variant-numeric: tabular-nums; }
  .mc .v.sm { font-size: clamp(14px, 1.1vw, 20px); font-family: var(--font-mono); font-weight: 600; letter-spacing: 0; margin-top: 10px; }
  .mc .h { font: 400 clamp(10px, 0.75vw, 12px)/1.3 var(--font-mono); margin-top: 7px; opacity: 0.48; }
  .mc.hl { background: var(--org); color: #fff; }
  .b6now {
    display: inline-block;
    margin-left: 8px;
    padding: 2px 5px;
    vertical-align: 2px;
    font: 700 9px/1 var(--font-mono);
    letter-spacing: 1px;
    background: var(--blu);
    color: #fff;
  }
  .mc.hl .k, .mc.hl .h { opacity: 0.82; }

  .subcards {
    background: rgba(13, 13, 11, 0.02);
  }

  .mcharts {
    display: grid;
    grid-template-columns: 1.3fr 0.7fr;
    border-bottom: 2px solid var(--ink);
  }
  .mplot {
    padding: 16px clamp(22px, 1.8vw, 40px) 18px;
    border-right: 2px solid var(--ink);
  }
  .mdonut {
    padding: 16px 20px 18px;
  }
  .mplot h2, .mdonut h2, .dtable-sec h2 {
    font: 600 11px/1 var(--font-ui);
    letter-spacing: 1.6px;
    text-transform: uppercase;
    margin: 0 0 12px;
  }

  .dtable-sec {
    border-bottom: 2px solid var(--ink);
    padding: 16px 0 0;
  }
  .dtable-sec:last-child {
    border-bottom: none;
  }
  .dtable-sec h2 {
    padding: 0 clamp(22px, 1.8vw, 40px);
  }

  .tw {
    width: 100%;
    overflow-x: auto;
  }
  .tw td {
    padding: clamp(8px, 1vh, 15px) clamp(22px, 1.8vw, 40px);
  }
  .tw th {
    padding: 9px clamp(22px, 1.8vw, 40px);
  }
  .pname {
    font-weight: 600;
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .pchip {
    display: inline-block;
    width: 8px;
    height: 8px;
    flex: none;
    border: 1px solid var(--ink);
  }
  .path {
    font: 400 10.5px/1.3 var(--font-mono);
    opacity: 0.55;
    margin-top: 2px;
  }

  @media (max-width: 900px) {
    .mcards { grid-template-columns: repeat(auto-fit, minmax(140px, 1fr)); }
    .mc { border-bottom: 2px solid var(--ink); }
    .mcharts { grid-template-columns: 1fr; }
    .mplot { border-right: none; border-bottom: 2px solid var(--ink); }
  }

  .ach-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
    gap: 12px;
    padding: 0 clamp(22px, 1.8vw, 40px) 24px;
  }
  .ach-card {
    background: rgba(13, 13, 11, 0.02);
    border: 2px solid var(--ink);
    border-left-width: 5px;
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .ach-head {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .ach-icon-wrap {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .ach-title {
    font: 600 10px/1 var(--font-ui);
    letter-spacing: 1px;
    text-transform: uppercase;
    opacity: 0.6;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ach-val {
    font: 600 15px/1.2 var(--font-ui);
    letter-spacing: -0.2px;
    word-break: break-word;
  }
  .ach-date {
    font: 400 11px/1.2 var(--font-mono);
    opacity: 0.5;
    margin-top: 2px;
  }
</style>
