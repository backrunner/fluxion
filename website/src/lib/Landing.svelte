<script lang="ts">
  import type { SvedocsThemeContext } from 'svedocs/theme/types';
  import { resolveLocalizedHref } from 'svedocs/theme/headless';
  import Icon from './Icon.svelte';
  import TransferPreview from './TransferPreview.svelte';
  export let context: SvedocsThemeContext;
  $: zh = context.localeCode === 'zh';
  $: copy = zh ? {
    line1: '下载有序，', line2: '自在掌控。', description: '为 Mac 原生打造。链接、种子、远程文件，把每一次传输放进同一个清晰的工作区，进度、细节与控制，始终在手边。', start: '开始使用', status: '查看发行状态', availability: '正在为首次稳定发行做准备。', caption: '可交互界面示意，使用示例任务，并非应用截图。',
    flowTitle: '看得清楚，做得简单。', flowBody: '从添加任务到找到下载的文件，让常用操作自然顺手。',
    view: { title: '所有进度，一目了然。', body: '搜索与筛选任务，在详情中查看传输状态。暂停、继续，或批量处理选中的任务。', href: '/docs/tasks', link: '管理下载任务' },
    resume: { title: '下一次，从这里继续。', body: '保留任务历史，在服务器支持时续传部分文件。为单个任务或全局设置传输限速。', href: '/docs/downloading', link: '添加你的第一个下载' },
    protocols: { title: '每个协议，各有所长。', body: '不同来源，同样从容。', href: '/docs/protocols', link: '了解协议支持', list: [
      { name: 'HTTP 与 HTTPS', body: '分段下载，服务器支持时可续传。' },
      { name: 'BitTorrent', body: '种子文件与磁力链接，只下载需要的文件。' },
      { name: 'FTP', body: '访问远程文件，服务器支持时可续传。' },
      { name: 'SFTP', body: '密码或私钥登录，并核对已保存的主机密钥。' }
    ] },
    demo: { selected: '已选择 2 项', files: ['品牌规范.pdf', '照片原图.zip', '会议录像.mp4'], paused: '已暂停', limit: '下载限制', unit: 'KB/s' },
    privateTitle: '你决定下载什么，\n也决定保存在哪里。', privateBody: '任务与设置保存在本机，敏感传输凭据存入 macOS 钥匙串。无需 Fluxion 账户，没有开发者分析追踪。', privateLink: '阅读隐私政策',
    privateFacts: [['下载目录', '由你选择'], ['任务凭据', 'macOS 钥匙串'], ['Fluxion 账户', '不需要'], ['开发者分析', '没有'], ['诊断信息', '经过脱敏']],
    privateFootnote: '下载会连接你选择的服务器。BitTorrent 会向节点公开 IP 地址，并可能在下载期间上传数据片段。',
    guideTitle: '少一点摸索，多一点答案。', guides: [{ name: '第一个下载', body: '从一个链接，到本地文件。', href: '/docs/downloading' }, { name: '文件与访问权限', body: '了解下载目录与沙盒访问。', href: '/docs/permissions' }, { name: '传输遇到问题？', body: '续传、连接与主机密钥问题。', href: '/docs/troubleshooting' }]
  } : {
    line1: 'Downloads,', line2: 'in good order.', description: 'Built natively for Mac. Bring links, torrents and remote files into one clear workspace, with progress, details and control always within reach.', start: 'Get started', status: 'Release status', availability: 'Preparing for the first stable release.', caption: 'Interactive illustration with sample transfers, not an app screenshot.',
    flowTitle: 'A clear view. A\u00a0lighter workflow.', flowBody: 'From adding a link to finding your file, keep the everyday steps close at hand.',
    view: { title: 'Every transfer, in view.', body: 'Search and filter your tasks. Open the details, pause or resume a transfer, or act on a selection together.', href: '/docs/tasks', link: 'Manage your transfers' },
    resume: { title: 'Pick up where you left off.', body: 'Keep your task history and resume partial files when the server supports it. Set transfer limits per task or across the app.', href: '/docs/downloading', link: 'Add your first download' },
    protocols: { title: 'The right path for each file.', body: 'Different sources. A familiar flow.', href: '/docs/protocols', link: 'Explore protocol support', list: [
      { name: 'HTTP and HTTPS', body: 'Segmented downloads that resume when the server supports it.' },
      { name: 'BitTorrent', body: 'Torrent files and magnet links. Choose only the files you need.' },
      { name: 'FTP', body: 'Remote file access, with resume where the server supports it.' },
      { name: 'SFTP', body: 'Password or private-key sign-in, with saved host-key checks.' }
    ] },
    demo: { selected: '2 selected', files: ['brand-guidelines.pdf', 'photo-originals.zip', 'conference-keynote.mp4'], paused: 'Paused', limit: 'Download limit', unit: 'KB/s' },
    privateTitle: 'Choose your files.\nChoose their home.', privateBody: 'Tasks and settings stay on your Mac. Sensitive transfer credentials go in macOS Keychain. No Fluxion account, no developer analytics.', privateLink: 'Read the privacy policy',
    privateFacts: [['Download folder', 'You choose'], ['Task credentials', 'macOS Keychain'], ['Fluxion account', 'Not needed'], ['Developer analytics', 'None'], ['Diagnostics', 'Redacted']],
    privateFootnote: 'Transfers connect to the servers you choose. BitTorrent exposes your IP address to peers and may upload pieces during downloads.',
    guideTitle: 'Less guesswork. More answers.', guides: [{ name: 'Your first download', body: 'From a link to a local file.', href: '/docs/downloading' }, { name: 'Files and permissions', body: 'Download folders and sandbox access.', href: '/docs/permissions' }, { name: 'A transfer not moving?', body: 'Resume, connections and host-key questions.', href: '/docs/troubleshooting' }]
  };
  const href = (path: string) => resolveLocalizedHref(path, context);
  // Overlapping crescents that echo the ember iris of the app icon.
  const blades = [0, 60, 120, 180, 240, 300];
