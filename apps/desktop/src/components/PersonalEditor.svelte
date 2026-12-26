<script lang="ts">
  import { onDestroy } from 'svelte'
  import { api } from '../lib/api'
  import { app } from '../lib/state.svelte'
  import type { Metadata, PersonalRecord } from '../lib/types'
  import Icon from './Icon.svelte'

  let { meta, onsaved, onactive }: {
    meta: Metadata
    onsaved: () => void
    onactive: (open: boolean) => void
  } = $props()
  const empty = (): PersonalRecord => ({ watched: false, rating: null, note: '' })
  const same = (a: PersonalRecord, b: PersonalRecord) => a.watched === b.watched && a.rating === b.rating && a.note === b.note
  let open = $state(false)
  let busy = $state(false)
  let error = $state('')
  let before = $state(empty())
  let draft = $state(empty())
  let disposed = false
  onDestroy(() => { disposed = true; onactive(false) })

  function toggle() {
    if (busy) return
    open = !open
    onactive(open)
    error = ''
    before = { ...(meta.personal ?? empty()) }
    draft = { ...before }
  }
  async function save() {
    if (busy || same(before, draft)) return
    busy = true
    error = ''
    try {
      const preview = await api.revisionPreview(meta.code, { personal: { ...draft } })
      if (disposed) return
      if (!same(before, preview.before.personal ?? empty())) throw '观看记录已变化，请重新打开影片核对'
      const result = await api.revisionSave(preview.token, preview.root, preview.code)
      if (result.error) throw result.error
      app.libraryVersion++
      void app.recovery.refresh()
      if (result.indexError) app.toast('error', '记录已保存，索引更新失败。' + result.indexError)
      else app.toast('ok', '观看记录已保存，可从历史撤销')
      if (!disposed) {
        open = false
        onactive(false)
        onsaved()
      }
    } catch (e) { error = String(e) }
    finally { busy = false }
  }
</script>

<section>
  <button class="btn ghost" aria-expanded={open} disabled={busy} onclick={toggle}>
    <Icon name="check" size={15} />观看记录 · {meta.personal?.watched ? '已看' : '未看'}<Icon name="chevron-down" size={14} />
  </button>
  {#if open}
    <div class="tool-content">
      <div class="tool-fields">
        <label class="switch inline"><input type="checkbox" class="checkbox" disabled={busy} bind:checked={draft.watched} />标记为已看</label>
        <label class="tool-field">个人评分
          <select class="input" aria-label="个人评分" disabled={busy} bind:value={draft.rating}>
            <option value={null}>未评分</option>
            {#each [10,9,8,7,6,5,4,3,2,1] as n}<option value={n}>{n} 分</option>{/each}
          </select>
        </label>
        <label class="tool-field wide">个人备注
          <textarea class="input" aria-label="个人备注" rows="4" maxlength="4096" disabled={busy} bind:value={draft.note}></textarea>
        </label>
      </div>
      <p class="muted">记录存入影片目录的 kiroku.json，共享磁盘的读者和包含该文件的导出包都能看到备注。打开播放器不会自动标为已看。</p>
      {#if error}<p role="alert">{error}</p>{/if}
      <div class="tool-actions">
        <button class="btn" disabled={busy} onclick={toggle}>取消</button>
        <button class="btn primary" disabled={busy || same(before,draft)} onclick={save}>保存观看记录</button>
      </div>
    </div>
  {/if}
</section>
