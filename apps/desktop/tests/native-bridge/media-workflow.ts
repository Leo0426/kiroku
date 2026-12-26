// Exercise production IPC against the runner's isolated on-disk library and loopback fixture.
import { invoke } from '@tauri-apps/api/core'
import { api } from '../../src/lib/api'
import type { BatchEditPreview, ScanItem } from '../../src/lib/types'

function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message)
}
async function commit(p: BatchEditPreview) {
  const result = await api.batchEditApply(p.token, p.root)
  check(!result.cancelled && !result.failed.length && result.results.length === 1, 'Batch save did not commit exactly one item')
  check(!result.results[0].error && !result.results[0].indexError, 'Batch write or reindex failed')
  return result.results[0].journalId
}
async function rollback(journal: string) {
  const result = await api.rollback(journal)
  check(!result.failures.length && !result.indexError, 'Workflow rollback failed')
}
export async function runMediaWorkflow(passed: string[]) {
  const fixture = await invoke<{items: ScanItem[]}>('bridge_network_prepare')
  const item = fixture.items[0]
  const code = item.code!.id
  const draft = await api.importEdit(code)
  const manual = await api.importEdit(code, draft.token, { title: 'Offline sample', tags: ['Sample'] })
  check(manual.preview.title === 'Offline sample' && manual.preview.sources.includes('manual'), 'Manual preview lost its provenance')
  const request = crypto.randomUUID()
  const plans = await api.planBuild([item.id], request)
  check(plans[0]?.title === 'Offline sample' && plans[0]?.selected, 'Manual plan did not use the draft')
  const fresh = await api.importEdit(code)
  await api.importEdit(code, fresh.token, {title:'Corrected sample'})
  check(await api.applyStart([item.id], request).then(() => false, () => true), 'Old plan remained executable')
  check(await api.importEdit(code, draft.token, { title:'Stale' }).then(() => false, () => true), 'Stale draft was accepted')
  check(!(await invoke<{requests:string[]}>('bridge_network_snapshot')).requests.length, 'Offline edit accessed the network')

  const movie = 'SMPL-001'
  const initial = await api.libraryGet(movie)
  check(initial && !initial.watched, 'Missing sample movie')
  const marks = { artwork_phase: { ltx:true, subtitle:false, uncensored:false, cracked:false, leaked:false, definition:null } }
  check(initial.posterVersion, 'Missing baseline poster')
  const metaOnly = await api.revisionPreview(movie, marks, false)
  check(!metaOnly.posterPreview, 'Opting out of poster changes produced a replacement')
  const first = await api.revisionSave(metaOnly.token, metaOnly.root, movie)
  check(!first.error && !first.indexError && (await api.libraryGet(movie))?.posterVersion === initial.posterVersion, 'Metadata-only edit replaced the poster')
  const stamp = await api.revisionPreview(movie, marks, true)
  check(stamp.posterPreview?.[0] === 0xff && stamp.posterPreview[1] === 0xd8, 'Missing JPEG preview for an existing LTX mark')
  check((await api.libraryGet(movie))?.posterVersion === initial.posterVersion, 'Preview wrote the poster')
  const write = await api.revisionSave(stamp.token, stamp.root, movie)
  check(!write.error && !write.indexError, 'Reapplying LTX failed')
  const changed = await api.libraryGet(movie)
  const card = (await api.libraryList({})).items.find(item => item.code === movie)
  check(changed?.posterVersion && changed.posterVersion !== initial.posterVersion && card?.posterVersion === changed.posterVersion, 'Poster version did not refresh in detail and listing')
  await rollback(write.journalId)
  check((await api.libraryGet(movie))?.posterVersion === initial.posterVersion, 'Poster rollback did not invalidate the new image')
  await rollback(first.journalId)
  const record = {watched:true, rating:8, note:'Local sample'}
  const personal = await api.revisionPreview(movie, {personal:record})
  const saved = await api.revisionSave(personal.token, personal.root, movie)
  check(!saved.error && !saved.indexError, 'Personal save failed')
  const watched = await api.libraryList({filters:[{kind:'watched',value:'yes'}]})
  check(watched.total === 1 && watched.items[0].personalRating === 8, 'Personal index not updated')
  const flag = await api.batchEditPreview([movie], {kind:'watched', watched:false})
  check(!JSON.stringify(flag).includes(record.note), 'Note leaked into bulk watch preview')
  const watchLog = await commit(flag)
  check((await api.libraryGet(movie))?.meta.personal?.note === record.note, 'Watch change discarded note')
  await rollback(watchLog)

  const refresh = await api.batchEditPreview([movie, 'SMPL-999'], {kind:'refresh',fields:['title'],replace:true,force:true})
  check(refresh.failures?.length === 1 && refresh.items[0]?.changes.some(c => c.field === 'title'), 'No partial success from mixed refresh')
  check((await api.libraryGet(movie))?.title === initial.title, 'Refresh changed the library before confirmation')
  const updateLog = await commit(refresh)
  const updated = await api.libraryGet(movie)
  check(updated?.title === 'Neutral SMPL-001' && updated.meta.personal?.note === record.note, 'Network refresh lost the record or title')
  await rollback(updateLog)
  await rollback(saved.journalId)

  const media = await api.batchEditPreview([movie], {kind:'mediaInfo',exportNfo:true})
  check(media.items[0]?.mediaInfo?.['sample.mp4']?.video[0].width === 640, 'Missing video stream in native response')
  const mediaLog = await commit(media)
  const measured = await api.libraryGet(movie)
  check(measured?.files[0].mediaInfo?.audio[0].channels === 2, 'Measured channels missing')
  check((await api.libraryList({filters:[{kind:'videoCodec',value:'AVC'}]})).total === 1, 'Video codec filter mismatch')
  await rollback(mediaLog)
  check(!(await api.libraryGet(movie))?.files[0].mediaInfo, 'Measurement rollback left a cached result')
  const report = await api.libraryHealth(undefined, true)
  check(report.issues.some(issue => issue.kind === 'duplicateVideo' && issue.related?.endsWith('sample.mp4')), 'Native health comparison missed equal videos')
  passed.push('media_workflow')
}
