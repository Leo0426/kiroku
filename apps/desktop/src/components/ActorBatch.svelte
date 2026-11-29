<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte'
  import { api } from '../lib/api'
  import { app } from '../lib/state.svelte'
  import { listen } from '../lib/events'
  import { cancellableJob, type CancellableJob } from '../lib/cancellable-job'
  import { resolveExportCodes, type ExportScope as Scope } from '../lib/export-scope'
  import type { ActorBatchPreview, BatchEditResult, Query } from '../lib/types'
  import ExportScope from './ExportScope.svelte'
  import LoadingStatus from './LoadingStatus.svelte'

  let { query }: { query: Query } = $props()
  let opened = $state(false), busy = $state(''), error = $state(''), message = $state('')
  let scope = $state<Scope>({ kind: 'library' })
  let findSources = $state(false)
  let preview = $state.raw<ActorBatchPreview | null>(null)
  let result = $state.raw<BatchEditResult | null>(null)
  let task = $state.raw<CancellableJob<unknown> | null>(null)
  let scopeRead = $state.raw<AbortController | null>(null)
  let generation = 0
  let done = $state(0), total = $state(0), failed = $state(0), page = $state(0)
  const pageSize = 30
  const rows = $derived(preview?.items.slice(page * pageSize, (page + 1) * pageSize) ?? [])

  function cancel() {
    scopeRead?.abort()
    void task?.cancel()
  }
  function discard() {
    const token = preview?.token
    preview = null
    if (token) void api.actorBatchDiscard(token).catch(() => {})
  }
  function close() {
    generation++
    cancel()
    discard()
    opened = false
    task = null
    scopeRead = null
    result = null
    busy = error = message = ''
  }
  onDestroy(close)
  $effect(() => { app.settings?.library_root; untrack(close) })
  onMount(() => {
    let alive = true
    const subscriptions = [
      listen('actor:preview', event => {
        if (task?.jobId === event.jobId) { done = event.done; total = event.total }
      }),
      listen('batch:edit', event => {
        if (task?.jobId === event.jobId) { done = event.completed; failed = event.failed }
      }),
    ]
    let releases: (() => void)[] = []
    for (const subscription of subscriptions) {
      void subscription.then(off => { if (alive) releases.push(off); else off() }).catch(() => {})
    }
    return () => { alive = false; releases.forEach(off => off()); releases = [] }
  })

  async function inspect() {
    if (busy) return
    const current = generation
    const controller = new AbortController()
    scopeRead = controller
    busy = '正在读取影片范围…'
    error = message = ''
    done = total = page = 0
    try {
      const codes = await resolveExportCodes($state.snapshot(scope), $state.snapshot(query), controller.signal)
      controller.signal.throwIfAborted()
      if (current !== generation) return
      if (!codes.length) throw '当前范围没有影片'
      scopeRead = null
      busy = '正在准备头像预览…'
      total = codes.length
      const request = cancellableJob(id => api.actorBatchPreview(codes, findSources, id), e => {
        if (current === generation) error = String(e)
      })
      task = request
      const value = await request.promise
      if (current === generation && !request.cancelled) preview = value
      else void api.actorBatchDiscard(value.token).catch(() => {})
    } catch (e) {
      if (current === generation) error = controller.signal.aborted ? '预览已停止' : String(e)
    } finally {
      if (current === generation) { scopeRead = null; task = null; busy = '' }
    }
  }
  async function apply() {
    if (!preview?.actionable || busy) return
    const current = generation, accepted = preview
    busy = '正在保存头像…'
    error = ''
    done = failed = 0
    total = accepted.actionable
    const request = cancellableJob(id => api.actorBatchApply(accepted.token, accepted.root, id), e => {
      if (current === generation) error = String(e)
    })
    task = request
    try {
      const saved = await request.promise
      if (saved.results.length) app.libraryVersion++
      if (current === generation) result = saved
    } catch (e) {
      if (current === generation) { error = String(e); discard() }
    } finally {
      if (current === generation) { task = null; busy = '' }
    }
  }
  async function undo() {
    if (!result || busy) return
    const current = generation, batch = result
    const undone = new Set<string>()
    busy = '正在撤销头像更新…'
    error = ''
    try {
      for (const item of [...batch.results].reverse()) {
        if (current !== generation) break
        const restored = await api.rollback(item.journalId, item.root)
        if (restored.failures.length || restored.indexError) {
          throw [...restored.failures, restored.indexError].filter(Boolean).join(' · ')
        }
        undone.add(item.journalId)
      }
    } catch (e) {
      if (current === generation) error = String(e)
    } finally {
      if (undone.size) app.libraryVersion++
      if (current === generation) {
        const remaining = batch.results.filter(item => !undone.has(item.journalId))
        result = remaining.length ? { ...batch, results: remaining } : null
        if (!remaining.length) {
          discard()
          message = '已撤销本批头像更新'
        }
        busy = ''
      }
    }
  }
