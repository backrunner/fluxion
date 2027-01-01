<script lang="ts">
  import { onMount } from 'svelte';
  import Icon, { type IconName } from './Icon.svelte';
  export let zh = false;

  type State = 'active' | 'paused' | 'done';
  type Filter = 'all' | State;
  interface Transfer {
    id: string; name: string; zhName: string; icon: IconName; protocol: string; source: string;
    /** Megabytes and megabytes per second. */
    total: number; done: number; rate: number; state: State; samples: number[];
  }

  const SAMPLES = 60;
  const range = (length: number) => Array.from({ length }, (_, index) => index);
  // A repeatable curve keeps the prerendered page and the first client frame identical.
  const speedAt = (rate: number, step: number) =>
    rate * (0.84 + 0.1 * Math.sin(step * 0.31 + rate) + 0.06 * Math.sin(step * 0.87 + rate * 2));
  const history = (rate: number) => range(SAMPLES).map(step => speedAt(rate, step));

  let step = SAMPLES;
  let filter: Filter = 'all';
  let query = '';
  let selectedId = 'design';
  let transfers: Transfer[] = [
    { id: 'design', name: 'design-resources.zip', zhName: '设计素材.zip', icon: 'archive', protocol: 'HTTPS', source: 'https://files.example.com/design-resources.zip', total: 4300, done: 2924, rate: 9.2, state: 'active', samples: history(9.2) },
    { id: 'media', name: 'open-media-collection', zhName: '开放媒体合集', icon: 'file', protocol: 'BitTorrent', source: 'magnet:?xt=urn:btih:…', total: 1229, done: 516, rate: 3.6, state: 'active', samples: history(3.6) },
    { id: 'audio', name: 'field-recordings.flac', zhName: '田野录音.flac', icon: 'audio', protocol: 'SFTP', source: 'sftp://studio.example.com/field-recordings.flac', total: 640, done: 173, rate: 5.1, state: 'paused', samples: [] },
    { id: 'backup', name: 'project-backup.tar', zhName: '项目备份.tar', icon: 'archive', protocol: 'FTP', source: 'ftp://backup.example.com/project-backup.tar', total: 96, done: 96, rate: 0, state: 'done', samples: [] }
  ];

  $: text = zh
    ? { library: '资料库', all: '下载', active: '进行中', done: '已完成', paused: '已暂停', down: '下载', search: '搜索...', none: '没有匹配的任务', downloading: '下载中', pause: '暂停', resume: '开始', speed: '下载速度', remaining: '剩余时间', chart: '传输速率', minute: '最近 60 秒', peak: '峰值', details: '文件信息', saveTo: '保存到', folder: '下载', source: '下载来源', filters: '筛选示例任务', label: '下载工作区交互示意', count: (n: number) => `${n} 个任务` }
    : { library: 'Library', all: 'Downloads', active: 'Active', done: 'Completed', paused: 'Paused', down: 'Down', search: 'Search...', none: 'No matches', downloading: 'Downloading', pause: 'Pause', resume: 'Start', speed: 'Down speed', remaining: 'Remaining', chart: 'Transfer speed', minute: 'Last 60 seconds', peak: 'Peak', details: 'File details', saveTo: 'Save to', folder: 'Downloads', source: 'Source', filters: 'Filter sample transfers', label: 'Interactive download workspace illustration', count: (n: number) => `${n} ${n === 1 ? 'task' : 'tasks'}` };
  $: filters = [
    { key: 'all' as Filter, icon: 'inbox' as IconName, label: text.all },
    { key: 'active' as Filter, icon: 'active' as IconName, label: text.active },
    { key: 'done' as Filter, icon: 'done' as IconName, label: text.done },
    { key: 'paused' as Filter, icon: 'pause' as IconName, label: text.paused }
  ].map(item => ({ ...item, count: transfers.filter(task => item.key === 'all' || task.state === item.key).length }));
  const titleOf = (task: Transfer, chinese: boolean) => (chinese ? task.zhName : task.name);
  $: shown = transfers.filter(task => (filter === 'all' || task.state === filter) && titleOf(task, zh).toLowerCase().includes(query.trim().toLowerCase()));
  $: selected = transfers.find(task => task.id === selectedId) ?? transfers[0];
  $: running = transfers.filter(task => task.state === 'active');
  $: totalSamples = range(SAMPLES).map(index => running.reduce((sum, task) => sum + (task.samples[index - SAMPLES + task.samples.length] ?? 0), 0));
  $: totalSpeed = totalSamples[SAMPLES - 1];

  const amount = (megabytes: number) => (megabytes >= 1024 ? `${(megabytes / 1024).toFixed(1)} GB` : `${megabytes.toFixed(1)} MB`);
  const pair = (task: Transfer) => {
    const [done, unit] = amount(task.done).split(' ');
    return unit === amount(task.total).split(' ')[1] ? `${done} / ${amount(task.total)}` : `${amount(task.done)} / ${amount(task.total)}`;
  };
  const percent = (task: Transfer) => (task.done / task.total) * 100;
  const speed = (task: Transfer) => task.samples[task.samples.length - 1] ?? 0;
  const remaining = (task: Transfer) => {
    const seconds = Math.round((task.total - task.done) / (task.rate * 0.84));
    return seconds >= 60 ? `${Math.floor(seconds / 60)}m ${seconds % 60}s` : `${seconds}s`;
  };
  const stateLabel = (task: Transfer, labels: typeof text) =>
    task.state === 'active' ? labels.downloading : task.state === 'paused' ? labels.paused : labels.done;

  // One series on a zero baseline, drawn right to left so the newest sample is always at the edge.
  function curve(samples: number[], width: number, height: number) {
    const top = Math.max(...samples, 0.1) * 1.12;
    const points = samples.map((value, index) => [
      width - (samples.length - 1 - index) * (width / (SAMPLES - 1)),
      height - (value / top) * height
    ]);
    const line = points.map(([x, y], index) => `${index ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`).join('');
    return { line, area: points.length ? `${line}V${height}H${points[0][0].toFixed(1)}Z` : '' };
  }

  function toggle(id: string) {
    transfers = transfers.map(task => task.id !== id || task.state === 'done' ? task
      : task.state === 'active' ? { ...task, state: 'paused', samples: [] }
      : { ...task, state: 'active', samples: [speedAt(task.rate, step)] });
  }

  function tick() {
    step += 1;
    transfers = transfers.map(task => {
      if (task.state !== 'active') return task;
      const rate = speedAt(task.rate, step);
      const done = Math.min(task.total, task.done + rate);
      return done === task.total
        ? { ...task, done, state: 'done', samples: [] }
        : { ...task, done, samples: [...task.samples, rate].slice(-SAMPLES) };
    });
  }

  onMount(() => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const timer = setInterval(() => { if (!document.hidden) tick(); }, 1000);
    return () => clearInterval(timer);
  });
