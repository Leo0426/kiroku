<script module lang="ts">
  import type { MovieCard } from '../lib/types'

  export interface PosterMenu {
    card: MovieCard
    index: number
    trigger: HTMLButtonElement
    x: number
    y: number
  }
</script>

<script lang="ts">
  import { untrack } from 'svelte'
  import { app } from '../lib/state.svelte'
  import { posterImage } from '../lib/poster-image.svelte'
  import { reduced } from '../lib/motion'
  import Icon from './Icon.svelte'

  /** delay < 0 表示不播放入场动画(滚动中新出现的卡片不应再动) */
  let { card, delay = -1, onopen, onmenu, layout = 'posters', index = 0, tabIndex, onfocus, retryEpoch, onretryfailed }: {
    card: MovieCard | null
    delay?: number
    onopen?: (code: string, index: number, trigger: HTMLButtonElement) => void
    onmenu?: (menu: PosterMenu) => void
    layout?: 'posters' | 'list'
    index?: number
    tabIndex?: number
    onfocus?: () => void
    retryEpoch?: number
    onretryfailed?: (code: string) => void
  } = $props()

  // 键盘(Shift+F10 / 菜单键)触发时没有鼠标坐标,改用卡片位置
  function contextmenu(e: MouseEvent | KeyboardEvent) {
    if (!card || !onmenu) return
    e.preventDefault()
    const trigger = e.currentTarget as HTMLButtonElement
    const r = trigger.getBoundingClientRect()
    const pointer = e instanceof MouseEvent && (e.clientX !== 0 || e.clientY !== 0)
    onmenu({ card, index, trigger, x: pointer ? e.clientX : r.left + r.width / 2, y: pointer ? e.clientY : r.top + r.height / 2 })
  }
  function menuKey(e: KeyboardEvent) {
    if (e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.repeat) return
    if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) contextmenu(e)
  }

  // 悬停时海报随指针轻微倾斜,高光跟着光标走;只响应鼠标,触屏与减少动态效果时不动
  let poster: HTMLDivElement | undefined = $state()
  function tilt(e: PointerEvent) {
    if (!poster || layout === 'list' || e.pointerType !== 'mouse' || reduced()) return
    const r = poster.getBoundingClientRect()
    const x = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width))
    const y = Math.min(1, Math.max(0, (e.clientY - r.top) / r.height))
    poster.style.setProperty('--rx', `${((0.5 - y) * 9).toFixed(2)}deg`)
    poster.style.setProperty('--ry', `${((x - 0.5) * 11).toFixed(2)}deg`)
    poster.style.setProperty('--gx', `${(x * 100).toFixed(1)}%`)
    poster.style.setProperty('--gy', `${(y * 100).toFixed(1)}%`)
  }
  function untilt() {
    for (const k of ['--rx', '--ry', '--gx', '--gy']) poster?.style.removeProperty(k)
  }

  const preview = posterImage(() => card, () => app.settings?.library_root, code => onretryfailed?.(code))
  let lastEpoch = untrack(() => retryEpoch)
  let cardButton: HTMLButtonElement | undefined = $state()
  function retryImage() {
    preview.retry(true)
    cardButton?.focus({ preventScroll: true })
  }
  $effect(() => {
    const epoch = retryEpoch
    if (epoch === undefined || epoch === lastEpoch) return
    lastEpoch = epoch
    untrack(() => preview.retry())
  })
</script>

