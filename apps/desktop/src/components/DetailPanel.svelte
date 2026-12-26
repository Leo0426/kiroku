<script lang="ts">
  import { setFavorite } from '../lib/favorite'
  import { fade } from 'svelte/transition'
  import { untrack,onDestroy,onMount } from 'svelte'
  import {listen} from '../lib/events'
  import {cancellableJob,type CancellableJob} from '../lib/cancellable-job'
  import { repairFlow } from '../lib/repairflow.svelte'
  import { api } from '../lib/api'
  import { posterImage } from '../lib/poster-image.svelte'
  import { baseName, fmtBytes } from '../lib/format'
  import { dur, slideIn } from '../lib/motion'
  import { app } from '../lib/state.svelte'
  import { CONTENT_TYPE_LABEL, SOURCE_NAMES, type MovieDetail } from '../lib/types'
  import Icon from './Icon.svelte'
  import ActorAvatar from './ActorAvatar.svelte'
  import ActorHosting from './ActorHosting.svelte'
  import FieldSources from './FieldSources.svelte'
  import MediaAnalysis from './MediaAnalysis.svelte'
  import PersonalEditor from './PersonalEditor.svelte'
  import MetadataEditor from './MetadataEditor.svelte'
  import ArtworkEditor from './ArtworkEditor.svelte'
  import SupplementFiles from './SupplementFiles.svelte'
  import PackageExport from './PackageExport.svelte'
  import AppendFiles from './AppendFiles.svelte'
  import MetadataUpdater from './MetadataUpdater.svelte'
  import MovieTranslation from './MovieTranslation.svelte'
  import LanguageExport from './LanguageExport.svelte'
  import LoadingStatus from './LoadingStatus.svelte'

  let { code, onclose, onactor, navigation, retryEpoch = 0 }: {
    code: string; retryEpoch?: number; onclose: () => void; onactor: (name: string) => void
    navigation?: { position: number; total: number; busy: boolean; stale: boolean; move: (step: number) => void }
  } = $props()

  /** 海报裁剪弹窗;换影片时收起 */
  let cropping = $state(false)
  let activeTools = $state<Record<string, boolean>>({})
  const toolActive = $derived(Object.values(activeTools).some(Boolean))
  $effect(() => { code; activeTools = {} })
  $effect(() => { code; cropping = false })

  let detail = $state<MovieDetail | null>(null)
  let loading = $state(true)
  let error = $state('')
  let attempt = $state(0)
  const repairHere=$derived(repairFlow.code===code && repairFlow.root===app.settings?.library_root)
  const repairRunning=$derived(repairHere && repairFlow.running)
  const repairResult=$derived(repairHere?repairFlow.result:null)
  const repairError=$derived(repairHere?repairFlow.error:'')
  let undoError=$state('')
  let generation=0
  $effect(()=>{code;app.settings?.library_root;untrack(()=>{
    generation++;undoError='';void mediaTask?.cancel();mediaTask=null;mediaBusy=false;mediaDone=0;mediaTotal=0
  })})
  async function repair(){await repairFlow.start(code)}
  async function undoRepair(){if(!repairResult?.journalId)return;const current=generation;try{const result=await api.rollback(repairResult.journalId);if(current!==generation)return;if(result.failures.length||result.indexError)throw [...result.failures,result.indexError].filter(Boolean).join('; ');repairFlow.clearResult();attempt++;app.toast('ok','本次补图已撤销')}catch(e){if(current===generation)undoError=String(e)}}

  const WIDTH_KEY = 'kiroku.detail-width'
  function storedWidth() {
    try { const n = Number(localStorage.getItem(WIDTH_KEY)); return Number.isFinite(n) && n >= 360 ? n : 540 } catch { return 540 }
  }
  let preferredWidth = $state(storedWidth())
  let viewportWidth = $state(window.innerWidth)
  const narrow = $derived(viewportWidth <= 720)
  let contentWidth = $state(window.innerWidth)
  const maxWidth = $derived(Math.max(360, Math.min(contentWidth, viewportWidth - 48)))
  onMount(() => {
    const container = panel?.parentElement
    if (!container) return
    contentWidth = container.clientWidth
    const observer = new ResizeObserver(() => contentWidth = container.clientWidth)
    observer.observe(container)
    return () => observer.disconnect()
  })
  const panelWidth = $derived(narrow ? viewportWidth : Math.min(maxWidth, preferredWidth))
  let drag = $state<{ id: number; x: number; width: number } | null>(null)
  function rememberWidth() {
    try { localStorage.setItem(WIDTH_KEY, String(preferredWidth)) } catch { /* Storage may be unavailable. */ }
  }
  function resizeStart(e: PointerEvent) {
    if (e.button !== 0) return
    e.preventDefault()
    const target = e.currentTarget as HTMLElement
    target.focus(); target.setPointerCapture(e.pointerId)
    drag = {id:e.pointerId,x:e.clientX,width:panelWidth}
  }
  function resizeMove(e: PointerEvent) {
    if (!drag || drag.id !== e.pointerId) return
    preferredWidth = Math.min(maxWidth, Math.max(360, drag.width + drag.x - e.clientX))
  }
  function resizeEnd(e: PointerEvent) {
    if (!drag || drag.id !== e.pointerId) return
    drag = null; rememberWidth()
  }
  function resetWidth() {
    preferredWidth = 540
    rememberWidth()
  }
  function resizeKey(e: KeyboardEvent) {
    if (!['ArrowLeft','ArrowRight','Home','End'].includes(e.key)) return
    e.preventDefault(); e.stopPropagation()
    preferredWidth = e.key === 'Home' ? 360 : e.key === 'End' ? maxWidth : Math.min(maxWidth, Math.max(360, panelWidth + (e.key === 'ArrowLeft' ? 40 : -40)))
    rememberWidth()
  }
  let panel: HTMLElement | undefined = $state()
  /**
   * 面板滑入期间不响应按钮:双击海报时,第二下会落在刚滑到光标下的「播放」上,误打开视频。
   * 滑入结束(或兜底 450ms)后才可点。
   */
  let armed = $state(false)
  $effect(() => {
    const t = setTimeout(() => (armed = true), 450)
    return () => clearTimeout(t)
  })

  $effect(() => {
    const c = code
    app.settings?.library_root
    attempt
    app.libraryVersion
    if (untrack(() => detail?.code) !== c) { loading = true; detail = null }
    error = ''
    let alive = true
    api.libraryGet(c).then((d) => {
      if (!alive) return
      detail = d
      loading = false
    }).catch((e) => {
      if (!alive) return
      error = String(e)
      loading = false
    })
    return () => {
      alive = false
    }
  })

  $effect(() => {
    panel?.focus()
  })
  $effect(() => {
    code
    panel?.scrollTo({ top: 0 })
  })

  const poster = posterImage(() => detail, () => app.settings?.library_root)
  const fanart = $derived(detail?.fanart && detail.fanart !== detail.poster ? api.posterUrl(detail.fanart, detail.fanartVersion) : null)
  let failedFanart = $state<string | null>(null)
  $effect.pre(() => { fanart; code; app.settings?.library_root; retryEpoch; failedFanart = null })
  let seenRetry = untrack(() => retryEpoch)
  $effect(() => {
    if (retryEpoch === seenRetry) return
    seenRetry = retryEpoch
    untrack(() => poster.retry())
  })
  const meta = $derived(detail?.meta)

  let mediaBusy=$state(false),mediaDone=$state(0),mediaTotal=$state(0)
  let mediaTask=$state<CancellableJob<void>|null>(null)
  onDestroy(()=>{generation++;void mediaTask?.cancel()})
  let favoriteBusy = $state(false)
  async function toggleFavorite() {
    if (!detail || favoriteBusy) return
    const { code, favorite } = detail
    favoriteBusy = true
    try {
      await setFavorite(code, !favorite)
      app.toast('ok', favorite ? '已取消收藏，可从历史撤销' : '已收藏，可从历史撤销')
    } catch (e) { app.toast('error', String(e), 5000) }
    finally { favoriteBusy = false }
  }

  async function act(kind:'play'|'reveal',part?:number){
    if(!armed||mediaBusy)return
    const current=generation,requested=code,root=app.settings?.library_root;mediaBusy=true;mediaDone=0;mediaTotal=0
    let unlisten:(()=>void)|undefined
    let cancelNotice:number|null=null
    function clearCancelNotice(){if(cancelNotice!==null){app.dismiss(cancelNotice);cancelNotice=null}}
    const request=cancellableJob(async id=>{
      unlisten=await listen('media:progress',e=>{if(generation===current&&request.jobId===e.jobId&&e.code===requested&&e.root===root&&e.kind===kind){mediaDone=e.doneBytes;mediaTotal=e.totalBytes}})
      if(current!==generation||request.cancelled)throw '媒体校验已取消'
      await (kind==='play'?api.play(requested,part,id):api.reveal(requested,part,id))
    },e=>{
      // A failed stop still matters after this detail has closed or changed.
      // The retry captures this request, never the current panel's task.
      clearCancelNotice()
      cancelNotice=app.toast('error',`${requested}：停止媒体校验失败：${String(e)}`,0,{
        label:'重试停止',run:()=>{clearCancelNotice();void request.cancel()},
      })
    })
    mediaTask=request
    try{
      await request.promise
      if(current===generation&&kind==='play'&&!request.cancelled)app.toast('info','已交给系统播放器打开')
    }catch(e){if(current===generation)app.toast('error',String(e),5000)}
    finally{unlisten?.();clearCancelNotice();if(current===generation){mediaBusy=false;mediaTask=null;}}
  }

  function leaveDetails(finish: () => void) {
    // Destruction (and even outrostart) can lag behind the close action.
    // Record cancellation before a fast backend response can settle the job.
    generation++
    void mediaTask?.cancel()
    finish()
  }
  function closeDetails() { leaveDetails(onclose) }

  const browsingBlocked = $derived(!navigation || navigation.stale || navigation.busy || cropping || mediaBusy || toolActive || favoriteBusy)
  function onkey(e: KeyboardEvent) {
    if (e.isComposing || e.defaultPrevented || cropping || document.querySelector('dialog[open]')) return
    if (e.key === 'Escape') { closeDetails(); return }
    if (browsingBlocked || !navigation || !panel?.contains(document.activeElement) || e.altKey || e.metaKey || e.ctrlKey || e.shiftKey) return
    if ((e.target as HTMLElement)?.closest('input, textarea, select, [contenteditable="true"]')) return
    if (e.key === 'ArrowLeft' && navigation.position > 0) { e.preventDefault(); navigation.move(-1) }
    if (e.key === 'ArrowRight' && navigation.position < navigation.total - 1) { e.preventDefault(); navigation.move(1) }
  }
