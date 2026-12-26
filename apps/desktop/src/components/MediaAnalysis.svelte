<script lang="ts">
  import { onDestroy } from 'svelte'
  import { api } from '../lib/api'
  import { app } from '../lib/state.svelte'
  import { baseName } from '../lib/format'
  import { cancellableJob, type CancellableJob } from '../lib/cancellable-job'
  import type { MovieDetail, BatchEditPreview } from '../lib/types'
  import StreamDetails from './StreamDetails.svelte'

  let { detail, onsaved, onactive }: {
    detail: MovieDetail
    onsaved: () => void
    onactive: (active: boolean) => void
  } = $props()
  let exportNfo = $state(false)
  let error = $state('')
  let task = $state.raw<CancellableJob<unknown> | null>(null)
  let preview = $state.raw<BatchEditPreview | null>(null)
  let disposed = false
  const item = $derived(preview?.items[0])
  const measured = $derived(detail.files.filter(file => file.mediaInfo))

  function discard() {
    if (preview) void api.batchEditDiscard(preview.token).catch(e => { error = String(e) })
    preview = null
    onactive(false)
  }

  onDestroy(() => {
    disposed = true
    void task?.cancel()
    discard()
  })

  async function analyze() {
    if (task) return
    const code = detail.code
    error = ''
    onactive(true)
    const request = cancellableJob(id => api.batchEditPreview([code], {kind:'mediaInfo', exportNfo}, id), e => { error = String(e) })
    task = request
    try {
      const p = await request.promise
      if (disposed || request.cancelled || !p.items.length) {
        await api.batchEditDiscard(p.token)
        if (!disposed && !request.cancelled) error = p.failures?.join('。') || '没有可读取的视频轨道'
      } else preview = p
    } catch (e) { error = String(e) }
    finally {
      task = null
      if (!preview && !disposed) onactive(false)
    }
  }

  async function save() {
    if (task || !preview) return
    const p = preview
    error = ''
    const request = cancellableJob(id => api.batchEditApply(p.token, p.root, id), e => { error = String(e) })
    task = request
    try {
      const result = await request.promise
      const saved = result.results[0]
      if (!saved) throw result.failed[0] ?? (result.cancelled ? '已停止' : '没有可保存的变化')
      if (saved.error) throw saved.error
      app.libraryVersion++
      void app.recovery.refresh()
      if (saved.indexError) app.toast('error', '文件信息已保存，索引更新失败。' + saved.indexError)
      else app.toast('ok', '文件信息已保存，可在历史中撤销')
      if (!disposed) onsaved()
    } catch (e) { error = String(e) }
    finally {
      task = null
      if (!disposed) discard()
    }
  }
</script>

<div class="analysis">
  {#if item}
    <section class="review" aria-label="文件分析预览">
      <strong>文件分析预览</strong>
      {#each Object.entries(item.mediaInfo ?? {}) as [name, info]}
        <div class="version"><span class="mono">{name}</span><StreamDetails {info} /></div>
      {/each}
      {#if item.changes.some(change => change.field === 'streamdetails')}<p>将补写主视频轨道到 NFO。</p>{/if}
      {#each item.warnings ?? [] as warning}<p class="muted">{warning}</p>{/each}
      {#if !item.changes.length}<p>文件信息已是最新，无需写入。</p>{/if}
      <div class="actions">
        <button class="btn sm" disabled={!!task} onclick={discard}>放弃分析结果</button>
        <button class="btn sm primary" disabled={!!task || !item.changes.length} onclick={save}>保存文件信息</button>
      </div>
    </section>
  {:else}
    {#if measured.length}
      <section class="review" aria-label="已保存的文件信息">
        {#each measured as file}
          <div class="version"><span class="mono">{baseName(file.path)}</span><StreamDetails info={file.mediaInfo!} /></div>
        {/each}
      </section>
    {/if}
    <div class="actions">
      <button class="btn sm" disabled={!!task || !detail.files.length} onclick={analyze}>分析视频文件</button>
      <label><input type="checkbox" class="checkbox" bind:checked={exportNfo} disabled={!!task}/>补写主视频轨道到 NFO</label>
    </div>
    <p class="muted">先预览，保存到 kiroku.json 后可按实测参数筛选。已有的 NFO 轨道会保留。</p>
  {/if}
  {#if task}<div class="actions" role="status">{preview ? '保存中…' : '正在读取视频轨道…'}<button class="btn sm" onclick={() => task?.cancel()}>停止</button></div>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
</div>

<style>
  .analysis, .review, .version { display: grid; gap: var(--s2); min-width: 0; }
  .analysis { margin-top: var(--s3); font-size: var(--fs-sm); overflow-wrap: anywhere; }
  .version { background:var(--surface-2); border-radius:var(--r-sm); padding:var(--s3); }
  .actions, label { display:flex; align-items:center; flex-wrap:wrap; gap:var(--s2); }
  p { margin:0; line-height:1.5; }
  [role=alert] { color:var(--danger); }
</style>