{#if card}
  <div class="card-frame" class:row={layout === 'list'}>
    <button
      bind:this={cardButton}
      class="pcard"
      data-card-index={index}
      tabindex={tabIndex}
      {onfocus}
      class:list={layout === 'list'}
      class:enter={delay >= 0}
      style="--delay:{Math.max(delay, 0)}ms"
      aria-label="{card.code} {card.title ?? ''}{preview.cached ? '，缓存海报' : ''}"
      title={preview.cached ? '缓存海报，原图位置暂时无法读取。点击查看影片详情。' : `查看 ${card.code} 的影片详情`}
      aria-keyshortcuts="Shift+F10"
      onclick={e => onopen?.(card.code, index, e.currentTarget)}
      oncontextmenu={contextmenu}
      onkeydown={menuKey}
      onpointermove={tilt}
      onpointerleave={untilt}
    >
      <div class="poster" bind:this={poster}>
        {#if preview.src}
          {#key preview.src}
          <img class:ready={preview.loaded} src={preview.src} alt="" loading="lazy" decoding="async" draggable="false" onload={preview.displayed} onerror={preview.unavailable} />
          {/key}
        {/if}
        <div class="ph" class:ready={preview.loaded} class:skeleton-fill={!!card.poster && !preview.failed && !preview.loaded} aria-hidden="true"><Icon name="image" size={26} /><span>{preview.failed ? '海报无法读取' : !card.poster ? '暂无海报' : card.code}</span></div>
        {#if preview.cached && layout !== 'list'}<span class="badge cached">缓存海报</span>{/if}
        <div class="shade"></div>
        <div class="glare" aria-hidden="true"></div>
        {#if card.score !== null && card.score >= 85}
          <span class="badge score tnum"><Icon name="star" size={10} />{(card.score / 10).toFixed(1)}</span>
        {/if}
        {#if card.parts > 1}<span class="badge parts tnum">{card.parts} 个分片</span>{/if}
        {#if card.watched && layout !== 'list'}<span class="badge watched"><Icon name="check" size={11} />已看</span>{/if}
        {#if card.favorite}<span class="badge fav" role="img" aria-label="已收藏" title="已收藏"><Icon name="star" size={11} /></span>{/if}
        <span class="play" aria-hidden="true"><Icon name="arrow-right" size={20} /></span>
      </div>
      <div class="meta">
        <div class="title">{card.title ?? card.code}</div>
        <div class="sub"><span class="mono">{card.code}</span>{#if card.year}<span class="faint"> · {card.year}</span>{/if}</div>
        {#if layout === 'list'}<div class="sub">{card.actors.join(' / ') || '暂无演员资料'}</div>{/if}
      </div>
      {#if layout === 'list'}<div class="row-facts"><span>{card.score === null ? '暂无评分' : `${(card.score / 10).toFixed(1)} 分`}</span><span>{card.parts} 个文件{card.watched ? ' · 已看' : ''}{card.personalRating ? ` · 个人 ${card.personalRating} 分` : ''}{card.favorite ? ' · 已收藏' : ''}{preview.cached ? ' · 缓存海报' : ''}</span></div>{/if}
    </button>
    {#if preview.failed}
      <button type="button" class="btn sm poster-retry" data-poster-for={index} tabindex={tabIndex} {onfocus} aria-label="重试 {card.code} 的海报"
        title="重新读取这张海报，请确认媒体盘已连接" onclick={retryImage}>
        <Icon name="refresh" size={14} /><span>重试海报</span>
      </button>
    {/if}
  </div>
{:else}
  <div class="pcard skel" class:list={layout === 'list'} aria-hidden="true">
    <div class="poster"></div>
    <div class="meta"><div class="line"></div><div class="line short"></div></div>
  </div>
{/if}

<style>
  .card-frame { min-width: 0; position: relative; }
  .poster-retry { position: absolute; left: 50%; top: calc(50% - (48px * var(--text-scale, 1) + var(--s2)) / 2 + 36px); transform: translateX(-50%); white-space: nowrap; }
  .row .poster-retry { left: 6px; top: 50%; width: 42px; height: 40px; transform: translateY(-50%); }
  .row .poster-retry span { display: none; }
  .pcard {
    display: flex; flex-direction: column; gap: var(--s2); width: 100%; min-width: 0;
    padding: 0; border: 0; background: transparent; text-align: left; color: inherit;
  }
  .enter { animation: enter 460ms var(--ease-out) both; animation-delay: var(--delay); }
  @keyframes enter { from { opacity: 0; transform: translateY(14px) scale(0.97); } }
  @media (prefers-reduced-motion: reduce) { .enter { animation: none; } }

  .poster {
    position: relative; width: 100%; aspect-ratio: var(--poster-ratio); overflow: hidden; border-radius: var(--r-md);
    background: var(--surface-2);
    --tilt: perspective(720px) rotateX(var(--rx, 0deg)) rotateY(var(--ry, 0deg));
    transition: transform var(--d-base) var(--ease-out), box-shadow var(--d-base) var(--ease-out);
    will-change: transform;
  }
  .pcard:hover .poster, .pcard:focus-visible .poster { transform: translateY(-5px) scale(1.03) var(--tilt); box-shadow: var(--shadow-3); }
  .pcard:active .poster { transform: translateY(-1px) scale(0.99) var(--tilt); }
  .pcard:focus-visible { outline: none; }
  .pcard:focus-visible .poster { box-shadow: 0 0 0 2px var(--accent), var(--shadow-3); }

  img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; opacity: 0; transition: opacity var(--d-slow) var(--ease-out); }
  img.ready { opacity: 1; }
  .ph {
    position: absolute; inset: 0; display: flex; flex-direction:column; align-items:center; justify-content:center; gap:var(--s3); padding: var(--s3); pointer-events:none;
    background: linear-gradient(150deg, var(--surface-3), var(--surface-1)); color: var(--text-3);
    font-family: var(--font-mono); font-size: var(--fs-sm); font-weight: 600;
  }
  .ph { transition:opacity var(--d-slow) var(--ease-out); }
  .ph.ready { opacity:0; }
  .ph.skeleton-fill { background:linear-gradient(100deg,var(--surface-2) 30%,var(--surface-3) 50%,var(--surface-2) 70%); background-size:200% 100%; }
  .shade { position: absolute; inset: 0; background: linear-gradient(to top, rgb(0 0 0 / 0.5), transparent 38%); opacity: 0; transition: opacity var(--d-base) var(--ease-out); pointer-events: none; }
  .pcard:hover .shade, .pcard:focus-visible .shade { opacity: 1; }
  .glare {
    position: absolute; inset: 0; pointer-events: none; opacity: 0;
    background: radial-gradient(circle at var(--gx, 50%) var(--gy, 0%), rgb(255 255 255 / 0.2), transparent 55%);
    transition: opacity var(--d-base) var(--ease-out);
  }
  .pcard:hover .glare { opacity: 1; }

  .badge {
    position: absolute; display: inline-flex; align-items: center; gap: 3px; height: 20px; padding: 0 7px;
    border-radius: var(--r-pill); font-size: 10.5px; font-weight: 600; color: #fff;
    background: rgb(12 12 16 / 0.62); backdrop-filter: blur(8px);
  }
  .cached, .watched { left: var(--s2); bottom: var(--s2); }
  .poster:has(.cached) .watched { bottom: 34px; }
  .score { top: var(--s2); right: var(--s2); color: var(--accent-hover); }
  .parts { left: var(--s2); top: var(--s2); }
  .play {
    position: absolute; right: var(--s3); bottom: var(--s3); width: 38px; height: 38px; border-radius: 50%;
    display: grid; place-items: center; background: var(--accent); color: var(--accent-ink);
    box-shadow: 0 6px 18px rgb(0 0 0 / 0.4); opacity: 0; transform: scale(0.7);
    transition: opacity var(--d-base) var(--ease-out), transform var(--d-base) var(--ease-spring);
  }
  .pcard:hover .play, .pcard:focus-visible .play { opacity: 1; transform: scale(1); }

  .meta { padding: 0 2px; height: calc(48px * var(--text-scale, 1)); overflow: hidden; }
  .meta { transition: transform var(--d-base) var(--ease-out); }
  .pcard:hover .meta { transform: translateY(2px); }
  .title { transition: color var(--d-fast); }
  .pcard:hover .title { color: var(--accent-hover); }
  .title { font-size: var(--fs-sm); font-weight: 600; line-height: 1.35; display: -webkit-box; -webkit-line-clamp: 1; line-clamp: 1; -webkit-box-orient: vertical; overflow: hidden; }
  .sub { font-size: var(--fs-xs); color: var(--text-2); margin-top: 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

  .skel .poster, .skel .line {
    background: linear-gradient(100deg, var(--surface-2) 30%, var(--surface-3) 50%, var(--surface-2) 70%); background-size: 200% 100%;
    animation: shimmer 1.6s linear infinite; box-shadow: none;
  }
  .line { height: 11px; border-radius: 6px; margin: 6px 0 0; width: 80%; }
  .line.short { width: 45%; }
  .badge.fav { left: auto; right: 8px; top: 8px; bottom: auto; color: var(--warn); }
  .poster:has(.fav) .score { top:34px; }
  .pcard.list { flex-direction:row; height:calc(72px * var(--text-scale, 1)); gap:14px; padding:6px 12px 6px 6px; border-radius:var(--r-sm); background:var(--surface-1); align-items:center; }
  .list .poster { width:42px; height:60px; aspect-ratio:auto; flex-shrink:0; border-radius:5px; transform:none; box-shadow:none; }
  .list .meta { height:auto; flex:1; min-width:0; transform:none; }
  .list .title { font-size:var(--fs-md); }.list .badge,.list .play,.list .glare,.list .shade,.list .ph span { display:none; }
  .row-facts { display:flex; flex-direction:column; gap:5px; text-align:right; color:var(--text-2); font-size:var(--fs-xs); flex-shrink:0; }
  @media(max-width:560px) { .row-facts { max-width:80px; }.pcard.list { gap:10px; }.list .title { font-size:var(--fs-sm); } }
</style>