</script>

<div class="landing">
  <section class="hero" aria-labelledby="hero-title">
    <div class="intro">
      <h1 id="hero-title">{copy.line1}<br />{copy.line2}</h1>
      <div class="pitch">
        <p>{copy.description}</p>
        <div class="actions"><a class="flux-button flux-primary" href={href('/docs/downloading')}>{copy.start}</a><a class="flux-button flux-secondary" href={href('/download')}>{copy.status}</a></div>
        <p class="availability">{copy.availability}</p>
      </div>
    </div>
    <div class="stage">
      <svg class="iris" viewBox="-500 -500 1000 1000" aria-hidden="true">
        <defs>
          <linearGradient id="blade" gradientUnits="userSpaceOnUse" x1="-20" y1="-400" x2="380" y2="120"><stop offset="0" stop-color="#ff7d4a" /><stop offset=".3" stop-color="#e04a1a" /><stop offset=".72" stop-color="#96290b" /><stop offset="1" stop-color="#3a0e03" /></linearGradient>
          <path id="crescent" d="M0-480A480 480 0 0 1 416 240L0 0A330 330 0 0 0 0-480Z" />
        </defs>
        {#each blades as angle}<use href="#crescent" transform={`rotate(${angle})`} />{/each}
      </svg>
      <TransferPreview {zh} />
    </div>
    <p class="caption">{copy.caption}</p>
  </section>

  <section class="flow">
    <div class="section-heading"><h2>{copy.flowTitle}</h2><p>{copy.flowBody}</p></div>
    <div class="features">
      <article>
        <div class="demo" aria-hidden="true">
          <div class="batch"><span>{copy.demo.selected}</span><Icon name="play" /><Icon name="pause" /><Icon name="stop" /></div>
          {#each copy.demo.files as file, index}
            <div class="pick" class:checked={index < 2}><i>{#if index < 2}<Icon name="check" size={13} />{/if}</i><span>{file}</span><b><u style={`width:${[72, 38, 54][index]}%`}></u></b></div>
          {/each}
        </div>
        <h3>{copy.view.title}</h3><p>{copy.view.body}</p><a href={href(copy.view.href)}>{copy.view.link}<Icon name="right" size={15} /></a>
      </article>
      <article>
        <div class="demo resume" aria-hidden="true">
          <div class="figure"><strong>44.2%</strong><span>{copy.demo.paused}</span><em><Icon name="play" size={16} /></em></div>
          <b><u style="width:44.2%"></u></b>
          <div class="limit"><span>{copy.demo.limit}</span><kbd>2048</kbd><span>{copy.demo.unit}</span></div>
        </div>
        <h3>{copy.resume.title}</h3><p>{copy.resume.body}</p><a href={href(copy.resume.href)}>{copy.resume.link}<Icon name="right" size={15} /></a>
      </article>
      <article class="protocols">
        <div><h3>{copy.protocols.title}</h3><p>{copy.protocols.body}</p><a href={href(copy.protocols.href)}>{copy.protocols.link}<Icon name="right" size={15} /></a></div>
        <dl>{#each copy.protocols.list as protocol}<div><dt>{protocol.name}</dt><dd>{protocol.body}</dd></div>{/each}</dl>
      </article>
    </div>
  </section>

  <section class="private">
    <div><h2>{copy.privateTitle}</h2><p>{copy.privateBody}</p><a href={href('/privacy')}>{copy.privateLink}<Icon name="right" size={15} /></a></div>
    <div><dl class="facts">{#each copy.privateFacts as [label, value]}<div><dt>{label}</dt><dd>{value}</dd></div>{/each}</dl><p class="footnote">{copy.privateFootnote}</p></div>
  </section>

  <section class="guides">
    <h2>{copy.guideTitle}</h2>
    <ul>{#each copy.guides as guide}<li><a href={href(guide.href)}><span><strong>{guide.name}</strong>{guide.body}</span><Icon name="right" size={18} /></a></li>{/each}</ul>
  </section>
</div>

<style>
  .landing { width: var(--flux-content); margin-inline: auto; }
  h1, h2, h3, p, dl, dd, ul { margin: 0; padding: 0; }
  h1, h2, h3 { color: var(--flux-ink); }
  ul { list-style: none; }
  h1 { font-size: clamp(46px, 6.6vw, 84px); line-height: 1; font-weight: 640; letter-spacing: -.035em; text-wrap: balance; }
  h2 { font-size: clamp(30px, 3.6vw, 44px); line-height: 1.12; font-weight: 620; letter-spacing: -.025em; text-wrap: balance; white-space: pre-line; }
  h3 { font-size: 20px; line-height: 1.35; font-weight: 600; letter-spacing: -.015em; }
  :global(:lang(zh-CN)) h1 { line-height: 1.16; letter-spacing: -.02em; }
  :global(:lang(zh-CN)) h2 { line-height: 1.3; letter-spacing: -.01em; }
  p { color: var(--flux-muted); line-height: 1.65; text-wrap: pretty; }
  section a:not(.flux-button) { display: inline-flex; align-items: center; gap: 7px; color: var(--flux-accent); font-size: 15px; font-weight: 550; text-decoration: none; text-underline-offset: 4px; }
  section a:not(.flux-button):hover { text-decoration: underline; }
  a :global(svg) { transition: transform .2s ease-out; }
  a:hover :global(svg) { transform: translateX(3px); }
  a:focus-visible { outline: 2px solid var(--flux-accent); outline-offset: 4px; border-radius: 6px; }

  .hero { padding: 52px 0 0; }
  .intro { display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); align-items: end; gap: 56px; margin-bottom: 48px; }
  .pitch > p:first-child { max-width: 29em; font-size: 17px; }
  .actions { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 22px; }
  .availability { margin-top: 14px; font-size: 14px; }
  .stage { position: relative; overflow: hidden; padding: 44px; border-radius: 26px; background: #140a06; isolation: isolate; }
  .iris { position: absolute; z-index: -1; width: 128%; left: -14%; top: 50%; transform: translateY(-50%) rotate(-18deg); fill: url(#blade); stroke: #ffb08a; stroke-width: 1; stroke-opacity: .5; }
  .caption { margin-top: 16px; text-align: center; font-size: 13px; }

  .flow { padding: 112px 0 0; }
  .section-heading { display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); align-items: end; gap: 56px; margin-bottom: 36px; }
  .section-heading p { max-width: 26em; font-size: 17px; }
  .features { display: grid; grid-template-columns: 1.25fr 1fr; gap: 12px; }
  article { display: flex; flex-direction: column; align-items: flex-start; min-width: 0; padding: 28px; border-radius: 18px; background: var(--flux-panel); box-shadow: 0 0 0 1px var(--flux-line); }
  article p { max-width: 34em; margin: 8px 0 18px; }
  article > a { margin-top: auto; }
  .demo { align-self: stretch; height: 212px; margin-bottom: 26px; padding: 10px 18px; border-radius: 12px; background: var(--flux-surface); font-size: 14px; font-variant-numeric: tabular-nums; overflow: hidden; }
  .batch { display: flex; align-items: center; gap: 16px; height: 48px; border-bottom: 1px solid var(--flux-line); color: var(--flux-ink); }
  .batch span { flex: 1; color: var(--flux-accent); }
  .pick { display: grid; grid-template-columns: 18px minmax(0, 1fr) 34%; align-items: center; gap: 12px; height: 48px; }
  .pick i { display: grid; place-items: center; width: 18px; height: 18px; border: 1.5px solid var(--flux-muted); border-radius: 5px; color: var(--flux-on-fill); }
  .pick.checked i { background: var(--flux-fill); border-color: var(--flux-fill); }
  .pick span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .demo b { display: block; height: 5px; border-radius: 5px; background: color-mix(in srgb, var(--flux-ink) 11%, transparent); overflow: hidden; }
  .demo u { display: block; height: 100%; border-radius: 5px; background: var(--flux-fill); }
  .resume { display: flex; flex-direction: column; justify-content: center; }
  .resume b { height: 8px; }
  .resume u { background: var(--flux-muted); }
  .figure { display: flex; align-items: center; gap: 12px; margin-bottom: 14px; }
  .figure strong { font-size: 34px; line-height: 1; font-weight: 620; letter-spacing: -.025em; }
  .figure span, .limit { color: var(--flux-muted); }
  .figure em { display: grid; place-items: center; width: 34px; height: 34px; margin-left: auto; border-radius: 8px; background: var(--flux-fill); color: var(--flux-on-fill); }
  .limit { display: flex; align-items: center; gap: 10px; margin-top: 24px; }
  .limit span:first-child { flex: 1; }
  kbd { padding: 6px 12px; border: 1px solid var(--flux-line); border-radius: 7px; background: var(--flux-panel); color: var(--flux-ink); font: inherit; }
  .protocols { grid-column: 1 / -1; display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1.9fr); gap: 48px; }
  .protocols dl { display: grid; grid-template-columns: 1fr 1fr; align-self: stretch; column-gap: 40px; }
  .protocols dl div { padding: 16px 0; border-top: 1px solid var(--flux-line); }
  .protocols dl div:nth-child(-n + 2) { padding-top: 2px; border-top: 0; }
  dt { font-weight: 600; }
  .protocols dd { margin-top: 4px; color: var(--flux-muted); font-size: 15px; line-height: 1.55; }

  .private { display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); gap: 56px; padding: 128px 0 0; }
  .private > div > p:not(.footnote) { max-width: 31em; margin: 20px 0 22px; font-size: 17px; }
  .facts { border-radius: 14px; background: var(--flux-panel); box-shadow: 0 0 0 1px var(--flux-line); }
  .facts div { display: flex; align-items: center; justify-content: space-between; gap: 20px; min-height: 52px; padding: 8px 20px; }
  .facts div + div { border-top: 1px solid var(--flux-line); }
  .facts dt { color: var(--flux-muted); font-weight: 400; }
  .facts dd { font-weight: 550; text-align: right; }
  .footnote { margin-top: 16px; padding-inline: 20px; font-size: 14px; }

  .guides { display: grid; grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); gap: 56px; padding: 128px 0 112px; }
  .guides li + li { border-top: 1px solid var(--flux-line); }
  .guides li a:not(.flux-button) { display: flex; justify-content: space-between; gap: 20px; padding: 18px 0; color: var(--flux-muted); font-weight: 400; }
  .guides li:first-child a { padding-top: 4px; }
  .guides li a:hover { text-decoration: none; }
  .guides li a:hover strong { color: var(--flux-accent); }
  .guides li span { line-height: 1.5; }
  .guides li strong { display: block; color: var(--flux-ink); font-size: 17px; font-weight: 600; transition: color .15s; }
  .guides li :global(svg) { color: var(--flux-accent); }

  @media (max-width: 980px) {
    .hero { padding-top: 32px; }
    .intro, .section-heading, .private, .guides { grid-template-columns: minmax(0, 1fr); gap: 24px; }
    .intro { margin-bottom: 36px; }
    .stage { padding: 32px; }
    .flow { padding-top: 84px; }
    .private, .guides { padding-top: 92px; }
    .private { gap: 36px; }
    .guides { padding-bottom: 84px; }
    .protocols { grid-template-columns: minmax(0, 1fr); gap: 28px; }
    .protocols dl div:nth-child(-n + 2) { padding-top: 16px; border-top: 1px solid var(--flux-line); }
  }
  @media (max-width: 680px) {
    .features { grid-template-columns: minmax(0, 1fr); }
    .stage { margin-inline: calc(var(--flux-gutter) * -1 + 8px); padding: 14px; border-radius: 22px; }
    .iris { width: 240%; left: -70%; }
    article { padding: 20px; }
    .protocols dl { grid-template-columns: minmax(0, 1fr); }
    .pitch > p:first-child, .section-heading p, .private > div > p:not(.footnote) { font-size: 16px; }
    .actions .flux-button { flex: 1; }
  }
</style>