</script>

{#snippet review(value: ActorBatchPreview)}
  {#each rows as item (item.code)}
    <details>
      <summary>{item.code} · 待写入 {item.ready} · 已有托管 {item.hosted} · 本地 {item.local} · 缺图 {item.missing}{item.needsCast && !item.newCast.length ? ' · 缺演员名单' : ''}</summary>
      {#if item.newCast.length}<p>拟补演员名单：{item.newCast.join('、')}</p>{/if}
      {#each item.warnings as warning}<p>{warning}</p>{/each}
    </details>
  {/each}
  {#if value.items.length > pageSize}
    <div class="actions">
      <button class="btn sm" disabled={page === 0} onclick={() => page--}>上一页</button>
      <span>{page + 1} / {Math.ceil(value.items.length / pageSize)}</span>
      <button class="btn sm" disabled={(page + 1) * pageSize >= value.items.length} onclick={() => page++}>下一页</button>
    </div>
  {/if}
{/snippet}

<section aria-label="批量补演员头像">
  <button class="btn" aria-expanded={opened} disabled={!!busy} onclick={() => opened ? close() : opened = true}>批量补演员头像</button>
  {#if opened}
    <div class="body">
      {#if preview && !result}
        <p><strong>将写回 {preview.actionable} 部影片</strong>，共检查 {preview.items.length} 部</p>
        {#if !preview.actionable}<p class="muted">没有可保存的变更，可查看各影片的检查结果。</p>{/if}
        {@render review(preview)}
        <div class="actions">
          <button class="btn primary" disabled={!!busy || !preview.actionable} onclick={apply}>确认批量补头像</button>
          <button class="btn" disabled={!!busy} onclick={discard}>返回修改范围</button>
        </div>
      {:else if result}
        <p role="status">已保存 {result.results.filter(item => !item.error).length} 部影片{result.cancelled ? '，任务已停止' : ''}</p>
        {#each result.failed as failure}<p role="alert">{failure}</p>{/each}
        {#each result.results as item}
          {#if item.error || item.indexError}<p role="alert">{item.code}：{[item.error, item.indexError].filter(Boolean).join(' · ')}</p>{/if}
        {/each}
        {#if preview}
          <details>
            <summary>查看头像检查结果</summary>
            {@render review(preview)}
          </details>
        {/if}
        <div class="actions">
          {#if result.results.length}<button class="btn" disabled={!!busy} onclick={undo}>撤销本批头像更新</button>{/if}
          <button class="btn" disabled={!!busy} onclick={() => { discard(); result = null }}>开始新一批</button>
        </div>
      {:else if app.settings?.actor_hosting.enabled}
        <ExportScope {query} bind:scope disabled={!!busy} labelPrefix="头像 " />
        <label class="actions">头像来源
          <select class="input" aria-label="批量头像来源" value={findSources ? 'find' : 'known'} disabled={!!busy}
            onchange={event => findSources = event.currentTarget.value === 'find'}>
            <option value="known">只使用已有头像链接</option>
            <option value="find">查找并补齐缺失来源</option>
          </select>
        </label>
        {#if findSources}<p class="muted">会访问路线中已启用的 JavBus 或 AVBase。遇到姓名或影片身份冲突时列出来供核对。</p>{/if}
        <button class="btn" disabled={!!busy || (scope.kind === 'selection' && !scope.codes.length)} onclick={inspect}>预览补头像</button>
      {:else}
        <p>请先在「设置 → 媒体服务器」启用演员头像托管，填写已有的保存目录和可访问的 URL 前缀。</p>
      {/if}
      {#if busy}
        <LoadingStatus label={total && task ? `${busy} ${done} / ${total}${failed ? ` · 失败 ${failed}` : ''}` : busy} />
        {#if task || scopeRead}<button class="btn" onclick={cancel}>停止头像任务</button>{/if}
      {/if}
      {#if error}<p role="alert">{error}</p>{/if}
      {#if message}<p role="status">{message}</p>{/if}
    </div>
  {/if}
</section>

<style>
  .body { min-width: 0; margin-top: var(--s3); display: grid; gap: var(--s2); }
  .body > button { justify-self: start; }
  .actions { display: flex; align-items: center; flex-wrap: wrap; gap: var(--s2); }
  details { padding-block: var(--s1); overflow-wrap: anywhere; }
  summary { cursor: pointer; }
</style>
