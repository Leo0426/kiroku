<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { api } from '../lib/api'
  import { EDITABLE_FIELDS, type ImportDraft, type ImportValues, type Preview } from '../lib/types'

  let { code, onclose, onsave }: {
    code: string
    onclose: () => void
    onsave: (code: string, preview: Preview) => void
  } = $props()
  const lists = new Set(['actors', 'tags', 'directors'])
  let dialog: HTMLDialogElement
  let draft = $state<ImportDraft>()
  let initial = $state<Record<string, string>>({})
  let fields = $state<Record<string, string>>({})
  let error = $state('')
  let saving = $state(false)
  const changes = $derived(EDITABLE_FIELDS.filter(({ key }) => fields[key] !== initial[key]))
  const canSave = $derived(!saving && draft && changes.length > 0 && !!fields.title?.trim())

  function format(values: ImportValues, key: string) {
    if (key === 'actors') return values.actors.map(a => a.name).join('\n')
    const value = values[key as keyof ImportValues]
    return Array.isArray(value) ? value.join('\n') : String(value ?? '')
  }
  onMount(() => {
    dialog.showModal()
    let disposed = false
    api.importEdit(code).then(async result => {
      if (disposed) return
      draft = result
      initial = Object.fromEntries(EDITABLE_FIELDS.map(({ key }) => [key, format(result.values, key)]))
      fields = { ...initial }
      await tick()
      if (!disposed) dialog.querySelector('input')?.focus()
    }).catch(e => { error = String(e) })
    return () => { disposed = true; dialog.close() }
  })

  function parseField(key: string, value: string) {
    if (lists.has(key)) {
      const names = value.split(/\r?\n/).map(v => v.trim()).filter(Boolean)
      if (key !== 'actors') return names
      const remaining = [...draft!.values.actors]
      return names.map(name => {
        const index = remaining.findIndex(actor => actor.name === name)
        return index < 0 ? { name, gender: 'unknown' } : { ...remaining.splice(index, 1)[0] }
      })
    }
    if (!value.trim()) return null
    if (key !== 'runtime_min') return value.trim()
    const minutes = Number(value)
    if (!Number.isInteger(minutes) || minutes < 0 || minutes > 4294967295) throw '时长必须是非负整数'
    return minutes
  }

  async function save(event: SubmitEvent) {
    event.preventDefault()
    if (!draft || !canSave) return
    saving = true
    error = ''
    try {
      const patch = Object.fromEntries(changes.map(({key}) => [key, parseField(key, fields[key])]))
      const result = await api.importEdit(code, draft.token, patch)
      onsave(code, result.preview)
    } catch (e) {
      error = String(e)
    } finally { saving = false }
  }
</script>

<dialog class="app-dialog" bind:this={dialog} aria-labelledby="import-edit-title"
  oncancel={e => { e.preventDefault(); if (!saving) onclose() }}>
  <form onsubmit={save}>
    <header>
      <h2 id="import-edit-title">编辑导入资料 · {code}</h2>
      <p class="hint">同号文件共用这份资料。改过的字段会锁定，确认整理后才写入媒体库。</p>
    </header>
    {#if draft}
      <div class="fields">
        {#each EDITABLE_FIELDS as { key, label } (key)}
          <label class:wide={key === 'title' || key === 'plot'}>
            <span>{label} {#if lists.has(key)}<small>每行一项</small>{:else if key === 'title'}<small>必填</small>{:else if key === 'runtime_min'}<small>分钟</small>{/if}</span>
            {#if lists.has(key) || key === 'plot'}
              <textarea class="input" aria-label={label} rows={key === 'plot' ? 4 : 3} bind:value={fields[key]} disabled={saving}></textarea>
            {:else}
              <input class="input" aria-label={label} required={key === 'title'} inputmode={key === 'runtime_min' ? 'numeric' : 'text'} bind:value={fields[key]} disabled={saving} />
            {/if}
          </label>
        {/each}
      </div>
    {:else if !error}<p class="hint" role="status">正在读取导入资料…</p>{/if}
    {#if error}<p role="alert">{error}</p>{/if}
    <footer>
      <button class="btn" type="button" disabled={saving} onclick={onclose}>取消</button>
      <button class="btn primary" type="submit" disabled={!canSave}>用于本次整理</button>
    </footer>
  </form>
</dialog>

<style>
  dialog { --dialog-width: 640px; }
  form { display: grid; gap: var(--s4); padding: var(--s5) var(--s5) 0; }
  .fields { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 230px), 1fr)); gap: var(--s3); }
  label { display: grid; gap: var(--s1); font-size: var(--fs-sm); align-self: start; min-width: 0; }
  .wide { grid-column: 1 / -1; }
  .input { min-width: 0; width: 100%; }
  textarea.input { height: auto; resize: vertical; line-height: 1.5; }
  .hint, small { color: var(--text-2); font-size: var(--fs-sm); }
  .hint { margin-top: var(--s2); }
  [role=alert] { color: var(--danger); overflow-wrap: anywhere; }
  footer { position: sticky; bottom: 0; display: flex; justify-content: flex-end; gap: var(--s2); padding: var(--s3) 0; border-top: 1px solid var(--line); background: var(--surface-1); }
</style>