</script>

<div class="frame" role="group" aria-label={text.label}>
  <div class="window">
    <div class="sidebar">
      <div class="brand"><span class="lights" aria-hidden="true"><i></i><i></i><i></i></span>Fluxion</div>
      <span class="label">{text.library}</span>
      <div class="filters" role="group" aria-label={text.filters}>
        {#each filters as item (item.key)}
          <button type="button" class:current={filter === item.key} aria-pressed={filter === item.key} on:click={() => (filter = item.key)}>
            <Icon name={item.icon} size={17} /><span>{item.label}</span>{#if item.count}<b>{item.count}</b>{/if}
          </button>
        {/each}
      </div>
      <div class="meter">
        <div><Icon name="down" size={14} /><span>{text.down}</span><strong>{totalSpeed.toFixed(1)} MB/s</strong></div>
        <svg viewBox="0 0 160 36" preserveAspectRatio="none" aria-hidden="true">
          <path class="area" d={curve(totalSamples, 160, 36).area} /><path class="line" d={curve(totalSamples, 160, 36).line} />
        </svg>
      </div>
    </div>

    <div class="pane list">
      <div class="heading"><strong>{filters.find(item => item.key === filter)?.label}</strong><span>{text.count(shown.length)}</span></div>
      <label class="search"><Icon name="search" size={16} /><input type="search" bind:value={query} placeholder={text.search} aria-label={text.search} autocomplete="off" /></label>
      <ul>
        {#each shown as task (task.id)}
          <li class={task.state} class:selected={task.id === selected.id}>
            <button type="button" class="row" aria-pressed={task.id === selected.id} on:click={() => (selectedId = task.id)}>
              <span class="name"><Icon name={task.icon} size={20} /><span>{titleOf(task, zh)}</span></span>
              <span class="meta">
                <span class="state">{#if task.state === 'done'}<Icon name="done" size={13} />{/if}{stateLabel(task, text)}</span>
                <span>{task.state === 'done' ? amount(task.total) : pair(task)}</span>
                {#if task.state !== 'done'}<span class="end">{task.state === 'active' ? `${speed(task).toFixed(1)} MB/s` : `${percent(task).toFixed(0)}%`}</span>{/if}
              </span>
              {#if task.state !== 'done'}<span class="bar"><i style={`width:${percent(task)}%`}></i></span>{/if}
            </button>
            {#if task.state !== 'done'}
              <button type="button" class="act" aria-label={`${task.state === 'active' ? text.pause : text.resume}: ${titleOf(task, zh)}`} on:click={() => toggle(task.id)}>
                <Icon name={task.state === 'active' ? 'pause' : 'play'} size={18} />
              </button>
            {/if}
          </li>
        {:else}
          <li class="none">{text.none}</li>
        {/each}
      </ul>
    </div>

    <div class="pane inspector {selected.state}">
      <div class="top">
        <span class="pill">{#if selected.state === 'done'}<Icon name="done" size={13} />{:else}<i></i>{/if}{stateLabel(selected, text)}</span>
        {#if selected.state !== 'done'}
          <button type="button" class="primary" on:click={() => toggle(selected.id)}><Icon name={selected.state === 'active' ? 'pause' : 'play'} size={15} />{selected.state === 'active' ? text.pause : text.resume}</button>
        {/if}
      </div>
      <div class="title"><Icon name={selected.icon} size={26} /><strong>{titleOf(selected, zh)}</strong><span>{selected.protocol}</span></div>
      <div class="card progress">
        <div class="figure"><strong>{percent(selected).toFixed(selected.state === 'done' ? 0 : 1)}%</strong><span>{selected.state === 'done' ? amount(selected.total) : pair(selected)}</span></div>
        <span class="bar"><i style={`width:${percent(selected)}%`}></i></span>
        {#if selected.state === 'active'}
          <dl><div><dt>{text.speed}</dt><dd>{speed(selected).toFixed(1)} MB/s</dd></div><div><dt>{text.remaining}</dt><dd>{remaining(selected)}</dd></div></dl>
        {/if}
      </div>
      {#if selected.state === 'active'}
        <div class="caption"><strong>{text.chart}</strong><span>{text.minute}</span><span class="end">{text.peak} {Math.max(...selected.samples).toFixed(1)} MB/s</span></div>
        <div class="card chart">
          <svg viewBox="0 0 400 76" preserveAspectRatio="none" aria-hidden="true">
            <path class="area" d={curve(selected.samples, 400, 76).area} /><path class="line" d={curve(selected.samples, 400, 76).line} />
          </svg>
        </div>
      {/if}
      <div class="caption"><strong>{text.details}</strong></div>
      <dl class="card facts"><div><dt>{text.saveTo}</dt><dd>~/Downloads</dd></div><div><dt>{text.source}</dt><dd>{selected.source}</dd></div></dl>
    </div>
  </div>
</div>

<style>
  /* Mirrors the desktop workspace: 208px sidebar, 12px pane gaps, 84px rows. */
  .frame { container-type: inline-size; }
  .window { display: grid; grid-template-columns: 196px minmax(0, 380px) minmax(0, 1fr); gap: 12px; height: 596px; padding: 12px; border-radius: 18px; background: var(--flux-bg); color: var(--flux-ink); font-size: 13px; line-height: 1.4; text-align: left; font-variant-numeric: tabular-nums; box-shadow: 0 0 0 1px #00000026, 0 40px 80px -24px #000000a6, 0 12px 28px -12px #00000080; }
  button { font: inherit; color: inherit; background: none; border: 0; padding: 0; cursor: pointer; }
  button:focus-visible { outline: 2px solid var(--flux-accent); outline-offset: 2px; }
  strong { font-weight: 600; }
  dl, dd, ul { margin: 0; padding: 0; list-style: none; }
  .end { margin-left: auto; }

  .sidebar { display: flex; flex-direction: column; min-width: 0; }
  .brand { display: flex; align-items: center; gap: 14px; height: 30px; padding-left: 8px; font-size: 14px; font-weight: 600; }
  .lights { display: flex; gap: 8px; }
  .lights i { width: 12px; height: 12px; border-radius: 50%; background: #ff5f57; }
  .lights i:nth-child(2) { background: #febc2e; }
  .lights i:nth-child(3) { background: #28c840; }
  .label { margin: 20px 0 8px 10px; font-size: 12px; color: var(--flux-muted); }
  .filters { display: grid; gap: 2px; }
  .filters button { display: flex; align-items: center; gap: 10px; height: 32px; padding: 0 10px; border-radius: 8px; color: var(--flux-muted); text-align: left; transition: background .15s; }
  .filters button:hover { background: color-mix(in srgb, var(--flux-ink) 6%, transparent); }
  .filters .current, .filters .current:hover { background: var(--flux-tint); color: var(--flux-ink); font-weight: 500; }
  .filters .current :global(svg) { color: var(--flux-fill); }
  .filters span { flex: 1; }
  .filters b { font-size: 12px; font-weight: 400; }
  .meter { margin-top: auto; padding: 12px; border: 1px solid var(--flux-line); border-radius: 12px; background: var(--flux-panel); }
  .meter div { display: flex; align-items: center; gap: 6px; color: var(--flux-muted); font-size: 12px; }
  .meter div :global(svg) { color: var(--flux-fill); }
  .meter strong { margin-left: auto; color: var(--flux-ink); font-size: 14px; }
  .meter > svg { display: block; width: 100%; height: 36px; margin-top: 10px; border-bottom: 1px solid var(--flux-line); overflow: visible; }
  .line { fill: none; stroke: var(--flux-fill); stroke-width: 2; stroke-linejoin: round; vector-effect: non-scaling-stroke; }
  .area { fill: var(--flux-fill); opacity: .14; }

  .pane { min-width: 0; overflow: hidden; border-radius: 14px; background: var(--flux-panel); box-shadow: 0 0 0 1px color-mix(in srgb, var(--flux-line) 70%, transparent); }
  .list { display: flex; flex-direction: column; padding: 18px 12px 12px; }
  .heading { display: flex; align-items: baseline; justify-content: space-between; padding: 0 12px; }
  .heading strong { font-size: 18px; letter-spacing: -.01em; }
  .heading span { font-size: 12px; color: var(--flux-muted); }
  .search { display: flex; align-items: center; gap: 8px; height: 34px; margin: 14px 12px 12px; padding: 0 11px; border: 1px solid var(--flux-line); border-radius: 9px; background: var(--flux-surface); color: var(--flux-muted); }
  .search:focus-within { border-color: var(--flux-fill); box-shadow: 0 0 0 3px color-mix(in srgb, var(--flux-fill) 18%, transparent); }
  .search input { flex: 1; min-width: 0; border: 0; outline: 0; background: none; color: var(--flux-ink); font: inherit; appearance: none; }
  .search input::placeholder { color: var(--flux-muted); opacity: 1; }
  .search input::-webkit-search-cancel-button { display: none; }
  li { position: relative; display: flex; align-items: center; gap: 12px; height: 84px; padding: 0 12px; border: 1px solid transparent; border-radius: 12px; }
  li.selected { background: var(--flux-selected); border-color: color-mix(in srgb, var(--flux-fill) 26%, transparent); }
  .row { flex: 1; min-width: 0; display: grid; grid-template-columns: minmax(0, 1fr); gap: 5px; text-align: left; }
  .row::after { content: ''; position: absolute; inset: 0; border-radius: 12px; }
  .row:focus-visible { outline: 0; }
  .row:focus-visible::after { outline: 2px solid var(--flux-accent); }
  .name { display: flex; align-items: center; gap: 10px; font-size: 14px; font-weight: 500; color: var(--flux-ink); }
  .name :global(svg) { color: var(--flux-muted); }
  .selected .name :global(svg) { color: var(--flux-fill); }
  .name span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .meta { display: flex; align-items: center; gap: 10px; font-size: 12px; color: var(--flux-muted); white-space: nowrap; }
  .state { display: inline-flex; align-items: center; gap: 4px; }
  .active .state { color: var(--flux-accent); }
  .done .state { color: var(--flux-green); }
  .bar { display: block; height: 4px; border-radius: 4px; background: color-mix(in srgb, var(--flux-ink) 11%, transparent); overflow: hidden; }
  .bar i { display: block; height: 100%; border-radius: 4px; background: var(--flux-muted); transition: width 1s linear; }
  .active .bar i { background: linear-gradient(90deg, color-mix(in srgb, var(--flux-fill) 72%, white), var(--flux-fill)); }
  .done .bar i { background: var(--flux-green); }
  .act { position: relative; z-index: 1; display: grid; place-items: center; width: 34px; height: 34px; border-radius: 50%; }
  .act:hover { background: color-mix(in srgb, var(--flux-ink) 8%, transparent); }
  .none { justify-content: center; color: var(--flux-muted); }

  .inspector { padding: 18px 24px; }
  .top { display: flex; align-items: center; justify-content: space-between; min-height: 32px; }
  .pill { display: inline-flex; align-items: center; gap: 6px; height: 26px; padding: 0 11px; border-radius: 13px; font-size: 12px; font-weight: 500; background: var(--flux-surface); color: var(--flux-muted); }
  .pill i { width: 6px; height: 6px; border-radius: 50%; background: currentColor; }
  .active .pill { background: var(--flux-selected); color: var(--flux-accent); }
  .done .pill { background: color-mix(in srgb, var(--flux-green) 12%, transparent); color: var(--flux-green); }
  .primary { display: inline-flex; align-items: center; gap: 8px; height: 32px; padding: 0 14px; border-radius: 7px; background: var(--flux-fill); color: var(--flux-on-fill); font-weight: 500; }
  .primary:hover { background: var(--flux-fill-hover); }
  .title { display: flex; align-items: center; gap: 12px; margin: 18px 0; }
  .title :global(svg) { color: var(--flux-fill); }
  .title strong { min-width: 0; font-size: 18px; letter-spacing: -.01em; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .title span { margin-left: auto; padding: 3px 8px; border-radius: 6px; background: var(--flux-surface); color: var(--flux-muted); font-size: 12px; }
  .card { border: 1px solid var(--flux-line); border-radius: 12px; background: var(--flux-surface); }
  .progress { padding: 14px 16px; }
  .figure { display: flex; align-items: baseline; justify-content: space-between; color: var(--flux-muted); font-size: 12px; }
  .figure strong { font-size: 30px; line-height: 1.2; letter-spacing: -.02em; color: var(--flux-ink); }
  .progress .bar { height: 8px; margin-top: 10px; }
  .progress dl { display: grid; grid-template-columns: 1fr 1fr; margin-top: 14px; }
  dt { color: var(--flux-muted); font-size: 12px; }
  .progress dd { margin-top: 2px; font-weight: 500; }
  .caption { display: flex; align-items: baseline; gap: 8px; margin: 18px 0 10px; font-size: 12px; color: var(--flux-muted); }
  .caption strong { font-size: 13px; color: var(--flux-ink); }
  .chart { padding: 12px 14px; }
  .chart svg { display: block; width: 100%; height: 76px; border-bottom: 1px solid var(--flux-line); }
  .facts div { display: grid; grid-template-columns: 92px minmax(0, 1fr); align-items: center; gap: 12px; min-height: 40px; padding: 0 14px; }
  .facts div + div { border-top: 1px solid var(--flux-line); }
  .facts dd { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  @container (max-width: 980px) {
    .window { grid-template-columns: 184px minmax(0, 1fr); height: 500px; }
    .inspector { display: none; }
  }
  @container (max-width: 600px) {
    .window { grid-template-columns: minmax(0, 1fr); gap: 0; height: auto; padding: 8px; border-radius: 16px; }
    .sidebar { display: block; }
    .brand { padding: 2px 6px 6px; }
    .label, .filters, .meter { display: none; }
    .list { padding: 16px 6px 8px; border-radius: 10px; }
    .search { height: 44px; }
    .search input { font-size: 16px; }
    .act { width: 44px; height: 44px; margin-right: -8px; }
    li { gap: 6px; }
    .meta { gap: 8px; }
    ul { min-height: 336px; }
  }
  @media (prefers-reduced-motion: reduce) { .bar i { transition: none; } }
</style>