</script>

<svelte:window onkeydown={onkey} bind:innerWidth={viewportWidth} onblur={() => { if (drag) { drag = null; rememberWidth() } }} />

{#if cropping}
  <ArtworkEditor {code} onsaved={() => attempt++} onclose={() => (cropping = false)} />
{/if}

<div class="scrim" role="presentation" onclick={closeDetails} transition:fade={{ duration: dur(200) }}></div>

{#if !narrow && armed && !cropping}
  <!-- Focusable ARIA window splitter: separator is interactive when it exposes a value and keyboard resizing. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="resize-handle" class:dragging={!!drag} role="separator" tabindex="0" aria-label="调整详情宽度" aria-controls="movie-detail-panel" aria-orientation="vertical" aria-valuemin={360} aria-valuemax={maxWidth} aria-valuenow={Math.round(panelWidth)} title="拖动调整宽度，双击恢复默认；方向键微调" style:right={`${panelWidth - 6}px`} onpointerdown={resizeStart} onpointermove={resizeMove} onpointerup={resizeEnd} onpointercancel={resizeEnd} onlostpointercapture={resizeEnd} onkeydown={resizeKey} ondblclick={resetWidth}></div>
{/if}
<div id="movie-detail-panel" class="panel" style:--detail-width={`${panelWidth}px`} class:armed bind:this={panel} tabindex="-1" role="complementary" aria-label="影片详情" aria-busy={loading} transition:slideIn onintroend={() => (armed = true)}>
  <div class="detail-header">
    {#if navigation}
      <div class="sequence" aria-label="连续浏览" title={toolActive ? '收起编辑或工具后可切换影片' : '按当前筛选顺序浏览'}>
        <button class="btn sm" aria-label="上一部影片" aria-keyshortcuts="ArrowLeft" title="上一部影片（←）" disabled={browsingBlocked || navigation.position <= 0} onclick={() => navigation?.move(-1)}>← 上一部</button>
        {#if navigation.stale}
          <button class="back-to-list" onclick={closeDetails} aria-label="返回列表重新选择影片">列表已更新，请重新选择</button>
        {:else}
          <span class="tnum" aria-live="polite">{navigation.position + 1} / {navigation.total}</span>
        {/if}
        <button class="btn sm" aria-label="下一部影片" aria-keyshortcuts="ArrowRight" title="下一部影片（→）" disabled={browsingBlocked || navigation.position >= navigation.total - 1} onclick={() => navigation?.move(1)}>下一部 →</button>
      </div>
    {/if}
    <button class="close btn icon ghost" aria-label="关闭详情" aria-keyshortcuts="Escape" title="关闭详情（Esc）" onclick={closeDetails}><Icon name="x" size={18} /></button>
  </div>

  {#if loading}
    <div class="skeleton"><div class="hero-sk" aria-hidden="true"></div><div class="body"><LoadingStatus label="正在读取影片详情…" /><div aria-hidden="true"><div class="l w60"></div><div class="l"></div><div class="l w80"></div></div></div></div>
  {:else if error}
    <div class="gone" role="alert"><p class="muted">无法读取影片详情：{error}</p><button class="btn" onclick={() => attempt++}>重试</button></div>
  {:else if !detail || !meta}
    <div class="gone"><p class="muted">这部影片已不在媒体库中。</p></div>
  {:else}
    <div class="hero">
      {#if fanart && failedFanart !== fanart}
        {#key fanart}<img class="hero-img" src={fanart} alt="" onerror={e => failedFanart = e.currentTarget.getAttribute('src')} />{/key}
      {:else if poster.loaded && poster.src}
        <img class="hero-img" src={poster.src} alt="" />
      {/if}
      <div class="hero-fade"></div>
    </div>

    <div class="content stagger">
      <div class="film-summary">
        <div class="top">
          <button class="poster" title="重新裁剪海报" aria-label="重新裁剪海报" onclick={() => (cropping = true)}>{#if poster.src}{#key poster.src}<img src={poster.src} alt="" onload={poster.displayed} onerror={poster.unavailable} />{/key}{/if}{#if poster.cached}<span class="cached-label" title="原图位置暂时无法读取">缓存海报</span>{/if}<span class="crop-hint" aria-hidden="true"><Icon name="pencil" size={14} />裁剪</span></button>
          <div class="head">
            <span class="code mono">{detail.code}</span>
            <h2>{meta.title ?? detail.code}</h2>
            {#if meta.original_title && meta.original_title !== meta.title}<p class="orig">{meta.original_title}</p>{/if}
            <div class="facts">
              {#if detail.year}<span>{meta.release_date ?? detail.year}</span>{/if}
              {#if meta.personal?.watched}<span>已看</span>{/if}
              {#if meta.personal?.rating}<span>个人评分 {meta.personal.rating} 分</span>{/if}
              {#if meta.runtime_min}<span>{meta.runtime_min} 分钟</span>{/if}
              {#if detail.contentType}<span>{CONTENT_TYPE_LABEL[detail.contentType] ?? detail.contentType}</span>{/if}
              {#if meta.scores.length}
                <span class="score tnum"><Icon name="star" size={11} />{(meta.scores.reduce((a, s) => a + s.score, 0) / meta.scores.length / 10).toFixed(1)}</span>
              {/if}
            </div>
          </div>
        </div>

        <div class="cta">
          <button class="btn primary" onclick={() => act('play', detail!.files.length > 1 ? 1 : undefined)} disabled={!detail.files.length||mediaBusy}><Icon name="play" size={14} />播放</button>
          <button class="btn" disabled={mediaBusy} onclick={() => act('reveal')}><Icon name="folder" size={15} />在文件夹中显示</button>
          <button class="btn" onclick={repair} disabled={repairFlow.running}>{repairRunning ? '正在补图…' : '补缺图'}</button>
          <button class="btn" class:on={detail.favorite} aria-pressed={detail.favorite} disabled={favoriteBusy} onclick={toggleFavorite}><Icon name="star" size={14} />{detail.favorite ? '取消收藏' : '收藏'}</button>
          {#if repairRunning}<button class="btn" onclick={() => repairFlow.cancel()}>停止补图</button>{/if}
        </div>
        {#key `${app.settings?.library_root}|${meta.code}`}<MovieTranslation {meta} onsaved={() => attempt++} />{/key}
        {#if mediaBusy}<div role="status" aria-label="媒体校验进度"><p>正在校验媒体来源…{mediaTotal?` ${Math.min(100,Math.round(mediaDone/mediaTotal*100))}%`:''}</p><button class="btn" onclick={()=>mediaTask?.cancel()}>取消媒体校验</button></div>{/if}
        {#if repairError||undoError}<p role="alert">补图失败：{repairError||undoError}</p>{/if}
        {#if repairResult}
          <div role="status" aria-label="补图结果">
            <p>{repairResult.cancelled ? '补图已停止' : repairResult.failed.length ? '补图失败' : '补图完成'}：写入 {repairResult.written} 张图片。</p>
            {#each repairResult.failed as failure}<p>{failure[0]}：{failure[1]}</p>{/each}
            {#each repairResult.warnings as warning}<p class="muted">{warning}</p>{/each}
            {#if repairResult.indexError}<p>图片已落盘，索引更新失败：{repairResult.indexError}</p>{/if}
            {#if repairResult.journalId && repairResult.written}<button class="btn" onclick={undoRepair}>撤销本次补图</button>{/if}
          </div>
        {/if}
      </div>

      <div class="toolbox" role="region" aria-label="影片工具">
        <h3>影片工具</h3>
        <div class="tool-grid">
          {#key `${code}:${app.settings?.library_root}`}
            <MetadataEditor onactive={active => activeTools.MetadataEditor = active} {meta} onsaved={() => attempt++} />
            <MetadataUpdater onactive={active => activeTools.MetadataUpdater = active} {meta} onsaved={() => attempt++} />
            <section aria-label="海报裁剪"><button class="btn" onclick={() => (cropping = true)}><Icon name="image" size={15}/>裁剪海报</button></section>
            <AppendFiles onactive={active => activeTools.AppendFiles = active} {code} onsaved={() => attempt++} />
            <ActorHosting onactive={active => activeTools.ActorHosting = active} {meta} onsaved={() => attempt++} />
            <LanguageExport onactive={active => activeTools.LanguageExport = active} {meta} onsaved={() => attempt++} />
            <SupplementFiles {code} onactive={active => activeTools.SupplementFiles = active} onsaved={() => attempt++} />
            <PackageExport {code} onactive={active => activeTools.PackageExport = active} />
            <PersonalEditor {meta} onactive={active => activeTools.PersonalEditor = active} onsaved={() => attempt++} />
          {/key}
        </div>
      </div>

      <div class="film-details">
        {#if meta.plot}
          <section><h3>简介</h3><p class="plot">{meta.plot}</p></section>
        {/if}

        {#if meta.actors.length}
          <section>
            <h3>演员</h3>
            <div class="chips">
              {#each meta.actors as actor, index}
                <button type="button" class="chip actor-chip" class:male={actor.gender === 'male'} aria-label={actor.name}
                  style:--n={Math.min(index, 12)} title={`按${actor.name}筛选影片`}
                  onclick={() => leaveDetails(() => onactor(actor.name))}>
                  <ActorAvatar {code} url={actor.thumb} localName={detail.localActorNames?.includes(actor.name) ? actor.name : undefined}
                    cachedFile={actor.thumb ? meta.hosted_actor_images?.[actor.thumb]?.file : undefined}
                    libraryRoot={app.settings?.library_root} size={24} placeholder />
                  <span>{actor.name}</span>
                </button>
              {/each}
            </div>
          </section>
        {/if}

        {#if meta.tags.length}
          <section>
            <h3>类别</h3>
            <div class="chips">{#each meta.tags as t, i}<span class="chip subtle" style:--n={Math.min(i, 12)}>{t}</span>{/each}</div>
          </section>
        {/if}

        <section>
          <h3>信息</h3>
          <dl>
            {#if meta.studio}<dt>片商</dt><dd>{meta.studio}</dd>{/if}
            {#if meta.publisher && meta.publisher !== meta.studio}<dt>发行商</dt><dd>{meta.publisher}</dd>{/if}
            {#if meta.series}<dt>系列</dt><dd>{meta.series}</dd>{/if}
            {#if meta.directors.length}<dt>导演</dt><dd>{meta.directors.join('、')}</dd>{/if}
            {#each meta.scores as s (s.site)}<dt>{SOURCE_NAMES[s.site] ?? s.site} 评分</dt><dd class="tnum">{(s.score / 10).toFixed(1)} / 10</dd>{/each}
          </dl>
        </section>

        <section>
          <h3>文件</h3>
          <ul class="files">
            {#each detail.files as f (f.path)}
              <li>
                <span class="fname" title={f.path}>{baseName(f.path)}</span>
                <span class="faint tnum">{fmtBytes(f.size)}</span>
                {#if detail.files.length > 1}<button class="btn sm ghost" onclick={() => act('play', f.part ?? undefined)}><Icon name="play" size={11} />播放</button>{/if}
              </li>
            {/each}
          </ul>
          <p class="faint dir mono" title={detail.dir}>{detail.dir}</p>
          {#key `${code}:${app.settings?.library_root}`}
            <MediaAnalysis {detail} onactive={active => activeTools.MediaAnalysis = active} onsaved={() => attempt++} />
          {/key}
        </section>
        <FieldSources {meta} />
      </div>
    </div>
  {/if}
</div>

<style>
  .scrim { position: fixed; inset: 0; z-index: 40; background: var(--scrim); backdrop-filter: blur(3px); }
  /* 滑入完成前按钮不接收点击(见 armed) */
  .panel:not(.armed) :global(button) { pointer-events: none; }
  .panel {
    position: fixed; z-index: 41; top: 0; right: 0; bottom: 0; width: var(--detail-width); max-width: 100%; container: detail-panel / inline-size;
    background: var(--surface-1); box-shadow: var(--shadow-3);
    overflow-y: auto; scrollbar-gutter: stable; outline: none;
  }
  .resize-handle { position:fixed; z-index:42; top:0; bottom:0; width:12px; cursor:ew-resize; touch-action:none; user-select:none; outline:none; }
  .resize-handle::after { content:''; position:absolute; top:0; bottom:0; left:5px; width:2px; background:transparent; transition:background var(--d-fast); }
  .resize-handle:hover::after, .resize-handle:focus-visible::after, .resize-handle.dragging::after { background:var(--accent); }
  .detail-header { position: sticky; top: 0; z-index: 4; display: flex; align-items: center; gap: var(--s2); padding: var(--s2) var(--s3); border-bottom: 1px solid var(--line); background: var(--surface-1); }
  .close { flex-shrink: 0; margin-inline-start: auto; }
  .sequence { display: flex; flex-wrap: wrap; align-items: center; gap: var(--s2); color: var(--text-2); font-size: var(--fs-xs); }
  .back-to-list { padding: var(--s1); border: 0; background: none; color: var(--accent); font: inherit; cursor: pointer; text-decoration: underline; text-underline-offset: 2px; }
  .sequence > .btn { min-inline-size: 76px; }
  /* 背景图慢慢推近落定(Ken Burns),溢出部分由 .hero 裁掉 */
  .hero { height: 220px; position: relative; overflow: hidden; filter: saturate(1.1); }
  .hero-img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; object-position: center 30%; animation: heroIn 1400ms var(--ease-out) both; }
  @keyframes heroIn { from { opacity: 0; transform: scale(1.14); } }
  .hero::after { content: ''; position: absolute; inset: 0; backdrop-filter: blur(22px) brightness(0.7); }
  .hero-fade { position: absolute; inset: 0; z-index: 1; background: linear-gradient(to bottom, transparent 30%, var(--surface-1)); }
  .content { position: relative; z-index: 2; margin-top: -92px; padding: 0 clamp(20px, 4cqi, 32px) var(--s7); display: flex; flex-direction: column; gap: 24px; }
  .film-summary, .film-details { display: flex; flex-direction: column; gap: 24px; min-width: 0; }
  .top { display: flex; gap: var(--s4); align-items: flex-end; }
  .poster { flex-shrink: 0; width: 132px; aspect-ratio: var(--poster-ratio); border-radius: var(--r-md); overflow: hidden; background: var(--surface-3); box-shadow: var(--shadow-3); transition: transform var(--d-slow) var(--ease-back); }
  .poster:hover { transform: translateY(-4px) rotate(-1.5deg) scale(1.03); }
  .poster { animation: posterIn 620ms 80ms var(--ease-back) both; }
  @keyframes posterIn { from { opacity: 0; transform: translateY(18px) rotate(-4deg) scale(0.9); } }
  .cached-label { position: absolute; left: 6px; top: 6px; background: rgb(12 12 16 / .72); color: white; padding: 2px 6px; border-radius: var(--r-pill); font-size: var(--fs-xs); }
  .poster img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .poster { position: relative; padding: 0; border: 0; cursor: pointer; }
  .crop-hint { position: absolute; left: 50%; bottom: var(--s2); transform: translateX(-50%); display: inline-flex; align-items: center; gap: 4px; padding: 3px 9px; border-radius: var(--r-pill); font-size: var(--fs-xs); color: #fff; background: rgb(12 12 16 / 0.62); backdrop-filter: blur(8px); opacity: 0; transition: opacity var(--d-base) var(--ease-out); }
  .poster:hover .crop-hint, .poster:focus-visible .crop-hint { opacity: 1; }
  .head { min-width: 0; padding-bottom: 2px; }
  .code { color: var(--accent); font-weight: 600; font-size: var(--fs-sm); }
  h2 { overflow-wrap:anywhere; font-size: var(--fs-xl); line-height: 1.3; font-weight: 700; margin: 2px 0; letter-spacing: -0.005em; }
  .orig { color: var(--text-2); font-size: var(--fs-sm); }
  .facts { display: flex; flex-wrap: wrap; gap: var(--s1) var(--s3); margin-top: var(--s2); color: var(--text-2); font-size: var(--fs-sm); }
  .facts span + span::before { content: '·'; margin-right: var(--s3); color: var(--text-3); }
  .score { color: var(--accent); display: inline-flex; align-items: center; gap: 3px; }
  .toolbox { container: detail-tools / inline-size; padding: 16px 0; border-top: 1px solid var(--line); border-bottom: 1px solid var(--line); }
  .tool-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--s1) var(--s2); }
  @container detail-tools (min-width: 480px) { .tool-grid { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
  .tool-grid > :global(section) { display: contents; }
  .tool-grid :global(.tool-content) {
    order: 1; grid-column: 1 / -1; min-width: 0; container: tool-form / inline-size;
    padding: clamp(12px, 3cqi, 24px); margin-top: var(--s2);
    border: 1px solid var(--line); border-radius: var(--r-md); background: var(--surface-2);
  }
  .tool-grid > :global(section > button:first-child) {
    width: 100%; min-width: 0; min-height: max(44px, calc(2.4em + 12px)); height: auto; margin: 0; padding: 6px 8px; gap: 6px;
    background: transparent; box-shadow: none; color: var(--text-2);
    font-size: var(--fs-sm); font-weight: 500; line-height: 1.2; text-align: left; justify-content: flex-start;
  }
  .tool-grid > :global(section > button:first-child:hover) { color: var(--accent); background: var(--accent-soft); transform: none; }
  .tool-grid > :global(section > button:first-child[aria-expanded=true]) { color: var(--accent); background: var(--accent-soft); }
  .tool-grid > :global(section > button:first-child > .i-chevron-down) { margin-inline-start: auto; opacity: .75; transition: transform var(--d-fast); }
  .tool-grid > :global(section > button:first-child[aria-expanded=true] > .i-chevron-down) { transform: rotate(180deg); }
  .tool-grid > :global(section > button:first-child > svg) { flex-shrink: 0; }
  .tool-grid :global(input:not([type=checkbox])), .tool-grid :global(textarea), .tool-grid :global(select) { max-width: 100%; min-width: 0; }
  .tool-grid :global(p), .tool-grid :global(ins), .tool-grid :global(del) { overflow-wrap: anywhere; }
  .tool-grid :global(button) { max-width: 100%; white-space: normal; }
  .cta { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); gap:12px; }
  .cta > .btn { min-width:0; min-height:44px; height:auto; padding:10px 12px; white-space:normal; }
  .toolbox > h3 { margin-bottom:8px; }
  .tool-grid :global(.tool-content > p) { margin:12px 0; line-height:1.6; }
  .tool-grid :global(.tool-fields) { display:grid; grid-template-columns:minmax(0, 1fr); gap:var(--s3); }
  .tool-grid :global(.tool-fields > .wide) { grid-column:1 / -1; }
  @container tool-form (min-width: 420px) {
    .tool-grid :global(.tool-fields) { grid-template-columns:repeat(2, minmax(0, 1fr)); }
  }
  .tool-grid :global(.tool-field) { display:grid; align-content:start; gap:var(--s1); min-width:0; }
  .tool-grid :global(.tool-field > .input) { width:100%; background:var(--surface-1); border:1px solid var(--line); }
  .tool-grid :global(.tool-field > textarea.input) { height:auto; min-height:34px; padding-block:6px; resize:vertical; }
  .tool-grid :global(.tool-content .btn) { min-height:40px; height:auto; }
  .tool-grid :global(.tool-actions) { display:flex; flex-wrap:wrap; justify-content:flex-end; gap:var(--s2); margin-block-start:var(--s3); }
  .tool-grid :global(.tool-actions.start) { justify-content:flex-start; }
  .tool-grid :global(.tool-actions > .btn) { flex:0 1 112px; height:auto; min-width:0; margin:0; padding:var(--s2); line-height:1.25; }
  @container detail-panel (min-width: 700px) { .cta { grid-template-columns:repeat(4, minmax(0, 1fr)); } }
  /* 收藏:星标转一圈弹出 */
  .cta .on { color: var(--warn); }
  .cta .on :global(svg) { animation: starPop 560ms var(--ease-back); }
  @keyframes starPop { 0% { transform: scale(0.4) rotate(-90deg); } 60% { transform: scale(1.35) rotate(12deg); } 100% { transform: scale(1) rotate(0); } }
  h3 { font-size: var(--fs-xs); font-weight: 600; letter-spacing: 0.06em; color: var(--text-3); margin-bottom: var(--s2); text-transform: uppercase; }
  .plot { overflow-wrap:anywhere; color: var(--text-1); font-size: var(--fs-md); line-height: 1.75; white-space: pre-wrap; }
  .chips { display: flex; flex-wrap: wrap; gap: 10px; }
  .chip { max-width:100%; overflow-wrap:anywhere; padding: 4px 11px; border-radius: var(--r-pill); background: var(--accent-soft); color: var(--accent); font-size: var(--fs-sm); font-weight: 500; transition: transform var(--d-base) var(--ease-back), background var(--d-fast); }
  .chip:hover { transform: translateY(-2px); }
  .chip { animation: chipIn 360ms var(--ease-back) both; animation-delay: calc(240ms + var(--n, 0) * 28ms); }
  @keyframes chipIn { from { opacity: 0; transform: translateY(6px) scale(0.85); } }
  .chip.male { background: var(--info-soft); color: var(--info); }
  .actor-chip { display: inline-flex; align-items: center; gap: 6px; padding-left: 6px; border: 1px solid transparent; text-align: start; }
  .actor-chip:hover { border-color: currentColor; }
  .actor-chip span { min-width: 0; }
  .chip.subtle { background: var(--surface-3); color: var(--text-2); }
  dl { display: grid; grid-template-columns: auto 1fr; gap: var(--s2) var(--s5); margin: 0; font-size: var(--fs-sm); }
  dt { color: var(--text-3); }
  dd { margin: 0; min-width:0; overflow-wrap:anywhere; }
  .files { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: var(--s1); }
  .files li { display: flex; align-items: center; gap: var(--s3); padding: var(--s2) var(--s3); background: var(--surface-2); border-radius: var(--r-sm); font-size: var(--fs-sm); transition: background var(--d-fast), transform var(--d-base) var(--ease-out); }
  .files li:hover { background: var(--surface-3); transform: translateX(2px); }
  .fname { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dir { margin-top: var(--s2); font-size: var(--fs-xs); word-break: break-all; }
  .skeleton .hero-sk { height: 220px; background: var(--surface-2); animation: pulse 1.4s ease-in-out infinite; }
  .skeleton .body { padding: var(--s5); display: flex; flex-direction: column; gap: var(--s3); }
  .l { height: 14px; border-radius: 7px; background: var(--surface-3); animation: pulse 1.4s ease-in-out infinite; }
  .w60 { width: 60%; } .w80 { width: 80%; }
  .gone { padding: var(--s7) var(--s5); text-align: center; }
  @container detail-panel (max-width: 430px) {
    .top { flex-direction:column; align-items:flex-start; }
    .poster { width:112px; }
  }
  @media (max-width: 720px) {
    .panel { bottom: calc(64px + env(safe-area-inset-bottom)); }
  }
</style>
