import { DEFAULT_FILE_TPL, PLEX_FILE_TPL, previewTemplate, validateTemplate } from '../template-preview'
import { restoreReview, takeRestore } from './package-restore'
import { mockPackageExport } from './package-export'
import { previewSupplement, applySupplement, undoSupplement, hasSupplement } from './supplement'
import { checkImportName, projectImportRules } from '../import-rules'
import { normalizeAi, selectedAiProvider, validateAi, validateAiProvider } from '../ai'
import { assetUrl } from '../asset-url'
import { baseName } from '../format'
import { csvLabels, standardColumns } from '../csv-columns'
import { csvCell } from '../library-browser'
// 浏览器预览用的后端模拟:实现与 Tauri 相同的 Api 接口,并通过同一条事件总线发事件。
// 目的是不启动桌面壳也能走通完整闭环(扫描 → 刮削 → 计划 → 执行 → 浏览 → 回滚)。

import {projectNames,validateNames,mergeTags,EMPTY_RULES,NAME_FIELDS} from '../names'
// 与核心共用同一份内置标签译名
import tagPreset from '../../../../../crates/kiroku-core/assets/tag_preset.json'
import type { Api } from '../api'
import { FIELDS, EDITABLE_FIELDS, SOURCE_SUPPORT, isVideoPath, type FacetKind, type ContentType, type Metadata, type RevisionPreview } from '../types'
import { emitMock, listen } from '../events'
import type {
  ApplyEvent,
  Facets,
  FileInfo,
  JournalSummary,
  MovieCard,
  MovieDetail,
  Page,
  PendingList, PendingSummary,
  PlanItem,
  Query,
  ScanItem,
  LogLevel,
  ScrapeStatus,
  SkippedFile,
  SkipReason,
  Settings,
} from '../types'
import { genMovie, posterSvg, type MockMovie, type MockVideo } from './data'
import { versionPoster } from './version-poster'

const KEY = 'kiroku-mock-settings-v2'

const DEFAULTS: Settings = {
  name_rules: structuredClone(EMPTY_RULES),
  sources: [
    { id: 'javdb', enabled: true, base: 'https://javdb.com' },
    { id: 'javbus', enabled: true, base: 'https://www.javbus.com' },
    { id: 'jav321', enabled: true, base: 'https://www.jav321.com' },
    { id: 'dmm', enabled: false, base: 'https://www.dmm.co.jp', api_base: 'https://api.video.dmm.co.jp/graphql' },
    { id: 'mgstage', enabled: false, base: 'https://www.mgstage.com' },
    { id: 'fc2', enabled: false, base: 'https://adult.contents.fc2.com' },
    { id: 'fc2ppvdb', enabled: false, base: 'https://fc2ppvdb.com' },
    { id: 'avsox', enabled: false, base: 'https://avsox.click' },
    { id: 'javlibrary', enabled: false, base: 'https://www.javlibrary.com' },
    { id: 'xcity', enabled: false, base: 'https://xcity.jp' },
    { id: 'avbase', enabled: false, base: 'https://www.avbase.net' },
  ],
  routes: {
    censored: ['javdb', 'javbus', 'jav321'],
    amateur: ['javdb', 'javbus', 'jav321'],
    uncensored: ['javdb', 'javbus'],
    fc2: ['javdb'],
    chinese: ['javdb'],
    western: ['javdb'],
    hentai: ['javdb'],
  },
  field_priority: { title: ['jav321'], original_title: ['jav321'], plot: ['jav321'], runtime_min: ['jav321'] },
  field_blacklist: {},
  min_interval_secs: 5,
  proxy: null,
  dir_template: '{actor}/{code}',
  nfo_language: 'current',
  file_template: DEFAULT_FILE_TPL,
  download_extrafanart: false,
  retention: {historyDays:90,logDays:90},
  organize_mode: 'move',
  cleanup_source: true,
  actor_hosting: {enabled:false,directory:'',base_url:''},
  plex: { enabled: false, url: 'http://127.0.0.1:32400', token: '', naming: false },
  media_server: { enabled: false, kind: 'jellyfin', url: 'http://127.0.0.1:8096', api_key: '', local_prefix: '', server_prefix: '' },
  log: { console: true, app: true, file: false, verbose: false },
  scan: { extra_pattern: '(?i)sample|trailer|preview|预告|預告|样片|樣本|样本', blacklist: [], min_video_mb: 100 },
  badges: {
    enabled: false, scale: 0.08, poster: true, fanart: false, external_subtitle: true,
    corners: { subtitle: 'top_left', uncensored: 'top_left', cracked: 'top_left', ltx: 'top_left', leaked: 'top_left', definition: 'top_left' },
  },
  ai: normalizeAi(),
  library_root: null,
  source_dirs: [],
  notify_on_finish: true,
  solver: { url: '', timeout_secs: 60 },
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))
const clone = <T,>(v: T): T => structuredClone(v)

const publicUrl=(value:string)=>{try{const url=new URL(value);url.username='';url.password='';return url.toString()}catch{return value}}
const identity=async(base:string,cookie:string|undefined,proxy:string|null,apiBase='')=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(JSON.stringify(apiBase?[base,cookie??'',proxy,apiBase]:[base,cookie??'',proxy]))))).map(v=>v.toString(16).padStart(2,'0')).join('')
const effectiveApi=(cfg:Settings['sources'][number])=>cfg.id==='dmm'?(cfg.api_base?.trim()||'https://api.video.dmm.co.jp/graphql'):(cfg.api_base?.trim()||'')
// Mirror Source::supports for factory-built sources; route membership alone is insufficient.
const sourceSupports=(id:string,code:string,contentType:string)=>{
  if(id==='javdb')return true
  if(id==='javbus')return contentType!=='fc2'
  if(id==='jav321')return contentType!=='fc2'&&!/^\d{6}[-_]\d{2,4}$/.test(code)
  if(!SOURCE_SUPPORT[id]?.includes(contentType as ContentType))return false
  return id!=='dmm'||/^[a-z]+[-_]?\d+$/i.test(code)
}
const sourceRoute=(code:string,contentType:string)=>(settings.routes[contentType]??[]).filter(id=>settings.sources.some(s=>s.id===id&&s.enabled)&&sourceSupports(id,code,contentType))
const sourceSnapshot=async(code:string,contentType:string,cfg:Settings['sources'][number],proxy:string|null,fields:Partial<Metadata>)=>({code,content_type:contentType,base:publicUrl(cfg.base),cache_identity:await identity(cfg.base,cfg.cookie,proxy,effectiveApi(cfg)),fetched_at:Math.floor(Date.now()/1000),fields:{...clone(fields),source_url:`${publicUrl(cfg.base).replace(/\/$/,'')}/movie/${code}`}})

// ---- 状态 -----------------------------------------------------------------------------------

let settings: Settings = (() => {
  try {
    const raw = localStorage.getItem(KEY)
    if (!raw) return clone(DEFAULTS)
    const saved = JSON.parse(raw) as Partial<Settings>
    if (saved.file_template === '{code}[-CD{cd?}][-{mosaic?|cracked=U,leaked=LEAK,censored=,uncensored=}{sub?}]') saved.file_template = DEFAULT_FILE_TPL
    // 与 Rust 端 serde(default) 一致:旧设置缺的角标字段补默认值
    const badges = { ...clone(DEFAULTS.badges), ...saved.badges }
    badges.corners = { ...DEFAULTS.badges.corners, ...saved.badges?.corners }
    const sources = saved.sources ? clone(saved.sources) : clone(DEFAULTS.sources)
    for (const source of DEFAULTS.sources) if (!sources.some(s => s.id === source.id)) sources.push(clone(source))
    return { ...clone(DEFAULTS), ...saved, sources, badges, ai: normalizeAi(saved.ai), name_rules: {...clone(DEFAULTS.name_rules),...saved.name_rules}, media_server: { ...clone(DEFAULTS.media_server), ...saved.media_server }, scan: { ...clone(DEFAULTS.scan), ...saved.scan }, log: { ...clone(DEFAULTS.log), ...saved.log } }
  } catch {
    return clone(DEFAULTS)
  }
})()

// 假装已有一个 600 部的媒体库;ABQ-100 固定存在,用来演示「目标已存在」冲突
const movies: MockMovie[] = (() => {
  const list = Array.from({ length: 600 }, (_, i) => genMovie(i))
  list[0] = { ...list[0], code: 'ABQ-100', missingPoster: true, title: '既存の作品', actors: ['演员壬'] }
  return list.filter((m, i, a) => a.findIndex((x) => x.code === m.code) === i)
})()

interface HistoryRec extends JournalSummary { operations?: string[]; supplemented?: string[]; restoredAssets?: {key:string; before?:string; after:string}[]; appended?:AppendedVideos[]; added: string[]; revision?: { root: string; code: string; before: Metadata; after: Metadata; movie: MockMovie; imageBefore?:string; imageAfter?:string }; repaired?: { code: string; poster: boolean; fanart: boolean } }
const historyReads=new Map<string,{cancelled:boolean}>();const stoppedHistory=new Set<string>();let historyGeneration=0;
function stopHistory(id:string){if(!id||id.length>100)return false;const active=historyReads.get(id);if(active){active.cancelled=true;return true}stoppedHistory.add(id);if(stoppedHistory.size>128)stoppedHistory.delete(stoppedHistory.values().next().value!);return false;}
function invalidateHistory(nextRoot:Settings['library_root']){historyGeneration++;for(const r of historyReads.values())r.cancelled=true;historiesByRoot.set(settings.library_root,history.splice(0));history.push(...(historiesByRoot.get(nextRoot)??[]));}
const historiesByRoot=new Map<Settings['library_root'],HistoryRec[]>();
const history: HistoryRec[] = []
const edited = new Map<string, Metadata>()
const originalDirs = new Map<string, string>()
let catalogPending: import('../types').CatalogPreview | null = null
let catalogSettings=''
const foundMetadata=new Map<string,Metadata>()
const importCacheKey='kiroku-mock-import-cache-v1'
let importSnapshots:Record<string,Awaited<ReturnType<typeof sourceSnapshot>>>=(()=>{try{const value=JSON.parse(localStorage.getItem(importCacheKey)??'{}');return value&&typeof value==='object'&&!Array.isArray(value)?value:{}}catch{return {}}})()
const snapshotKey=(code:string,type:string,site:string)=>JSON.stringify([code,type,site])
const saveImportSnapshots=()=>{try{localStorage.setItem(importCacheKey,JSON.stringify(importSnapshots))}catch{/* disposable mock cache */}}

let revision: RevisionPreview | null = null
let revisionSettings: Settings | null = null
const restoredAssets = new Map<string,string>()
const artworkImages=new Map<string,string>()
const artworkOriginals=new Map<string,number[]>()
let openedArtwork: {token:string;root:string;code:string;before:Metadata;settings:Settings;image:number[]}|null=null
let croppedArtwork:{token:string;image:string;original?:number[]}|null=null
function canvasBytes(canvas:HTMLCanvasElement){return Array.from(atob(canvas.toDataURL('image/png').split(',')[1]),c=>c.charCodeAt(0))}
function bytesUrl(bytes:number[],type='image/png'){let binary='';for(const byte of bytes)binary+=String.fromCharCode(byte);return `data:${type};base64,${btoa(binary)}`}


let nextJob = 1
let job: { id: number; cancelled: boolean } | null = null

function begin(requestId?:string): number {
  if (job) throw '已有任务在运行'
  job = { id: nextJob++, cancelled: false }
  if(requestId!==undefined)emitMock('job:started',{jobId:job.id,requestId})
  return job.id
}
const end = () => {
  job = null
}

async function openMedia(kind:'play'|'reveal',code:string,part?:number,requestId?:string){
 const id=begin(requestId);try {
  if(job?.cancelled)throw '媒体校验已取消';
  const detail=await mockApi.libraryGet(code);if(!detail)throw '影片不在媒体库中';
  const total=detail.meta.placements?.some(p=>p.mode==='symlink')?1048576:0;
  emitMock('media:progress',{jobId:id,root:settings.library_root??'',code,kind,doneBytes:0,totalBytes:total});
  for(let step=1;step<=4;step++){await sleep(75);if(job?.cancelled)throw '媒体校验已取消';emitMock('media:progress',{jobId:id,root:settings.library_root??'',code,kind,doneBytes:Math.round(total*step/4),totalBytes:total});}
  console.info('[mock]',kind,code,part);
 }finally{end()}
}

// ---- 扫描素材 -------------------------------------------------------------------------------

const info = (number: string | null, over: Partial<FileInfo> = {}): FileInfo => ({
  number,
  content_type: 'censored',
  prefix: number?.split('-')[0] ?? '',
  cd: null,
  has_subtitle: false,
  mosaic: 'censored',
  definition: null,
  matched: number !== null,
  ...over,
})

const GB = 1024 ** 3
type ScanFixture = { name: string; size: number; number: string | null; over?: Partial<FileInfo> }
const SCAN_FILES: ScanFixture[] = [
  { name: 'SMPL-421.mp4', size: 2.1 * GB, number: 'SMPL-421' },
  { name: 'SMPL-421 (1).mp4', size: 1.9 * GB, number: 'SMPL-421' }, // 与上一个同码 → 批内重名
  { name: 'MOVX-679-C.mp4', size: 3.4 * GB, number: 'MOVX-679', over: { has_subtitle: true } },
  { name: 'QRS-912-CD1.mp4', size: 2.2 * GB, number: 'QRS-912', over: { cd: 1 } },
  { name: 'QRS-912-CD2.mp4', size: 2.0 * GB, number: 'QRS-912', over: { cd: 2 } },
  { name: 'FC2-PPV-3012345.mp4', size: 1.4 * GB, number: 'FC2-3012345', over: { content_type: 'fc2', mosaic: null } },
  { name: 'HEYZO-2744.mkv', size: 1.1 * GB, number: 'HEYZO-2744', over: { content_type: 'uncensored', mosaic: 'uncensored' } },
  { name: '259JKL-1503.mp4', size: 1.6 * GB, number: '259JKL-1503', over: { content_type: 'amateur', mosaic: null } },
  { name: 'PQRST-808-4K.mp4', size: 6.8 * GB, number: 'PQRST-808', over: { definition: '4K' } },
  { name: 'PRVW-455.mp4', size: 2.5 * GB, number: 'PRVW-455' }, // 站点没有 → 未找到
  { name: 'WXYZ-377.mp4', size: 2.7 * GB, number: 'WXYZ-377' }, // 请求被拦 → 失败
  { name: 'ABQ-100.mp4', size: 2.3 * GB, number: 'ABQ-100' }, // 库里已有 → 目标已存在
  { name: 'random video.mp4', size: 0.8 * GB, number: null },
  { name: 'IMG_2231.mov', size: 0.3 * GB, number: null },
  // 默认规则下跳过(样片/预告片),不进入待整理列表
  { name: 'SMPL-421-trailer.mp4', size: 0.04 * GB, number: 'SMPL-421' },
  { name: 'MOVX-679 sample.mp4', size: 0.02 * GB, number: 'MOVX-679' },
]

/** Rust regex 的 `(?i)` 前缀在 JS 里换成 i 旗标;mock 只支持这一种内联旗标 */
function toRegExp(p: string): RegExp | null {
  if (!p.trim()) return null
  const ci = p.startsWith('(?i)')
  try {
    return new RegExp(ci ? p.slice(4) : p, ci ? 'i' : '')
  } catch {
    return null
  }
}

/** 与 kiroku-core video_filter 一致:黑名单 > 样片/预告 > 体积 */
function skipReason(name: string, size: number): SkipReason | null {
  const { extra_pattern, blacklist, min_video_mb } = settings.scan
  if (blacklist.some((p) => toRegExp(p)?.test(name))) return 'blacklisted'
  if (toRegExp(extra_pattern)?.test(name)) return 'extra'
  if (min_video_mb > 0 && size < min_video_mb * 1024 * 1024) return 'tooSmall'
  return null
}

// Outside the fixtures, simulate a regular-sized video with a common code or let
// the user assign one. The browser preview never reads the selected media.
function videoFixture(name: string): ScanFixture {
  const sample = SCAN_FILES.find(file => file.name === name)
  if (sample) return sample
  const stem = name.replace(/\.[^.]+$/, '').toUpperCase()
  const fc2 = /(?:^|[^A-Z\d])FC2[-_ ]*(?:PPV[-_ ]*)?(\d{5,})(?!\d)/.exec(stem)
  const code = /(?:^|[^A-Z\d])([A-Z]{2,6})[-_]?(\d{2,5})(?!\d)/.exec(stem)
  const number = fc2 ? 'FC2-' + fc2[1] : code ? code[1] + '-' + code[2] : null
  const over: Partial<FileInfo> = fc2 ? { content_type: 'fc2', mosaic: null } : {}
  if (/-LTX(?![A-Z0-9])/.test(stem)) over.mosaic = 'ltx'
  else if (/-U(C|MR)?(?![A-Z0-9])/.test(stem)) over.mosaic = 'cracked'
  else if (/-LEAKC?(?![A-Z0-9])/.test(stem)) over.mosaic = 'leaked'
  over.has_subtitle = /-(U?C|CH|LEAKC)(?![A-Z0-9])/.test(stem)
  const part = /[-_ .]CD(\d{1,2})/.exec(stem) ?? /[-_]([1-9AB])(?:-(?:UC|CH|C|U|LTX|[48]K|2160P|1440P|1080P|720P|480P))*$/.exec(stem)
  if (part) over.cd = part[1] === 'A' ? 1 : part[1] === 'B' ? 2 : Number(part[1])
  const definition = /\b([48]K|2160P|1440P|1080P|720P|480P)\b/.exec(stem)?.[1]
  if (definition) over.definition = definition === '2160P' ? '4K' : definition.replace('P', 'p')
  return { name, size: GB, number, over }
}

function versionLabel(mosaic: FileInfo['mosaic'], subtitle: boolean, definition: string | null) {
  const version = mosaic === 'ltx' ? 'LTX' : mosaic === 'cracked' ? '破解' : mosaic === 'leaked' ? '流出' : ''
  return [definition, subtitle ? '中字' : '', version].filter(Boolean).join(' ')
}

const scanPathKey = (path: string) => path.replaceAll('\\', '/').replace(/\/+$/, '')

/** 按当前设置拆分:正片(id 为其在列表中的序号)与跳过的文件 */
function splitScan(roots: string[]): { kept: ScanItem[]; skipped: SkippedFile[] } {
  const kept: ScanItem[] = []
  const skipped: SkippedFile[] = []
  const seen = new Set<string>()
  function add(path: string, f: ScanFixture) {
    const key = scanPathKey(path)
    if (seen.has(key)) return
    seen.add(key)
    const size = Math.round(f.size)
    const reason = skipReason(f.name, size)
    if (reason) {
      skipped.push({ path, size, reason })
      return
    }
    const fi = info(f.number, f.over)
    kept.push({
      id: kept.length,
      path,
      size,
      info: fi,
      code: f.number
        ? { kind: f.number.startsWith('FC2') ? 'Fc2' : 'Standard', id: f.number, content_type: fi.content_type, part: fi.cd, subtitled: fi.has_subtitle, mosaic: fi.mosaic, definition: fi.definition }
        : null,
    })
  }
  for (const root of roots) {
    if (isVideoPath(root)) {
      add(root, videoFixture(baseName(root)))
    } else {
      const prefix = root.replace(/[\\/]+$/, '') + (root.includes('\\') ? '\\' : '/')
      for (const file of SCAN_FILES) add(prefix + file.name, file)
    }
  }
  return { kept, skipped }
}

/** 与后端一致:有真实详情页样本的来源才支持按地址刮削 */
const URL_SOURCES = ['javdb', 'javbus', 'jav321', 'fc2', 'xcity', 'javlibrary', 'avbase']
const hostOf = (u: string) => { try { const x = new URL(u); return /^https?:$/.test(x.protocol) ? x.hostname.replace(/^www\./, '').toLowerCase() : null } catch { return null } }
function urlSource(url: string, route: string[]): string {
  const host = hostOf(url)
  if (!host) throw '请输入 http(s) 开头的详情页地址'
  const cfg = settings.sources.find((c) => hostOf(c.base) === host)
  if (!cfg) throw `${host} 不是已配置的数据源域名`
  if (!cfg.enabled) throw `数据源 ${cfg.id} 未启用`
  if (!route.includes(cfg.id)) throw `数据源 ${cfg.id} 不在该类型影片的路线中,请先在设置里加入路线`
  if (!URL_SOURCES.includes(cfg.id)) throw `数据源 ${cfg.id} 不支持按详情页地址刮削`
  return cfg.id
}
/** 按地址刮削时本次视为命中;页面不含番号时附带提示 */
const pinnedUrl = new Map<string, string>()

function movieDir(m: MockMovie) {
  return originalDirs.get(m.code) ?? `${settings.library_root ?? '/Library'}/${m.actors[0]}/${m.code}`
}
// Generated samples have stable names. Imported and appended files retain their actual
// preview targets, even when an edition has the same part number as an existing file.
function movieVideos(m: MockMovie): MockVideo[] {
  if (m.videos) return m.videos
  const versions = m.parts === 2 && m.hue % 2 === 0
  return Array.from({length:m.parts}, (_,index) => {
    const part = m.parts > 1 && !versions ? index + 1 : null
    const suffix = part ? `-CD${part}` : index ? '-LTX' : ''
    return {name:`${m.code}${suffix}.mp4`, part, size:Math.round((1.6+index*0.4)*GB), badges:versions && index ? ['ltx'] : []}
  })
}
function placedVideo(target: string, phase: FileInfo, size: number): MockVideo {
  const badges: string[] = []
  if (phase.has_subtitle) badges.push('subtitle')
  if (phase.mosaic && phase.mosaic !== 'censored') badges.push(phase.mosaic)
  if (phase.definition) badges.push(phase.definition.toLowerCase())
  return {name:baseName(target), part:phase.cd, size, badges}
}

type AppendedVideos = { code:string; before:MockVideo[]; after:MockVideo[] }
function addVideos(movie: MockMovie, videos: MockVideo[], changes: AppendedVideos[]) {
  if (!videos.length) return
  const before = movieVideos(movie)
  const after = [...before, ...videos]
  const previous = changes.find(c=>c.code===movie.code)
  if (previous) previous.after = after
  else changes.push({code:movie.code,before,after})
  movie.videos = after
  movie.parts = after.length
}

/** 与后端 facets_of 对应;样例角标按色相确定性分配 */
function facetValues(m: MockMovie): Record<FacetKind, string[]> {
  const streams = Object.values(edited.get(m.code)?.media_info ?? {})
  const personal = edited.get(m.code)?.personal
  const badges = [m.hue % 3 === 0 ? 'subtitle' : '', m.contentType === 'uncensored' ? 'uncensored' : '', m.hue % 5 === 0 ? '4k' : ''].filter(Boolean)
  const files = movieVideos(m)
  for (const file of files) for (const key of file.badges) if (!badges.includes(key)) badges.push(key)
  const phase = edited.get(m.code)?.artwork_phase
  if (phase) {
    for (const key of ['subtitle','uncensored','cracked','ltx','leaked'] as const) {
      if (phase[key] && !badges.includes(key)) badges.push(key)
    }
    if (phase.definition && !badges.includes(phase.definition.toLowerCase())) badges.push(phase.definition.toLowerCase())
  }
  return {
    resolution: [...new Set(streams.flatMap(s => s.video.map(v => `${v.width}×${v.height}`)))],
    videoCodec: [...new Set(streams.flatMap(s => s.video.map(v => v.codec)))],
    audioCodec: [...new Set(streams.flatMap(s => s.audio.map(a => a.codec)))],
    subtitleTrack: [...new Set(streams.flatMap(s => s.subtitles.map(t => t.language ?? 'und')))],
    multiVersion: new Set(files.map(file=>file.part)).size < files.length ? ['yes'] : [],
    watched: [personal?.watched ? 'yes' : 'no'], personalRating: personal?.rating ? [String(personal.rating)] : [], tag: [...new Set(m.tags)], actor: [...new Set(m.actors)], studio: m.studio ? [m.studio] : [], series: m.series ? [m.series] : [], badge: badges, favorite: m.favorite ? ['yes'] : [] }
}

const OUTCOME: Record<string, ScrapeStatus> = {
  'PRVW-455': { kind: 'notFound' },
  'WXYZ-377': { kind: 'failed', message: 'javdb: blocked by anti-bot (status 403)' },
}

let scan: ScanItem[] = []
let scanRoots: string[] = []

function hasLocalCompanions(item: ScanItem): boolean {
  if (item.path.includes('/companion-import/')) return true
  return item.path.includes('/companion-mixed/') &&
    item.code?.id === scan.find(entry => entry.code && entry.path.includes('/companion-mixed/'))?.code?.id
}

function localCompanionResults(): import('../types').LocalImportEntry[] {
  const entries: import('../types').LocalImportEntry[] = []
  const seen = new Set<string>()
  for (const item of scan) {
    const code = item.code
    if (!code || seen.has(code.id) || !hasLocalCompanions(item)) continue
    seen.add(code.id)
    const movie = newMovie(code.id, code.content_type, 1)
    movie.title = `本地示例 ${code.id}`
    const meta = movieMetadata(movie)
    meta.provenance = { title: 'local_nfo' }
    found.set(code.id, movie)
    foundMetadata.set(code.id, meta)
    entries.push({
      code: code.id, reusable: true,
      preview: {
        title: movie.title, originalTitle: null, cover: null, coverIsLandscape: false,
        releaseDate: null, runtimeMin: null, studio: null, actors: [], score: null,
        sources: ['local_nfo'], localAssets: '本地配套：NFO、海报、背景图', localCover: true,
      },
    })
  }
  return entries
}

const found = new Map<string, MockMovie>()
let draftId = 0
let importDraft: { token: number; meta: Metadata } | undefined

function previewDraft(meta: Metadata): import('../types').Preview {
  const local = scan.some(item => item.code?.id === meta.code && hasLocalCompanions(item))
  const movie = found.get(meta.code)
  return {
    title: meta.title, originalTitle: meta.original_title, actors: meta.actors.slice(0, 4).map(a => a.name),
    studio: meta.studio, releaseDate: meta.release_date, runtimeMin: meta.runtime_min, score: meta.scores[0]?.score ?? null,
    cover: movie && !local && !movie.missingPoster ? posterSvg(meta.code, movie.hue) : null, coverIsLandscape: false,
    sources: [...new Set(Object.values(meta.provenance ?? {}))], localCover: local,
    localAssets: local ? '本地配套：NFO、海报、背景图' : undefined,
  }
}
function applyDraft(movie: MockMovie, meta: Metadata) {
  Object.assign(movie, { title: meta.title ?? '', plot: meta.plot ?? '', runtime: meta.runtime_min ?? 0,
    originalTitle: meta.original_title ?? '', releaseDate: meta.release_date ?? '', actors: meta.actors.map(a => a.name),
    studio: meta.studio ?? '', publisher: meta.publisher ?? '', series: meta.series, tags: meta.tags })
}
const sourceText=new Map<string,import('../types').TextVersions>()
let plannedMode: Settings['organize_mode'] = 'move'
let planToken: string | undefined
let plans: (PlanItem & { _movie?: MockMovie })[] = []

// ---- Api 实现 -------------------------------------------------------------------------------

async function imageVersion(bytes: string | null): Promise<string | null> {
  if (!bytes) return null
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(bytes))
  return [...new Uint8Array(digest)].map(byte => byte.toString(16).padStart(2, '0')).join('')
}
const toCard = async (m: MockMovie): Promise<MovieCard> => {
  const poster = artworkImages.get(m.code) ?? (m.missingPoster ? null : posterSvg(m.code, m.hue))
  return ({
  code: m.code,
  title: m.title,
  year: m.year,
  actors: m.actors,
  poster,
  posterVersion: await imageVersion(poster),
  contentType: m.contentType,
  score: m.score,
  addedAt: m.addedAt,
  parts: m.parts,
  favorite: !!m.favorite,
  watched: !!edited.get(m.code)?.personal?.watched,
  personalRating: edited.get(m.code)?.personal?.rating ?? null,
})
}

function newMovie(code: string, contentType: string, parts: number): MockMovie {
  const seed = [...code].reduce((a, c) => a * 31 + c.charCodeAt(0), 7)
  const m = genMovie(seed % 100000)
  return { ...m, code, contentType, parts, year: 2025, releaseDate: '2025-03-14', addedAt: Math.floor(Date.now() / 1000) }
}

let maintenanceToken='';let maintenanceSettings='';let maintenanceCleaned=false;
let pendingAppend: import('../types').AppendPreview|null=null;let appendSettings='';
function movieMetadata(m:MockMovie):Metadata {return {code:m.code,title:m.title,original_title:m.originalTitle,plot:m.plot,release_date:m.releaseDate,runtime_min:m.runtime,studio:m.studio,publisher:m.publisher,series:m.series,actors:m.actors.map(name=>({name,gender:'female'})),tags:[...m.tags],directors:[],scores:[{site:'javdb',score:m.score}],source_urls:{javdb:'https://javdb.com/'},provenance:{title:'javdb',actors:'javbus'},locked_fields:[],favorite:!!m.favorite}}
function invalidateText(meta:Metadata,field:string){
 if(field!=='title'&&field!=='plot')return
 meta.text_versions??={original:{},localized:{}};meta.text_versions.original[field]=null
 for(const version of Object.values(meta.text_versions.localized))version[field]=null
 if(field==='title')meta.original_title=null
}
function recoverText(meta:Metadata){
 meta.text_versions??={original:{},localized:{}}
 for(const field of ['title','plot'] as const){if(meta.text_versions.original[field]!=null)continue
  if(field==='title'&&meta.original_title!=null){meta.text_versions.original.title=meta.original_title;continue}
  const source=meta.provenance?.[field],snapshot=source&&meta.raw_sources?.[source]
  if(snapshot&&snapshot.code===meta.code)meta.text_versions.original[field]=(field==='title'?snapshot.fields.original_title??snapshot.fields.title:snapshot.fields.plot)??null
 }
}
function projectText(input:Metadata){
 const meta=clone(input),warnings:string[]=[];recoverText(meta)
 if(!meta.original_title)meta.original_title=meta.text_versions!.original.title??null
 for(const field of ['title','plot'] as const){if(meta.locked_fields?.includes(field)||!meta.nfo_language||meta.nfo_language==='current')continue
  const version=meta.nfo_language==='original'?meta.text_versions!.original:Object.entries(meta.text_versions!.localized).find(([tag])=>tag.toLowerCase()==='zh-hans')?.[1]
  if(version?.[field]!=null)meta[field]=version[field]??null
  else warnings.push(`${meta.nfo_language==='original'?'原文':'简体中文'}${field==='title'?'标题':'简介'}未保存，回退当前值`)
 }return {meta,warnings}
}
let languageBatch:import('../types').LanguageBatchPreview|null=null,languageSettings:Settings|null=null
let editBatch:import('../types').LanguageBatchPreview|null=null,editSettings:Settings|null=null
let avatarBatch: { token:string; root:string; settings:Settings; items:RevisionPreview[] } | null = null

const hasValue = (v: unknown) => v != null && (Array.isArray(v) ? v.length > 0 : typeof v === 'string' ? v.trim().length > 0 : true)
async function refreshFields(code: string, detail: import('../types').MovieDetail, after: Metadata, update: Extract<import('../types').BatchEdit, {kind:'refresh'}>) {
  const contentType = (detail.contentType ?? 'censored') as keyof Settings['routes']
  const route = sourceRoute(code, contentType)
  const nonempty = hasValue
  if (update.fields.some(f=>!EDITABLE_FIELDS.some(e=>e.key===f))) throw '不可更新字段'
  if (!route.length) throw '该内容类型没有可用的数据源'
  const movie=movies.find(m=>m.code===code)!
  // Deterministic fixture source values, independent from manual library edits.
  const {raw_sources: _previousSnapshots, personal: _personal, media_info: _media, ...baseFields}=clone(detail.meta)
  const raw={...baseFields, title:`${code} 原站标题`, plot:`${code} 原站简介`, studio:movie.studio}
  const snapshots={...after.raw_sources}
  for (const cfg of settings.sources.filter(s=>route.includes(s.id))) {
    if (update.force || !snapshots[cfg.id] || snapshots[cfg.id].cache_identity!==await identity(cfg.base,cfg.cookie,settings.proxy,effectiveApi(cfg))) snapshots[cfg.id]=await sourceSnapshot(code,contentType,cfg,settings.proxy,raw)
  }
  after.raw_sources=snapshots
  const adopted:string[]=[]
  for (const field of update.fields) {
    const chain=[...new Set([...(settings.field_priority[field]??[]).filter(s=>route.includes(s)),...route])].filter(s=>!settings.field_blacklist[field]?.includes(s))
    const site=chain.find(s=>nonempty(snapshots[s]?.fields[field as keyof Metadata]))
    if (!site) continue
    const value=snapshots[site].fields[field as keyof Metadata], old=after[field as keyof Metadata]
    if (after.locked_fields?.includes(field) || !nonempty(value) || (!update.replace && nonempty(old))) continue
    adopted.push(field)
    if(after.name_projection)delete after.name_projection[field]
    Object.assign(after,{[field]:clone(value)});invalidateText(after,field); after.provenance={...after.provenance,[field]:site};recoverText(after)
    if(snapshots[site].fields.source_url)after.source_urls={...after.source_urls,[site]:publicUrl(snapshots[site].fields.source_url!)}
    else delete after.source_urls[site]
  }
  Object.assign(after,projectNames(after,settings.name_rules,adopted).metadata)
}

async function applyRevisionBatch(jobId:number, root:string, items:RevisionPreview[], captured:Settings) {
  const results:import('../types').RevisionResult[]=[],failed:string[]=[],skipped:string[]=[]
  for(const preview of items){
    await sleep(40)
    if(job?.cancelled)break
    if(!preview.changes.length && JSON.stringify(preview.before)===JSON.stringify(preview.after)){skipped.push(preview.code);continue}
    try{
      const detail=await mockApi.libraryGet(preview.code)
      if(!detail||detail.dir!==preview.dir||JSON.stringify(detail.meta)!==JSON.stringify(preview.before))throw '预览后磁盘内容已变化'
      if(JSON.stringify(captured)!==JSON.stringify(settings))throw '设置已变化，请重新预览'
      const movie=movies.find(m=>m.code===preview.code)!,journalId=`batch-${Date.now()}-${jobId}-${results.length}`
      history.unshift({id:journalId,ts:Date.now(),status:'applied',itemCount:1,opCount:2,codes:[preview.code],trashed:0,pendingOperations:0,error:null,added:[],revision:{root,code:preview.code,before:clone(preview.before),after:clone(preview.after),movie:clone(movie)}})
      originalDirs.set(preview.code,detail.dir)
      edited.set(preview.code,clone(preview.after))
      applyDraft(movie, preview.after)
      if (preview.changes.some(c => c.field === 'streamdetails')) movie.hasStreamDetails = true
      movie.favorite = !!preview.after.favorite
      results.push({jobId,root,code:preview.code,journalId,error:null,indexError:null})
      emitMock('library:changed',{jobId})
    }catch(e){failed.push(`${preview.code}：${e}`)}
    emitMock('batch:edit',{jobId,completed:results.length,failed:failed.length})
  }
  return {jobId,results,failed,skipped,cancelled:job?.cancelled??false}
}

function mockAvatarCandidates(meta:Metadata,contentType:ContentType) {
  const route=sourceRoute(meta.code,contentType)
  return route.filter(site=>site==='javbus'||site==='avbase').flatMap(site=>{
    const snapshot=meta.raw_sources?.[site]
    return snapshot?.code===meta.code ? [snapshot.fields.actors??[]] : []
  })
}

const pendingCache = new Map<string, { key: string; at: number; value: PendingList | PendingSummary }>()
let pendingRequest: { requestId: string; id: number } | null = null
void listen('library:changed', () => pendingCache.clear())
async function readPending(preview: boolean, requestId: string = crypto.randomUUID(), force = false): Promise<PendingList | PendingSummary> {
  // With no sources there is no disk work or job to schedule.
  if (!settings.source_dirs.length) {
    const summary: PendingSummary = { dirs: [], total: 0, skippedTotal: 0, visited: 0, errors: [], errorsTotal: 0,
      cancelled: false, truncated: false, complete: true, checkedAt: Date.now(), cached: false }
    return preview ? { ...summary, items: [], codes: 0, unrecognized: 0 } : summary
  }
  const key = JSON.stringify([settings.source_dirs, settings.library_root, settings.scan])
  const kind = preview ? 'preview' : 'summary'
  const cached = pendingCache.get(kind)
  if (!force && cached?.key === key && Date.now() - cached.at < 30_000) return { ...clone(cached.value), cached: true }
  const id = begin()
  pendingRequest = { requestId, id }
  try {
    await sleep(20)
    const dirs = [...settings.source_dirs]
    const { kept, skipped } = splitScan(dirs)
    const cancelled = !!job?.cancelled
    const summary: PendingSummary = { dirs, total: cancelled ? 0 : kept.length, skippedTotal: skipped.length,
      visited: cancelled ? 0 : kept.length + skipped.length, errors: [], errorsTotal: 0, cancelled, truncated: false,
      complete: !cancelled, checkedAt: Date.now(), cached: false }
    const items = cancelled ? [] : kept.slice(0, 2000)
    const value = preview ? { ...summary, items, codes: new Set(items.filter(i => i.code).map(i => i.code!.id)).size,
      unrecognized: items.filter(i => !i.code).length } : summary
    if (!cancelled && key === JSON.stringify([settings.source_dirs, settings.library_root, settings.scan])) pendingCache.set(kind, { key, at: Date.now(), value: clone(value) })
    return value
  } finally { if (pendingRequest?.id === id) pendingRequest = null; end() }
}

function matchingMovies(q: Query) {
    const words = (q.text ?? '').toLowerCase().split(/\s+/).filter(Boolean)
    return movies.filter((m) => {
      if (q.contentType && m.contentType !== q.contentType) return false
      if (q.year && m.year !== q.year) return false
      if (q.minScore !== undefined && (m.score == null || m.score < q.minScore)) return false
      if (q.missing === 'title' && m.title.trim()) return false
      if (q.missing === 'plot' && m.plot.trim()) return false
      if (q.missing === 'actors' && m.actors.length) return false
      if (q.missing === 'tags' && m.tags.length) return false
      if (q.missing === 'studio' && m.studio.trim()) return false
      if (q.missing === 'runtime' && (edited.has(m.code) ? edited.get(m.code)?.runtime_min : m.runtime) != null) return false
      if (q.missing === 'fanart' && !m.missingFanart) return false
      if (q.missing === 'mediaInfo' && Object.keys(edited.get(m.code)?.media_info ?? {}).length >= m.parts) return false
      if (q.missing === 'poster' && !m.missingPoster) return false
      if (q.missing === 'score' && m.score != null) return false
      if (q.missing === 'year' && m.year != null) return false
      const own = facetValues(m)
      if (!(q.filters ?? []).every((f) => own[f.kind].includes(f.value))) return false
      const hay = `${m.code} ${m.title} ${m.actors.join(' ')} ${m.studio} ${m.series ?? ''}`.toLowerCase()
      return words.every((w) => hay.includes(w))
    })
}

export const mockApi: Api = {
  ...mockPackageExport({ getMovie: code => mockApi.libraryGet(code), root: () => settings.library_root, begin, end, cancelled: () => !!job?.cancelled }),
  async nasStatus(){return {state:'disabled',message:'未配置 NAS SSH，使用普通文件操作',localRoot:null,remoteRoot:null}},
  async nasDiagnose(requestId){const id=begin();if(requestId)emitMock('job:started',{jobId:id,requestId});try{return await mockApi.nasStatus()}finally{end()}},
  async recoveryPreserve(root,journalId,requestId){
    const id=begin();if(requestId)emitMock('job:started',{jobId:id,requestId})
    try{
      if(root!==settings.library_root)throw '媒体库已变化，请重新核对'
      const entry=history.find(j=>j.id===journalId)
      if(!entry||entry.error||entry.status!=='partial')throw '此日志不支持保留成果后继续'
      emitMock('recovery:progress',{jobId:id,root,stage:'recover',done:0,total:entry.itemCount,elapsedMs:0})
      entry.pendingOperations=0
      await sleep(20)
      const cancelled=!!job?.cancelled
      const completed=cancelled?0:entry.itemCount
      emitMock('recovery:progress',{jobId:id,root,stage:'index',done:completed,total:entry.itemCount,elapsedMs:20})
      emitMock('library:changed',{jobId:id,root})
      return {root,journalId,recordedOperations:entry.opCount,recoveryError:null,indexErrors:[],indexTotal:entry.itemCount,indexCompleted:completed,indexPending:entry.itemCount-completed,cancelled}
    }finally{end()}
  },
  async recoveryInspect(){
    const root = settings.library_root
    if (!root) throw '媒体库未设置'
    return {root, entries: history.filter(j=>j.error||j.status==='partial'||j.pendingOperations).map(j=>({id:j.id,kind:j.error?'corrupt' as const:j.pendingOperations?'pending' as const:'partial' as const,codes:[...j.codes],pendingOperations:j.pendingOperations,message:j.error?`日志无法安全读取：${j.error}`:j.pendingOperations?'有中断操作待核对':'上次操作部分完成',canUndo:!j.error&&/^\d+$/.test(j.id),canPreserve:!j.error&&j.status==='partial'}))}
  },

  async catalogInventory(requestId){const id=begin();try{if(requestId!==undefined)emitMock('job:started',{jobId:id,requestId});emitMock('library:catalog',{jobId:id,phase:'inventory',done:0,total:0,code:''});if(!settings.library_root)throw '请先设置媒体库';const names:Record<string,Record<string,number>>={},list:import('../types').CatalogMovie[]=[];for(const m of movies){if(job?.cancelled)break;const d=await mockApi.libraryGet(m.code);if(!d)continue;const fields={actors:d.meta.actors.map(a=>a.name),tags:d.meta.tags,studio:d.meta.studio?[d.meta.studio]:[],publisher:d.meta.publisher?[d.meta.publisher]:[],series:d.meta.series?[d.meta.series]:[]};list.push({code:m.code,dir:d.dir,names:fields});for(const f of NAME_FIELDS)for(const name of new Set(fields[f])){names[f]??={};names[f][name]=(names[f][name]??0)+1}}return {movies:list,names,errors:[],cancelled:!!job?.cancelled}}finally{end()}},
  async catalogPreview(dirs,requestId){const id=begin();try{if(requestId!==undefined)emitMock('job:started',{jobId:id,requestId});catalogPending=null;emitMock('library:catalog',{jobId:id,phase:'preview',done:0,total:dirs.length,code:''});const items:import('../types').CatalogPreview['items']=[],warnings:string[]=[];for(const dir of new Set(dirs)){if(job?.cancelled)throw '预览已取消';const m=movies.find(m=>(originalDirs.get(m.code)??`${settings.library_root}/${m.actors[0]}/${m.code}`)===dir);if(!m)throw '影片目录不存在';const d=(await mockApi.libraryGet(m.code))!;if(job?.cancelled)throw '预览已取消';const p=projectNames(d.meta,settings.name_rules);warnings.push(...p.warnings);const changes=[...NAME_FIELDS,'title' as const].filter(f=>JSON.stringify(d.meta[f])!==JSON.stringify(p.metadata[f])).map(f=>({field:f,before:clone(d.meta[f]),after:clone(p.metadata[f])}));items.push({root:settings.library_root??'',dir,code:m.code,before:d.meta,after:p.metadata,changes})}catalogSettings=JSON.stringify(settings);catalogPending={token:String(id),root:settings.library_root??'',fingerprint:JSON.stringify(settings.name_rules),items,warnings};return clone(catalogPending)}finally{end()}},
  async catalogApply(token,requestId){const id=begin();try{if(requestId!==undefined)emitMock('job:started',{jobId:id,requestId});emitMock('library:catalog',{jobId:id,phase:'apply',done:0,total:0,code:''});const p=catalogPending;catalogPending=null;if(!p||p.token!==token||catalogSettings!==JSON.stringify(settings))throw '名称规则或设置已变化，请重新预览';const items:import('../types').CatalogResult['items']=[];for(const item of p.items){await sleep(15);if(job?.cancelled)break;const d=await mockApi.libraryGet(item.code);let error:string|null=null,journalId:string|null=null;if(!d||JSON.stringify(d.meta)!==JSON.stringify(item.before))error='预览后磁盘内容已变化';else if(JSON.stringify(item.before)!==JSON.stringify(item.after)){const m=movies.find(m=>m.code===item.code)!;journalId=`catalog-${Date.now()}-${id}-${items.length}`;history.unshift({id:journalId,ts:Date.now(),status:'applied',itemCount:1,opCount:2,codes:[item.code],trashed:0,pendingOperations:0,error:null,added:[],revision:{root:p.root,code:item.code,before:clone(item.before),after:clone(item.after),movie:clone(m)}});originalDirs.set(item.code,item.dir);edited.set(item.code,clone(item.after));Object.assign(m,{actors:item.after.actors.map(a=>a.name),tags:[...item.after.tags],studio:item.after.studio??'',publisher:item.after.publisher??'',series:item.after.series})}items.push({code:item.code,dir:item.dir,journalId,error});emitMock('library:catalog',{jobId:id,phase:'apply',done:items.length,total:p.items.length,code:item.code})}emitMock('library:changed',{jobId:id});return {jobId:id,items,cancelled:!!job?.cancelled,indexError:null}}finally{end()}},

  async maintenancePreview(includeRecent=false,requestId){const id=begin();try{if(requestId!==undefined)emitMock('job:started',{jobId:id,requestId});await sleep(20);if(job?.cancelled)throw '预览已取消';maintenanceToken=String(id);maintenanceSettings=JSON.stringify(settings);return {token:maintenanceToken,root:settings.library_root??'',logDir:'/mock/logs',policy:includeRecent?{historyDays:0,logDays:0}:clone(settings.retention),scannedAt:Math.floor(Date.now()/1000),candidateBytes:maintenanceCleaned?0:2048,protected:['现有影片原图与有效撤销记录受到保护'],candidates:maintenanceCleaned?[]:[{id:'original:unused',kind:'original',paths:[`${settings.library_root}/.kiroku-original-unused.png`],bytes:2048,description:'无引用的旧原图（模拟）'}]}}finally{end()}},
  async maintenanceApply(token,selected,requestId){const id=begin();try{if(requestId!==undefined)emitMock('job:started',{jobId:id,requestId});await sleep(20);if(token!==maintenanceToken||maintenanceSettings!==JSON.stringify(settings))throw '预览已过期或设置变化';maintenanceToken='';if(selected.some(s=>s!=='original:unused'))throw '未知候选';if(job?.cancelled)return {removed:0,skipped:[],failed:[],cancelled:true};maintenanceCleaned=!!selected.length;return {removed:selected.length,skipped:[],failed:[],cancelled:false}}finally{end()}},
  async libraryHealth(requestId, duplicates = false) {
    const id = begin(requestId)
    try {
      const root = settings.library_root ?? ''
      const issues: import('../types').HealthIssue[] = movies.filter(m => m.missingPoster).map(m => ({
        kind: 'missingArtwork', severity: 'warning', dir: movieDir(m), code: m.code,
        path: `${movieDir(m)}/poster.jpg`, message: '缺少 poster 图片', action: 'repairImages',
      }))
      emitMock('library:health-progress', {jobId:id, done:movies.length})
      await sleep(250)
      if (duplicates && !job?.cancelled) {
        const [a,b] = movies
        emitMock('library:health-progress', {jobId:id, doneBytes:GB, totalBytes:2*GB})
        await sleep(120)
        if (!job?.cancelled) issues.push({
          kind: 'duplicateVideo', severity: 'warning', dir: movieDir(a), code: a.code,
          path: `${movieDir(a)}/${movieVideos(a)[0].name}`, related: `${movieDir(b)}/${movieVideos(b)[0].name}`,
          message: '两个独立视频的大小与完整 SHA-256 校验值相同', action: 'reveal',
        })
      }
      return {root, scannedAt: Math.floor(Date.now()/1000), scanned: movies.length, cancelled: !!job?.cancelled, issues}
    } finally { end() }
  },
  async revealLibraryPath(path){if(!path.startsWith(settings.library_root??'!'))throw '路径不在库内';console.info('[mock] reveal',path)},
  async sourcesCheck(ids, draft, requestId) {
    const config = clone(draft ?? settings)
    const id = begin()
    try {
      if(requestId!==undefined)emitMock('job:started',{jobId:id,requestId})
      const sources = ids ?? [...new Set(Object.values(config.routes).flat())].filter(id => config.sources.some(s => s.id === id && s.enabled))
      await sleep(250)
      return [...new Set(sources)].map(sourceId => {
        const cancelled = !!job?.cancelled
        const disabled = !config.sources.some(s => s.id === sourceId && s.enabled)
        return { sourceId, outcome: { status: cancelled || disabled ? 'skipped' : 'ok', reason: cancelled ? 'cancelled' : disabled ? 'disabledOrUnknown' : sourceId === 'javdb' ? config.sources.find(s=>s.id===sourceId)?.cookie?.trim() ? 'authUnknown' : 'unauthenticated' : 'ok', httpStatus: cancelled || disabled ? null : 200 }, elapsedMs: 250, checkedAt: Math.floor(Date.now() / 1000) }
      })
    } finally { end() }
  },
  async pickMediaFiles(purpose = 'append') {
    if (purpose === 'import') {
      const paths = window.prompt('输入视频路径（浏览器模拟，多项用 | 分隔）', '/mock/待整理/SMPL-421.mp4')
      return paths?.split('|').map(path => path.trim()).filter(Boolean) ?? []
    }
    const path = window.prompt('追加文件路径（浏览器模拟）')
    return path ? [path] : []
  },
  async appendTargetVideos(code,target,requestId){
    begin(requestId)
    try{const d=await mockApi.libraryGet(code);if(job?.cancelled)throw '已取消';if(!d||d.dir!==target)throw '目标目录不匹配';return d.files.map(f=>f.path)}finally{end()}
  },
  async appendTargets(code,requestId){
    begin(requestId)
    try{const d=await mockApi.libraryGet(code);if(job?.cancelled)throw '已取消';return d?[d.dir]:[]}finally{end()}
  },
  async appendPreview(code,inputs,target,_video,requestId){
    const id=begin(requestId);pendingAppend=null
    try{
      const detail=await mockApi.libraryGet(code);if(job?.cancelled)throw '已取消';if(!detail)throw '影片不存在';if(target&&target!==detail.dir)throw '目标不匹配'
      const newVersions: string[] = []
      const operation = settings.organize_mode === 'move' ? 'MoveFile' : settings.organize_mode === 'copy' ? 'CopyFile' : settings.organize_mode === 'hardlink' ? 'HardlinkFile' : 'SymlinkFile'
      const ops = inputs.map(from => {
        const name = baseName(from)
        let to = detail.dir + '/' + name
        if (isVideoPath(name)) {
          const file = videoFixture(name)
          const phase = info(file.number, file.over)
          const anchor = detail.files.find(v => v.part === phase.cd)
          const label = versionLabel(phase.mosaic, phase.has_subtitle, phase.definition)
          if (anchor && label) {
            to = anchor.path.replace(/\.[^.]+$/, '') + ' - ' + label + name.slice(name.lastIndexOf('.'))
            newVersions.push(to)
          }
        }
        return { [operation]: { from, to } }
      })
      pendingAppend={token:String(id),root:settings.library_root??'',code,targetDir:detail.dir,ops,newVersions,skipped:[],conflicts:[]}
      appendSettings=JSON.stringify(settings);return clone(pendingAppend)
    }finally{end()}
  },
  async appendApply(token,requestId){
    const id=begin(requestId)
    try{
      const p=pendingAppend;pendingAppend=null;if(!p||p.token!==token||appendSettings!==JSON.stringify(settings))throw '追加预览已过期或设置已变化'
      await sleep(40)
      if(job?.cancelled)return {journalId:'',completed:0,skipped:[],failed:[],cancelled:true}
      const m = movies.find(m=>m.code===p.code)!
      const appended: AppendedVideos[] = []
      const videos = p.ops.flatMap(op=>{
        const {from,to} = Object.values(op)[0]!
        if (!isVideoPath(to)) return []
        const source = videoFixture(baseName(from))
        return [placedVideo(to, info(source.number,source.over), source.size)]
      })
      addVideos(m,videos,appended)
      const journalId=String(Date.now());history.unshift({id:journalId,ts:Date.now(),status:'applied',itemCount:1,opCount:p.ops.length,trashed:0,pendingOperations:0,codes:[p.code],added:[],appended,error:null})
      emitMock('library:changed',{jobId:id});return {journalId,completed:p.ops.length,skipped:[],failed:[],cancelled:false}
    }finally{end()}
  },
  async getSettings() {
    return clone(settings)
  },
  async defaultSettings() {
    return { ...clone(DEFAULTS), library_root: settings.library_root, source_dirs: settings.source_dirs }
  },
  async settingsPath() {
    return '(浏览器预览:localStorage)'
  },
  async saveSettings(s) {
    if(s.actor_hosting.enabled){
      if(!/^(?:\/|[A-Za-z]:[\\/])/.test(s.actor_hosting.directory))throw '头像保存目录须为本机可访问的绝对路径'
      let url:URL;try{url=new URL(s.actor_hosting.base_url.trim())}catch{throw '头像 URL 前缀无效'}
      if(!['http:','https:'].includes(url.protocol)||url.username||url.password||url.search||url.hash)throw '头像 URL 前缀须为不含凭据、查询参数或片段的 HTTP(S) 地址'
    }
    validateNames(s.name_rules)
    validateAi(s.ai)
    if (s.min_interval_secs < 1) throw '请求间隔不能为 0'
    const badProxy = s.sources.find((c) => c.proxy?.mode === 'custom' && !/^(https?|socks5h?):\/\/\S+$/.test(c.proxy.url.trim()))
    if (badProxy) throw `数据源 ${badProxy.id} 的自定义代理地址无效`
    const solver = s.solver.url.trim()
    if (solver && !/^https?:\/\/\S+$/.test(solver)) throw '求解器地址必须是 http(s) 地址'
    if (solver && !(s.solver.timeout_secs > 0)) throw '求解器超时必须大于 0'
    if(s.dir_template!==settings.dir_template)validateTemplate(s.dir_template,false);if(s.file_template!==settings.file_template)validateTemplate(s.file_template,true)
    const rootChanged = settings.library_root !== s.library_root
    if (rootChanged && job) throw '有任务正在运行,请等待完成后再更换媒体库'
    const updated = clone(s)
    localStorage.setItem(KEY, JSON.stringify(updated))
    if(JSON.stringify(settings)!==JSON.stringify(s)){editBatch=null;editSettings=null;catalogPending=null;pendingAppend=null;maintenanceToken='';plans=[]}
    if (rootChanged) { invalidateHistory(updated.library_root); editBatch=null;editSettings=null;catalogPending=null; pendingAppend=null;maintenanceToken=''; plans = []; revision = null; openedArtwork=null; croppedArtwork=null }
    settings = updated
  },
  async setLibraryRoot(path, _create) {
    if (!path.trim()) throw '目录不存在'
    const rootChanged = settings.library_root !== path
    if (job) throw '有任务正在运行,请等待完成后再更换媒体库'
    const updated = { ...settings, library_root: path }
    localStorage.setItem(KEY, JSON.stringify(updated))
    if (rootChanged) { invalidateHistory(updated.library_root); editBatch=null;editSettings=null;catalogPending=null; pendingAppend=null;maintenanceToken=''; plans = []; revision = null; openedArtwork=null; croppedArtwork=null }
    settings = updated
    emitMock('library:changed', {jobId:0})
    return clone(settings)
  },
  async mediaDirs() {
    return { videos: '/Users/demo/Movies', downloads: '/Users/demo/Downloads', suggestedLibrary: '/Users/demo/Movies/kiroku' }
  },
  async aiTest(cfg) {
    await sleep(800)
    validateAiProvider(selectedAiProvider(cfg))
    return { title: '在港町度过的三天。', plot: null }
  },
  async mediaServerTest(cfg) {
    await sleep(300)
    const name = cfg.kind === 'emby' ? 'Emby' : 'Jellyfin'
    if (!cfg.api_key.trim()) throw `${name} API Key 无效(401)`
    if (!/^https?:\/\//.test(cfg.url)) throw `连不上 ${name}(${cfg.url})`
    const root = settings.library_root ?? ''
    const local = cfg.local_prefix.trim(), server = cfg.server_prefix.trim().replace(/[\/\\]+$/, '')
    const mapped = local && (root === local || root.startsWith(local + '/')) ? server + root.slice(local.length) : root
    const libraries = [{ name: '电影', locations: ['/media/movies'] }, { name: '剧集', locations: [mapped || '/media/series'] }]
    return { serverName: '家里的服务器', version: cfg.kind === 'emby' ? '4.9.1' : '10.11.0', libraries, matched: mapped ? '剧集' : null }
  },
  async plexTest(url, token) {
    await sleep(500)
    if (!token.trim()) throw 'Plex Token 无效(401)'
    if (!/^https?:\/\//.test(url)) throw `连不上 Plex(${url})`
    const root = settings.library_root ?? ''
    const sections = [
      { key: '1', title: '电影', kind: 'movie', locations: ['/Users/demo/Movies'] },
      { key: '5', title: 'kiroku', kind: 'movie', locations: [root || '/Users/demo/Movies/kiroku'] },
      { key: '2', title: '剧集', kind: 'show', locations: ['/Users/demo/TV'] },
    ]
    return { sections, matched: root ? 'kiroku' : null }
  },
  async pickDirectory(title, start) {
    // 浏览器里没有原生对话框,用 prompt 代替
    const v = window.prompt(title ?? '输入文件夹路径', start ?? settings.source_dirs[0] ?? '/Volumes/Downloads/新片')
    return v && v.trim() ? v.trim() : null
  },

  async inspectDirectory(path) {
    // 浏览器预览:路径里带 Downloads/新片 的当作「有视频没 NFO」,带 Existing 的当作已有媒体库
    if (/existing/i.test(path)) return { videos: 120, nfos: 118, truncated: false }
    if (/downloads|新片|待整理/i.test(path)) return { videos: 14, nfos: 0, truncated: false }
    return { videos: 0, nfos: 0, truncated: false }
  },

  async clearTranslationCache() {},
  async clearImportCache() {const id=begin();try{importSnapshots={};localStorage.removeItem(importCacheKey)}finally{end()}},
  async importCacheUsage(){return {sources:{files:Object.keys(importSnapshots).length,bytes:new TextEncoder().encode(JSON.stringify(importSnapshots)).length},images:{files:0,bytes:0}}},
  async nameTranslation(rules, field, source) {
    const id=begin()
    try {
      validateNames(rules);source=source.trim().normalize('NFC')
      if(!source || [...source].length>300)throw '请输入 1–300 字的系列名或标签'
      const matches=(r:{canonical:string;aliases:string[]})=>[r.canonical,...r.aliases].some(s=>s.trim().normalize('NFC')===source)
      if(rules[field].some(matches))throw '此名称已有规则，请编辑已有规则'
      const preset=field==='tags'?tagPreset.find(matches):undefined
      if(preset)return {canonical:preset.canonical,aliases:preset.canonical===source?[]:[source]}
      if(!settings.ai.enabled)throw '请先保存并启用 AI 汉化服务设置'
      const provider=settings.ai.providers.find(p=>p.id===settings.ai.selected_provider)
      if(!provider?.api_key.trim()||!provider.model.trim())throw '请填写 AI Provider 的 API Key 和模型'
      await new Promise(resolve=>setTimeout(resolve,300))
      return {canonical:field==='series'?'示例系列译名':'示例标签译名',aliases:[source]}
    } finally {end()}
  },
  async tagPresetMerge(rules) { return mergeTags(rules, tagPreset) },
  async notifyFinish(title, body) {
    if (!settings.notify_on_finish || document.hasFocus()) return false
    console.info(`[通知] ${title}：${body}`)
    return true
  },

  async classifyPaths(paths) {
    // 浏览器预览:带 missing 的当作不存在,带扩展名的当作文件,其余当作文件夹
    return paths.map((path) => ({ path, kind: /missing/i.test(path) ? 'missing' : isVideoPath(path) ? 'video' : /\.[a-z0-9]{2,4}$/i.test(path) ? 'file' : 'dir' }))
  },

  async pendingList(requestId, force): Promise<PendingList> { return await readPending(true, requestId, force) as PendingList },
  async pendingSummary(requestId, force): Promise<PendingSummary> { return await readPending(false, requestId, force) as PendingSummary },
  async pendingCancel(requestId) {
    if (!pendingRequest || pendingRequest.requestId !== requestId || job?.id !== pendingRequest.id) return false
    job.cancelled = true; return true
  },
  async setSourceDirs(dirs) {
    const lib = settings.library_root
    const bad = lib && dirs.find((d) => d.startsWith(lib))
    if (bad) throw `「${bad}」在媒体库目录里面。请选择媒体库之外的文件夹。`
    if(JSON.stringify(settings.source_dirs)!==JSON.stringify(dirs)){editBatch=null;editSettings=null}
    settings = { ...settings, source_dirs: dirs }
    localStorage.setItem(KEY, JSON.stringify(settings))
    return clone(settings)
  },

  async scanStart(dirs, rememberSources = true) {
    const lib = settings.library_root
    const bad = lib && dirs.find(d => scanPathKey(d) === scanPathKey(lib) || scanPathKey(d).startsWith(scanPathKey(lib) + '/'))
    if (bad) throw `「${bad}」在媒体库目录里面。请选择媒体库之外的文件夹(库内的影片已经整理过了)。`
    const id = begin()
    // 单个视频文件只用于本次导入,不记为待整理文件夹
    if (rememberSources) settings = { ...settings, source_dirs: dirs.filter((d) => !isVideoPath(d)) }
    localStorage.setItem(KEY, JSON.stringify(settings))
    scanRoots = [...dirs]
    const { kept, skipped } = splitScan(scanRoots)
    ;(async () => {
      scan = []
      for (let i = 0; i < kept.length; i += 4) {
        await sleep(260)
        if (job?.cancelled) break
        const batch = kept.slice(i, i + 4)
        scan.push(...batch)
        emitMock('scan:items', { jobId: id, items: batch })
      }
      found.clear()
      foundMetadata.clear()
      importDraft = undefined
      plans = []
      const localImports = localCompanionResults()
      const codes = new Set(scan.filter((s) => s.code).map((s) => s.code!.id))
      const cancelled = !!job?.cancelled
      end()
      emitMock('scan:done', {
        jobId: id,
        total: scan.length,
        codes: codes.size,
        unrecognized: scan.filter((s) => !s.code).length,
        skipped,
        skippedTotal: skipped.length,
        errors: [], errorsTotal: 0, complete: !cancelled,
        cancelled, localImports,
      })
    })()
    return id
  },

  async setItemCode(itemId, text) {
    if (job) throw '有任务正在运行,请稍后再试'
    const it = scan[itemId]
    if (!it) throw '找不到该文件'
    const t = text.trim()
    const fc2 = /^fc2[-_ ]?(?:ppv)?[-_ ]?(\d{5,})$/i.exec(t)
    const short = /^FZ[-_ ]?(\d{2,})$/i.exec(t)
    const std = /^([A-Za-z]{2,6})[-_ ]?(\d{2,5})$/.exec(t)
    if (!fc2 && !short && !std) throw `无法识别「${t}」这种番号格式,试试 ABC-123 或 FC2-PPV-1234567`
    const id = fc2 ? `FC2-${fc2[1]}` : short ? `FZ${short[1]}` : `${std![1].toUpperCase()}-${std![2].padStart(3, '0')}`
    const ct = fc2 ? 'fc2' : short ? 'uncensored' : 'censored'
    scan[itemId] = {
      ...it,
      info: { ...it.info, number: id, content_type: ct, matched: true, prefix: short ? 'FZ' : id.split('-')[0] },
      code: { kind: fc2 ? 'Fc2' : 'Standard', id, content_type: ct, part: it.info.cd, subtitled: it.info.has_subtitle, mosaic: it.info.mosaic === 'ltx' || it.info.mosaic === 'cracked' || it.info.mosaic === 'leaked' ? it.info.mosaic : fc2 ? null : short ? 'uncensored' : 'censored', definition: it.info.definition },
    }
    importDraft = undefined
    const retained = [...foundMetadata].filter(([code]) => it.code?.id === id || (code !== it.code?.id && code !== id))
    const saved = new Map(found)
    found.clear()
    foundMetadata.clear()
    plans = []
    const entries = localCompanionResults()
    for (const [code, meta] of retained) {
      if (!saved.has(code)) continue
      found.set(code, saved.get(code)!)
      foundMetadata.set(code, meta)
      const entry = { code, reusable: true, preview: previewDraft(meta) }
      const index = entries.findIndex(e => e.code === code)
      if (index === -1) entries.push(entry)
      else entries[index] = entry
    }
    return { ...scan[itemId], localImports: entries }
  },

  async importEdit(code, token, patch) {
    if (job) throw '有任务正在运行,请稍后再试'
    const item = scan.find(s => s.code?.id === code)
    if (!item?.code) throw '扫描结果已变化，请重新选择影片'
    if (movies.some(m => m.code === code)) throw '媒体库已有同号影片，追加文件会沿用库内资料。请到影片详情编辑。'
    let meta: Metadata
    if (!patch) {
      meta = clone(foundMetadata.get(code) ?? {
        code, title: null, original_title: null, plot: null, release_date: null, runtime_min: null, studio: null,
        publisher: null, series: null, actors: [], tags: [], directors: [], scores: [], source_urls: {},
      })
      importDraft = { token: ++draftId, meta }
    } else {
      if (!importDraft || token !== importDraft.token || code !== importDraft.meta.code) throw '导入资料已变化，请重新打开编辑器'
      meta = clone(importDraft.meta)
      for (const [key, value] of Object.entries(patch)) {
        if (!EDITABLE_FIELDS.some(f => f.key === key)) throw '不可人工编辑字段'
        if (JSON.stringify(meta[key as keyof Metadata]) === JSON.stringify(value)) continue
        Object.assign(meta, { [key]: value })
        meta.locked_fields = [...new Set([...(meta.locked_fields ?? []), key])]
        meta.provenance = { ...meta.provenance, [key]: 'manual' }
        delete meta.name_projection?.[key]
      }
      if (!meta.title?.trim()) throw '请填写影片标题'
      if (meta.runtime_min != null && (!Number.isInteger(meta.runtime_min) || meta.runtime_min < 0 || meta.runtime_min > 4294967295)) throw '时长必须是非负整数'
      const movie = found.get(code) ?? { ...newMovie(code, item.code.content_type, 1), missingPoster: true, missingFanart: true, score: 0 }
      applyDraft(movie, meta)
      found.set(code, movie)
      foundMetadata.set(code, meta)
      importDraft = undefined
      plans = []
      planToken = undefined
    }
    const values = Object.fromEntries(EDITABLE_FIELDS.map(f => [f.key, meta[f.key as keyof Metadata]])) as import('../types').ImportValues
    return { token: draftId, values: clone(values), preview: previewDraft(meta) }
  },

  async scrapeStart(itemIds, cachedSourcesOnly = false, refresh = false) {
    importDraft = undefined
    const id = begin()
    const items = itemIds.map(i => scan[i]).filter(s => s?.code)
    // Synthetic source folder for browser-only previews and integration tests.
    const local = new Set(items.filter(hasLocalCompanions).map(s => s.code!.id))
    const codes = [...new Map(items.filter(s => refresh || !found.has(s.code!.id)).map(s => [s.code!.id, s.code!])).values()]
    ;(async () => {
      let nFound = 0, nMissing = 0, nFailed = 0
      const cache={reused:0,missing:0,invalidated:0,corrupt:0,unreadable:0,skippedMovies:0}
      const t0 = Date.now()
      for (let i = 0; i < codes.length; i++) {
        const c = codes[i]
        const route = sourceRoute(c.id,c.content_type)
        const hasLocal = local.has(c.id)
        const localAssets = hasLocal ? '本地配套：NFO、海报、背景图' : undefined
        const ev = (status: ScrapeStatus, done: number) =>
          emitMock('scrape:event', { jobId: id, code: c.id, status, done, total: codes.length, preview: null, note: null })
        const reused:typeof importSnapshots={}
        for(const cfg of settings.sources.filter(s=>route.includes(s.id))){
          if (refresh) continue
          const snapshot=importSnapshots[snapshotKey(c.id,c.content_type,cfg.id)]
          if(!snapshot){cache.missing++;continue}
          if(!snapshot.fields||typeof snapshot.cache_identity!=='string'){cache.corrupt++;continue}
          if(snapshot.cache_identity!==await identity(cfg.base,cfg.cookie,settings.proxy,effectiveApi(cfg))){cache.invalidated++;continue}
          reused[cfg.id]=snapshot;cache.reused++
        }
        if(cachedSourcesOnly && route.length && !Object.keys(reused).length){
          cache.skippedMovies++;nMissing++;emitMock('scrape:event',{jobId:id,code:c.id,status:{kind:'notFound'},done:i+1,total:codes.length,preview:null,note:'没有可复用的来源缓存，请关闭仅缓存模式补刮'});continue
        }
        // 与后端一致:同一部影片的路线站点并发查询
        ev({ kind: 'scraping', site: route.join(',') || '无可用来源' }, i)
        await sleep(520)
        if (job?.cancelled) { ev({ kind: 'cancelled' }, i); break }
        await sleep(380)
        if (job?.cancelled) { ev({ kind: 'cancelled' }, i); break }
        // 与后端一致:JavDB 的 FC2 详情页要求登录,未填 Cookie 时失败并提示
        const needLogin = c.id.startsWith('FC2-') && route.length===1 && route[0]==='javdb' && !settings.sources.find((x) => x.id === 'javdb')?.cookie
        let outcome: ScrapeStatus = !route.length
          ? { kind: 'failed', message: '该内容类型没有可用的数据源' }
          : needLogin
          ? { kind: 'failed', message: 'javdb: 该影片需要登录 JavDB 才能查看,请在 设置 → 数据源 填写 JavDB Cookie' }
          : Object.keys(reused).length||pinnedUrl.has(c.id) ? { kind: 'found' as const }
          : OUTCOME[c.id] ?? { kind: 'found' as const }
        let preview = null
        let fallback = false
        if (outcome.kind === 'found') {
          nFound++
          const m = newMovie(c.id, c.content_type, 1)
          const rawMeta={...movieMetadata(m),...Object.values(reused)[0]?.fields}
          m.title=rawMeta.title??m.title;m.plot=rawMeta.plot??m.plot
          const texts:import('../types').TextVersions={original:{title:m.originalTitle??m.title,plot:m.plot,provenance:{title:route[0],plot:route[0]}},localized:{}}
          sourceText.set(c.id,texts)
          if (settings.ai.enabled && selectedAiProvider(settings.ai)?.api_key) {
            ev({ kind: 'translating' }, i)
            await sleep(450)
            m.originalTitle = texts.original.title??m.title
            texts.localized['zh-Hans']={}
            if(settings.ai.title){m.title='【译】'+m.title;texts.localized['zh-Hans'].title=m.title}
            if(settings.ai.plot){m.plot='【译】'+m.plot;texts.localized['zh-Hans'].plot=m.plot}
          }
          const metadata=movieMetadata(m)
          metadata.text_versions=clone(texts);metadata.nfo_language=settings.nfo_language
          metadata.raw_sources={}
          for(const cfg of settings.sources.filter(s=>route.includes(s.id))){
            if(cachedSourcesOnly&&!reused[cfg.id])continue
            const snapshot=reused[cfg.id]??await sourceSnapshot(c.id,c.content_type,cfg,settings.proxy,rawMeta)
            metadata.raw_sources[cfg.id]=snapshot
            if(!pinnedUrl.has(c.id))importSnapshots[snapshotKey(c.id,c.content_type,cfg.id)]=snapshot
          }
          saveImportSnapshots()
          const previous = foundMetadata.get(c.id)
          if (previous?.locked_fields?.length) {
            metadata.locked_fields = [...previous.locked_fields]
            for (const key of previous.locked_fields) {
              Object.assign(metadata, { [key]: previous[key as keyof Metadata] })
              metadata.provenance = { ...metadata.provenance, [key]: previous.provenance?.[key] ?? 'manual' }
            }
            applyDraft(m, metadata)
          }
          const projected=projectNames(metadata,settings.name_rules).metadata
          foundMetadata.set(c.id,projected);m.actors=projected.actors.map(a=>a.name);m.tags=projected.tags;m.studio=projected.studio??'';m.publisher=projected.publisher??'';m.series=projected.series
          found.set(c.id, m)
          preview = {
            title: m.title, originalTitle: m.originalTitle, cover: posterSvg(m.code, m.hue), coverIsLandscape: false,
            releaseDate: m.releaseDate, runtimeMin: m.runtime, studio: m.studio, actors: m.actors, score: m.score, sources: route, localAssets,
          }
        } else if ((hasLocal || foundMetadata.get(c.id)?.locked_fields?.length) && found.has(c.id)) {
          const m = found.get(c.id)!
          outcome = { kind: 'found' }; nFound++; fallback = true
          preview = previewDraft(foundMetadata.get(m.code)!)
        } else if (outcome.kind === 'notFound') nMissing++
        else nFailed++
        const url = pinnedUrl.get(c.id); pinnedUrl.delete(c.id)
        const note = fallback ? '站点未返回可用资料，沿用现有资料' : url !== undefined && !url.toLowerCase().replace(/[-_]/g, '').includes(c.id.toLowerCase().replace(/[-_]/g, '')) ? `详情页里没有找到番号 ${c.id},请确认是同一部影片` : null
        emitMock('scrape:event', { jobId: id, code: c.id, status: outcome, done: i + 1, total: codes.length, preview, note })
        const per = (Date.now() - t0) / (i + 1) / 1000
        if (i + 1 < codes.length) emitMock('job:eta', { jobId: id, remainingSecs: Math.round(per * (codes.length - i - 1)) })
      }
      plans = []
      const cancelled = !!job?.cancelled
      end()
      emitMock('scrape:done', { jobId: id, found: nFound, notFound: nMissing, failed: nFailed, cancelled, cache })
    })()
    return id
  },

  async scrapeUrlStart(itemIds, url) {
    const codes = [...new Map(itemIds.map((i) => scan[i]).filter((s) => s?.code).map((s) => [s.code!.id, s.code!])).values()]
    if (codes.length !== 1) throw '请为一部影片指定详情页'
    const c = codes[0]
    try { urlSource(url.trim(), sourceRoute(c.id, c.content_type)) } catch (message) {
      const id = begin()
      queueMicrotask(() => {
        emitMock('scrape:event', { jobId: id, code: c.id, status: { kind: 'failed', message: String(message) }, done: 1, total: 1, preview: null, note: null })
        end(); emitMock('scrape:done', { jobId: id, found: 0, notFound: 0, failed: 1, cancelled: false })
      })
      return id
    }
    found.delete(c.id); pinnedUrl.set(c.id, url.trim())
    return mockApi.scrapeStart(itemIds)
  },

  async saveImportDefaults(rules) {
    await mockApi.saveSettings(projectImportRules(settings, rules))
  },
  async planBuild(itemIds, requestId, rules, renames = {}) {
    const id = begin()
    const before = clone(settings)
    emitMock('plan:started', { jobId: id, requestId: requestId ?? null })
    try {
    const config = rules ? projectImportRules(before, rules) : before
    Object.values(renames).forEach(checkImportName)
    const root = config.library_root
    if (!root) throw '请先设置媒体库目录'
    await sleep(0)
    if (job?.cancelled) throw '计划已取消'
    if (JSON.stringify(settings) !== JSON.stringify(before)) throw '设置或媒体库已变化，请重新生成整理计划'
    const taken = new Set<string>()
    const metaDone = new Set<string>()
    const lib = new Set(movies.map((m) => m.code))
    const items = itemIds.map((i) => scan[i]).filter((s) => s?.code && found.has(s.code.id))
    const builtPlans = items.map((it) => {
      const m = found.get(it.code!.id)!
      const meta=foundMetadata.get(m.code);if(meta){const projected=projectNames(meta,config.name_rules).metadata;foundMetadata.set(m.code,projected);m.actors=projected.actors.map(a=>a.name);m.tags=projected.tags;m.studio=projected.studio??'';m.publisher=projected.publisher??'';m.series=projected.series}
      const part = it.code!.part
      const c=it.code!,ext=it.path.split('.').pop()??'mp4',names=[...new Set(m.actors)]
      const context:Record<string,string>={resolution:'1920x1080',vcodec:'AVC',acodec:'AAC',code:m.code,number:m.code,title:m.title,original_title:m.originalTitle??'',actor:m.actors[0]??'',actress:m.actors[0]??'',actors:names.join('、'),actresses:names.join('、'),year:m.releaseDate.slice(0,4),release:m.releaseDate,runtime:String(m.runtime),score:String(m.score),studio:m.studio,publisher:m.publisher,series:m.series??'',directors:'',prefix:m.code.split('-').slice(0,-1).join('-'),suffix:m.code.split('-').pop()??'',ext,content_type:c.content_type,raw_name:it.path.split('/').pop()!.replace(/\.[^.]+$/,''),raw_dir:it.path.split('/').slice(-2,-1)[0]??'',cd:part?String(part):'',sub:c.subtitled?'C':'',mosaic:c.mosaic??'',def:c.definition??''}
      const fileTpl=config.plex.naming?PLEX_FILE_TPL:config.file_template
      const preview=previewTemplate(config.dir_template,renames[it.id] ? fileTpl + ' - ' + renames[it.id] : fileTpl,context)
      if (!preview.error && renames[it.id] && !preview.file.endsWith(' - '+renames[it.id]+'.'+ext)) preview.error='文件名太长，无法保留另存后缀。请缩短文件名模板或后缀'
      const to = `${root}/${preview.directory}/${preview.file}`
      const carrier = !metaDone.has(m.code)
      metaDone.add(m.code)
      const stem = preview.file.slice(0, -(ext.length + 1))
      const extras = carrier ? [`${stem}.nfo`, 'kiroku.json', `${stem}-poster.jpg`, `${stem}-fanart.jpg`] : []
      if (carrier && config.download_extrafanart) extras.push('extrafanart/fanart1.jpg', 'extrafanart/fanart2.jpg', 'extrafanart/fanart3.jpg')
      const outputs = [to, ...extras.map((name) => to.slice(0, to.lastIndexOf('/') + 1) + name)]
      const conflicts: PlanItem['conflicts'] = preview.error?[{kind:'invalidTemplate',path:it.path}]:[]
      for (const path of outputs) {
        const kind = taken.has(path) ? 'duplicateInBatch' : lib.has(m.code) ? 'targetExists' : null
        if (kind) conflicts.push({ kind, path })
        taken.add(path)
      }
      // ADR-0008:库里已有该番号、文件带中字/清晰度/破解标记 → 作为新版本并存,默认不选
      const label = versionLabel(c.mosaic, c.subtitled, c.definition)
      if(lib.has(m.code)&&(label||renames[it.id])&&!preview.error){const dir=originalDirs.get(m.code)??`${root}/${m.actors[0]}/${m.code}`;const target=`${dir}/${m.code} - ${renames[it.id]||label}.${ext}`;return {itemId:it.id,code:m.code,title:m.title,from:it.path,to:target,extras:[],conflict:null,conflicts:[],selected:false,newVersion:true,notices:[`库中已有该分片的其他版本，将作为新版本并存：${m.code} - ${renames[it.id]||label}.${ext}；确认后请手动勾选`,'追加到已有影片，保留元数据和海报'],_movie:m} as PlanItem & { _movie: MockMovie }}
      const conflict = conflicts[0]?.kind ?? null
      return {
        itemId: it.id,
        code: m.code,
        title: m.title,
        from: it.path,
        to,
        extras,
        conflict,
        conflicts,
        selected: conflict === null,
        notices:[...(preview.error?[preview.error]:preview.warnings),...Object.values(foundMetadata.get(m.code)?.name_projection??{}).flatMap(r=>r.warnings??[]),...(config.organize_mode==='move'?[]:[`${config.organize_mode}：保留源文件，不清理原文件夹`])],
        _movie: m,
      } as PlanItem & { _movie: MockMovie }
    })
    for (const p of builtPlans) {
      const donor = builtPlans.find((other) => other.code === p.code && other.extras.length)
      for (const c of donor?.conflicts ?? []) {
        if (!c.path.match(/\.(mp4|mkv|mov)$/i) && !p.conflicts.some((x) => x.path === c.path)) p.conflicts.push({ ...c })
      }
      p.conflict = p.conflicts[0]?.kind ?? null
      p.selected = !p.conflict && !p.newVersion
    }
    if (job?.cancelled) throw '计划已取消'
    if (JSON.stringify(settings) !== JSON.stringify(before)) throw '设置或媒体库已变化，请重新生成整理计划'
    for (const p of builtPlans) {
      p.existingMovie = lib.has(p.code)
      p.actions = [`${config.organize_mode === 'move' ? '移动' : config.organize_mode === 'copy' ? '复制' : config.organize_mode === 'hardlink' ? '硬链接' : '软链接'} ${p.from} → ${p.to}`,
        ...p.extras.map(file => `写入 ${p.to.slice(0,p.to.lastIndexOf('/')+1)}${file}`)]
    }
    planToken = requestId
    plannedMode = config.organize_mode
    plans = builtPlans
    return plans.map(({ _movie, ...p }) => p)
    } finally { end() }
  },

  async applyStart(itemIds, token) {
    if (token && token !== planToken) throw '整理预览已更新，请重新预览'
    const mode = plannedMode
    const chosen = plans.filter((p) => itemIds.includes(p.itemId) && !p.conflict && p.actions?.length !== 0).map((p) => ({ ...p }))
    const skipped = plans.length - chosen.length
    if (!chosen.length) throw '没有可执行的项目,请重新生成整理计划'
    const carriers = new Set(chosen.filter((p) => p.extras.length).map((p) => p.code))
    for (const p of chosen) {
      if (!carriers.has(p.code)) {
        p.extras = [...(plans.find((other) => other.code === p.code && other.extras.length)?.extras ?? [])]
        carriers.add(p.code)
      }
    }
    const id = begin()
    /** 与 kiroku-core 的整理日志同格式;按设置决定是否在 App 内显示 */
    const log = (level: LogLevel, message: string, target = 'organize') => {
      if (!settings.log.app || (level === 'debug' && !settings.log.verbose)) return
      const time = new Date().toTimeString().slice(0, 8) + '.' + String(Date.now() % 1000).padStart(3, '0')
      emitMock('log:line', { jobId: id, time, level, target, message })
    }
    ;(async () => {
      const added: string[] = []
      const appended: AppendedVideos[] = []
      let done = 0
      let cancelled = false
      log('info', `开始整理 ${chosen.length} 项 → ${settings.library_root}${settings.cleanup_source ? ',完成后清理原文件夹' : ''}`)
      const imageTasks = [...new Map(chosen.flatMap(p => p.extras.filter(x => /\.(jpg|png)$/.test(x)).map(file => [`${p.code}/${file}`, { code: p.code, file }] as const))).values()]
      let downloaded = 0
      emitMock('apply:progress', { jobId: id, phase: 'images', done: 0, total: imageTasks.length, failed: 0, code: null })
      log('info', `下载图片:共 ${imageTasks.length} 张`)
      for (const task of imageTasks) {
        if (job?.cancelled) { cancelled = true; break }
        emitMock('apply:progress', { jobId: id, phase: 'images', done: downloaded, total: imageTasks.length, failed: 0, code: task.code })
        await sleep(100)
        if (job?.cancelled) { cancelled = true; break }
        downloaded++
        emitMock('apply:progress', { jobId: id, phase: 'images', done: downloaded, total: imageTasks.length, failed: 0, code: task.code })
      }
      if (!cancelled) emitMock('apply:progress', { jobId: id, phase: 'organize', done: 0, total: chosen.length, failed: 0, code: null })
      for (const p of chosen) {
        if (cancelled) break
        await sleep(380)
        if (job?.cancelled) { cancelled = true; log('info', '  已取消'); break }
        log('info', `[${done + 1}/${chosen.length}] ${p.code}`)
        log('info', p.actions?.[0] ?? `处理 ${p.from} → ${p.to}`)
        const dir = p.to.slice(0, p.to.lastIndexOf('/'))
        for (const x of p.extras) log('info', x.endsWith('.jpg') ? `  保存 ${dir}/${x}${x.endsWith('-poster.jpg') ? '(裁剪海报)' : ''}` : `  写入 ${dir}/${x}`)
        log('debug', `GET https://c0.jdbstatic.com/covers/mock/${p.code}.jpg → 200 (183 KB, 412 ms)`, 'net')
        done++
        const m = p._movie!
        const existing = movies.find((x) => x.code === m.code)
        const source = scan.find(item => item.id === p.itemId)!
        const file = placedVideo(p.to,source.info,source.size)
        if (existing) addVideos(existing,[file],appended)
        else {
          movies.unshift({ ...m, videos:[file], parts:1, addedAt: Math.floor(Date.now() / 1000) }); added.push(m.code)
          const meta=foundMetadata.get(m.code);if(meta)edited.set(m.code,clone(meta))
          originalDirs.set(m.code,p.to.slice(0,p.to.lastIndexOf('/')))
          // Snapshots were captured before AI/name projections during scraping.
          // Never regenerate them from normalized import metadata.
          const imported=clone(meta ?? (await mockApi.libraryGet(m.code))!.meta)
          const versions = chosen.filter(plan => plan.code === m.code).map(plan => scan[plan.itemId]?.code)
          imported.artwork_phase = {
            subtitle: versions.some(c => c?.subtitled),
            uncensored: versions.some(c => c?.content_type === 'uncensored' || c?.mosaic === 'uncensored'),
            cracked: versions.some(c => c?.mosaic === 'cracked'),
            ltx: versions.some(c => c?.mosaic === 'ltx'),
            leaked: versions.some(c => c?.mosaic === 'leaked'),
            definition: ['8K','4K','1440p','1080p','720p','480p','HD','SD'].find(d => versions.some(c => c?.definition === d)) ?? null,
          }
          imported.asset_stem = p.extras.find(x => x.endsWith('.nfo'))?.slice(0, -4) ?? p.to.split('/').pop()!.replace(/\.[^.]+$/, '')
          imported.text_versions=clone(sourceText.get(m.code)??imported.text_versions??{original:{},localized:{}});imported.nfo_language=settings.nfo_language
          edited.set(m.code,imported);originalDirs.set(m.code,dir)
        }
        const ev: ApplyEvent = { jobId: id, code: p.code, itemId: p.itemId, done, total: chosen.length, ok: true, error: null, warnings: p.notices ?? [] }
        emitMock('apply:event', ev)
        emitMock('library:changed', {jobId:job?.id??0})
      }
      const completed = chosen.slice(0, done)
      const operations = completed.flatMap(p => [
        p.actions?.[0] ?? `处理 ${p.from} → ${p.to}`,
        ...p.extras.map(file => `写入 ${p.to.slice(0, p.to.lastIndexOf('/') + 1)}${file}`),
      ])
      const codes = [...new Set(completed.map(p => p.code))]
      // 只清理真正整理过的子目录；根目录、剩余正片及因体积跳过的视频均保留。
      const sourceRoots=scanRoots.filter(root=>!isVideoPath(root))
      const moved=new Set(completed.map(p=>p.from))
      const candidates=[...new Set([...moved].map(path=>path.slice(0,path.lastIndexOf('/'))))]
      const retained=[...scan.filter(item=>!moved.has(item.path)),...splitScan(scanRoots).skipped.filter(item=>settings.scan.min_video_mb>0&&item.size<settings.scan.min_video_mb*1024*1024)]
      const cleaned = settings.cleanup_source && mode === 'move' && !cancelled
        ? candidates.filter(dir=>sourceRoots.some(root=>dir.startsWith(root+'/'))&&!retained.some(item=>item.path.startsWith(dir+'/'))) : []
      const record: HistoryRec = {
        id: String(Date.now()), ts: Date.now(), status: cancelled ? 'partial' : 'applied',
        itemCount: codes.length, opCount: operations.length, operations, codes, added, appended,
        trashed: cleaned.length, pendingOperations: 0, error: null,
      }
      history.unshift(record)
      for (const d of cleaned) log('info', `原文件夹已移到废纸篓: ${d}`)
      log('info', `整理结束:成功 ${done} 项,失败 0 项${cancelled ? ',已取消' : ''}`)
      emitMock('apply:progress', { jobId: id, phase: 'index', done: 0, total: done, failed: 0, code: null })
      log('info', `媒体库索引已更新(${done} 个目录)`)
      end()
      emitMock('apply:done', { skipped, imageFailures: 0, indexError: null, jobId: id, applied: done, failed: [], cancelled,
        journalId: record.id, canRollback: record.opCount > 0 || record.pendingOperations > 0, cleaned })
    })()
    return id
  },

  async jobCancel(jobId) {
    if (!job || (jobId!==undefined&&jobId!==job.id)) return false
    job.cancelled = true
    return true
  },

  async historyList(requestId=crypto.randomUUID(), page={}) {
    if(!requestId||requestId.length>100)throw '无效的读取请求';if(historyReads.has(requestId)||historyReads.size>=16)throw '历史读取繁忙，请稍后重试';
    const read={cancelled:stoppedHistory.delete(requestId)};historyReads.set(requestId,read);const root=settings.library_root,generation=historyGeneration;
    try {
      await sleep(20)
      if(read.cancelled)throw '历史读取已取消'
      if(root!==settings.library_root||generation!==historyGeneration)throw '媒体库已变化，请重新读取'
      const f=page.filter??{},words=(f.text??'').trim().toLowerCase().split(/\s+/).filter(Boolean)
      if((f.text?.length??0)>512 || (f.from!=null && f.until!=null && f.from>=f.until))throw '历史筛选范围无效'
      const rows=history.filter(h=>!(f.excludedIds??[]).includes(h.id)&&(!f.status||h.status===f.status)&&(f.from==null||h.ts>=f.from)&&(f.until==null||h.ts<f.until)&&words.every(w=>h.id.includes(w)||h.codes.join(' ').toLowerCase().includes(w))).sort((a,b)=>b.ts-a.ts||b.id.localeCompare(a.id))
      const cursor=page.before?history.find(h=>h.id===page.before):null
      const limit=Math.min(Math.max(page.limit??50,1),1000),after=page.before?rows.filter(h=>cursor?(h.ts<cursor.ts||h.ts===cursor.ts&&h.id<cursor.id):false):rows,items=after.slice(0,limit).map(h=>({id:h.id,ts:h.ts,status:h.status,itemCount:h.itemCount,opCount:h.opCount,codes:h.codes.slice(0,6),trashed:h.trashed,pendingOperations:h.pendingOperations,error:h.error}))
      return {items,total:rows.length,next:after.length>items.length&&items.length?items[items.length-1].id:null}
    } finally {historyReads.delete(requestId)}
  },
  async historyDetail(requestId,journalId,offset=0,expectedRoot) {
    if (expectedRoot !== undefined && expectedRoot !== settings.library_root) throw '媒体库已变化，请切回本批所在的媒体库'
    if(!requestId||requestId.length>100||historyReads.has(requestId)||historyReads.size>=16)throw '无效的读取请求'
    const read={cancelled:stoppedHistory.delete(requestId)};historyReads.set(requestId,read);const root=settings.library_root,generation=historyGeneration
    try {
      await sleep(30)
      if(read.cancelled)throw '历史读取已取消'
      if(root!==settings.library_root||generation!==historyGeneration)throw '媒体库已变化，请重新读取'
      const h=history.find(h=>h.id===journalId);if(!h)throw '日志不存在';if(h.error)throw h.error
      const total=h.opCount+(h.pendingOperations??0)+h.trashed
      const operations=Array.from({length:Math.max(0,Math.min(100,total-offset))},(_,i)=>({index:offset+i,description:h.operations?.[offset+i] ?? `示例操作 ${offset+i+1} · ${h.codes[(offset+i)%Math.max(1,h.codes.length)]??journalId}`,state:h.status==='rolledBack'?'undone' as const:offset+i<h.opCount?'recorded' as const:offset+i<h.opCount+(h.pendingOperations??0)?'pending' as const:'trashed' as const}))
      return {id:journalId,status:h.status,operations,total,next:offset+operations.length<total?offset+operations.length:null}
    }finally{historyReads.delete(requestId)}
  },
  async historyCancel(requestId){return stopHistory(requestId)},
  async revealJournal(id) { console.info('[mock] reveal journal', id) },
  async rollback(journalId, expectedRoot) {
    if (expectedRoot !== undefined && expectedRoot !== settings.library_root) throw '媒体库已变化，请重新核对操作记录'
    const h = history.find((x) => x.id === journalId)
    if (!h) throw '日志不存在'
    if (job) throw '已有任务在运行'
    if (h.status === 'rolledBack') return { indexError: null, failures: [], status: 'rolledBack' }
    if(h.restoredAssets?.some(a=>restoredAssets.get(a.key)!==a.after))return {indexError:null,failures:['图片已发生变化，请先检查'],status:'partial'}
    if(h.supplemented) undoSupplement(h.supplemented)
    for (const item of h.appended ?? []) {
      const m = movies.find(m=>m.code===item.code)
      if (!m || JSON.stringify(movieVideos(m)) !== JSON.stringify(item.after))
        return {indexError:null,failures:['影片已变化，拒绝撤销'],status:'partial'}
    }
    for (const item of h.appended ?? []) {
      const m = movies.find(m=>m.code===item.code)!
      m.videos = item.before
      m.parts = item.before.length
    }
    if (h.revision) {
      const r = h.revision
      if (settings.library_root !== r.root || JSON.stringify(edited.get(r.code)) !== JSON.stringify(r.after)) return { indexError: null, failures: ['元数据发生外部变动，已拒绝撤销'], status: 'partial' }
      if(r.imageAfter && artworkImages.get(r.code)!==r.imageAfter)return {indexError:null,failures:['海报发生外部变动，已拒绝撤销'],status:'partial'}
      if(r.imageBefore)artworkImages.set(r.code,r.imageBefore);else artworkImages.delete(r.code)
      if(!r.before.artwork)artworkOriginals.delete(r.code)
      edited.set(r.code, clone(r.before))
      const movie = movies.find(m => m.code === r.code); if (movie) Object.assign(movie, clone(r.movie))
    }
    for(const asset of h.restoredAssets??[]) {
      if(asset.before!==undefined) restoredAssets.set(asset.key,asset.before)
      else restoredAssets.delete(asset.key)
    }
    for (const code of h.added) {
      const i = movies.findIndex((m) => m.code === code)
      if (i >= 0) movies.splice(i, 1)
      edited.delete(code);originalDirs.delete(code)
    }
    if (h.repaired) {
      const m = movies.find((x) => x.code === h.repaired!.code)
      if (m) { if (h.repaired.poster) m.missingPoster = true; if (h.repaired.fanart) m.missingFanart = true }
    }
    h.status = 'rolledBack'
    emitMock('library:changed', {jobId:0})
    return { indexError: null, failures: [], status: 'rolledBack' }
  },

  async libraryOverview(query) {
    const list = clone(matchingMovies(query))
    const scores = list.flatMap(m => m.score == null ? [] : [m.score])
    const result = { movies:list.length, files:list.reduce((n,m) => n + m.parts,0), bytes:list.reduce((n,m) => n + movieVideos(m).reduce((sum,file)=>sum+file.size,0),0), favorites:list.filter(m => facetValues(m).favorite.length > 0).length, averageScore:scores.length ? scores.reduce((a,b) => a+b,0)/scores.length : null, missingPoster:list.filter(m => m.missingPoster).length, missingScore:list.filter(m => m.score == null).length, missingYear:list.filter(m => m.year == null).length }
    await sleep(40)
    return result
  },
  async libraryList(q: Query): Promise<Page> {
    let list = matchingMovies(q)
    const sort = q.sort ?? 'added'
    const bytes = new Map<string, Uint8Array>()
    const binary = (a: string, b: string) => {
      if (!bytes.has(a)) bytes.set(a, new TextEncoder().encode(a))
      if (!bytes.has(b)) bytes.set(b, new TextEncoder().encode(b))
      const x = bytes.get(a)!, y = bytes.get(b)!
      for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] - y[i]
      return x.length - y.length
    }
    const nocase = (text: string) => text.replace(/[A-Z]/g, c => c.toLowerCase())
    list = [...list].sort((a, b) => {
      const av = sort === 'year' ? a.year : sort === 'score' ? a.score : 0
      const bv = sort === 'year' ? b.year : sort === 'score' ? b.score : 0
      if (av == null || bv == null) {
        if (av != bv) return av == null ? 1 : -1
      }
      const compare = sort === 'title' ? binary(nocase(a.title), nocase(b.title)) : sort === 'year' || sort === 'score' ? (bv ?? 0) - (av ?? 0) : b.addedAt - a.addedAt
      return (compare || binary(a.code, b.code)) * (q.reverse ? -1 : 1)
    })
    const off = q.offset ?? 0
    const lim = q.limit || 60
    const selected = list.slice(off, off + lim).map(m => clone(m))
    await sleep(40) // 模拟 IPC 延迟,让占位/骨架可见
    return { total: list.length, items: await Promise.all(selected.map(toCard)) }
  },

  async libraryExportCsv(query, requestId, options) {
    const jobId = begin(requestId)
    try {
      const root = settings.library_root ?? ''
      const columns = options?.columns ?? standardColumns
      if (!columns.length || new Set(columns).size !== columns.length || columns.some(k=>!(k in csvLabels))) throw '请选择不重复的 CSV 列'
      const selected = options?.codes ? new Set(options.codes) : null
      const snapshot = new Map(movies.map(m => {
        const dir = originalDirs.get(m.code) ?? `${settings.library_root ?? '/Library'}/${m.actors[0]}/${m.code}`
        return [m.code, { tags: [...m.tags].sort().join(' / '), paths: movieVideos(m).map(file => `${dir}/${file.name}`).join('\n') }]
      }))
      const page = await mockApi.libraryList({ ...query, offset: 0, limit: Math.max(1, movies.length) })
      const chunks = ['\ufeff'+columns.map(c=>csvLabels[c]).join(',')+'\r\n']
      let count=0
      for (let i=0;i<page.items.length;i++) {
        if(i%500===0) {emitMock('library:export',{jobId,root,done:i,total:page.total});await sleep(0)}
        if(job?.cancelled)throw '导出已停止'
        const m=page.items[i]
        if(selected && !selected.has(m.code))continue
        const values={...snapshot.get(m.code)!, code:m.code,title:m.title??'',year:String(m.year??''),actors:m.actors.join(' / '),
          score:m.score===null?'':(m.score/10).toFixed(1),parts:String(m.parts),favorite:m.favorite?'是':'否',
          watched:m.watched?'已看':'未看',personalRating:String(m.personalRating??'')}
        chunks.push(columns.map(c=>csvCell(values[c])).join(',')+'\r\n')
        count++
      }
      if(job?.cancelled)throw '导出已停止'
      if(selected && count!==selected.size)throw '选中的影片已变化，请重新选择'
      emitMock('library:export',{jobId,root,done:page.total,total:page.total})
      const url=URL.createObjectURL(new Blob(chunks,{type:'text/csv;charset=utf-8'}))
      const a=document.createElement('a');a.href=url;a.download='kiroku-library.csv';a.click()
      setTimeout(()=>URL.revokeObjectURL(url),1000)
      return count
    } finally { end() }
  },

  async actorImage(code, url, revisionToken, actorName) {
    const detail = await mockApi.libraryGet(code)
    const previewHasThumb = revision && revision.token === revisionToken && revision.code === code
      && revision.root === settings.library_root && JSON.stringify(revisionSettings) === JSON.stringify(settings)
      && revision.after.actors.some(actor => actor.thumb === url)
    const local=!!actorName && detail?.localActorNames?.includes(actorName) && detail.meta.actors.some(a=>a.name===actorName && (a.thumb??'')===url)
    if (!detail || (!local && !detail.meta.actors.some(actor => actor.thumb === url) && !previewHasThumb)) throw '影片中没有此头像地址'
    // Browser preview stays offline and simulates the native PNG response.
    return {bytes: Array.from(Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII='), c => c.charCodeAt(0))), mime: 'image/png'}
  },
  async libraryGet(code): Promise<MovieDetail | null> {
    const m = movies.find((x) => x.code === code)
    if (!m) return null
    const dir = movieDir(m)
    const fanart=restoredAssets.get(dir+'/fanart') ?? (m.missingFanart ? null : posterSvg(m.code, (m.hue + 20) % 360))
    const localActorNames=(edited.get(code)?.actors.map(a=>a.name)??m.actors).filter(name=>restoredAssets.has(dir+'/.actors/'+name)||hasSupplement(dir+'/.actors/'+name+'.png'))
    return {
      ...await toCard(m), localActorNames,
      meta: edited.has(code) ? clone(edited.get(code)!) : {
        code: m.code, title: m.title, original_title: m.originalTitle, plot: m.plot, release_date: m.releaseDate,
        runtime_min: m.runtime, studio: m.studio, publisher: m.publisher, series: m.series,
        actors: m.actors.map((name) => ({ name, gender: 'female' as const })),
        tags: m.tags, directors: [], scores: [{ site: 'javdb', score: m.score }], source_urls: { javdb: 'https://javdb.com/' }, provenance: { title: 'javdb', actors: 'javbus' }, locked_fields: [],
      },
      dir,
      files: movieVideos(m).map(file => ({
        mediaInfo: edited.get(code)?.media_info?.[file.name],
        path: `${dir}/${file.name}`, part:file.part, size:file.size,
      })),
      fanart, fanartVersion: await imageVersion(fanart),
    }
  },

  async artworkOpen(code,requestId) {
    const id=begin(requestId)
    try {
      const detail=await mockApi.libraryGet(code);if(!detail)throw '影片不在媒体库中'
      let bytes=artworkOriginals.get(code)
      if(!bytes){const canvas=document.createElement('canvas');canvas.width=800;canvas.height=600;const ctx=canvas.getContext('2d')!;const gradient=ctx.createLinearGradient(0,0,800,600);gradient.addColorStop(0,'#725ccb');gradient.addColorStop(1,'#efbe88');ctx.fillStyle=gradient;ctx.fillRect(0,0,800,600);ctx.fillStyle='white';ctx.font='48px sans-serif';ctx.fillText(code,80,250);bytes=canvasBytes(canvas)}
      const token=String(id),root=settings.library_root??'/Library'
      if(job?.cancelled)throw '已取消'
      openedArtwork={token,root,code,before:clone(detail.meta),settings:clone(settings),image:bytes}
      return {token,root,code,width:800,height:600,image:bytes,crop:detail.meta.artwork?.crop??null,source:detail.meta.artwork?.source_url??'浏览器预览示例原图'}
    } finally {end()}
  },
  async artworkPreview(token,root,code,crop,requestId) {
    const id=begin(requestId)
    try {
      const o=openedArtwork
      if(!o||o.token!==token||o.root!==root||o.code!==code||root!==settings.library_root||JSON.stringify(o.settings)!==JSON.stringify(settings))throw '原图媒体库或设置已变化'
      if(Object.values(crop).some(v=>!Number.isInteger(v)||v<0)||!crop.width||!crop.height||crop.x+crop.width>800||crop.y+crop.height>600)throw '裁剪框超出原图范围'
      const current=await mockApi.libraryGet(code);if(!current||JSON.stringify(current.meta)!==JSON.stringify(o.before))throw '磁盘内容已变化'
      const img=new Image();img.src=bytesUrl(o.image);await img.decode();const canvas=document.createElement('canvas');canvas.width=crop.width;canvas.height=crop.height;canvas.getContext('2d')!.drawImage(img,crop.x,crop.y,crop.width,crop.height,0,0,crop.width,crop.height)
      const after=clone(o.before);after.artwork={original:`.kiroku-original-${code}.png`,digest:`mock-${code}`,source_url:'浏览器预览示例原图',crop:clone(crop),phase:{subtitle:false,uncensored:false,cracked:false,ltx:false,leaked:false,definition:null}};after.locked_fields=[...new Set([...(after.locked_fields??[]),'poster_urls'])];after.provenance={...after.provenance,poster_urls:'manual'}
      if(job?.cancelled)throw '已取消'
      revision={token:String(id),root,code,dir:current.dir,before:clone(o.before),after,changes:[]};revisionSettings=clone(settings)
      croppedArtwork={token:String(id),image:canvas.toDataURL('image/jpeg',.92),original:o.image}
      return {revision:clone(revision),image:Array.from(atob(croppedArtwork.image.split(',')[1]),c=>c.charCodeAt(0))}
    } finally {end()}
  },
  async revisionPreview(code, patch, syncPoster = settings.badges.poster) {
    const id = begin()
    try {
      const detail = await mockApi.libraryGet(code)
      if (!detail) throw '影片不在媒体库中'
      const after = clone(detail.meta), changes: RevisionPreview['changes'] = []
      for (const [field, supplied] of Object.entries(patch)) {
        const value = field === 'actors' && Array.isArray(supplied) ? supplied.map(v => v && typeof v === 'object' ? { ...v, gender: v.gender ?? 'unknown' } : v) : supplied
        if (field === 'personal') {
          const record = value as import('../types').PersonalRecord
          if (typeof record?.watched !== 'boolean' || typeof record.note !== 'string' || [...record.note].length > 4096) throw '观看记录格式错误'
          if (record.rating !== null && (!Number.isInteger(record.rating) || record.rating < 1 || record.rating > 10)) throw '个人评分必须是 1 到 10 之间的整数'
          const before = after.personal ?? { watched: false, rating: null, note: '' }
          if (JSON.stringify(before) !== JSON.stringify(record)) changes.push({field, before, after:clone(record)})
          if (record.watched || record.note || record.rating) after.personal = clone(record)
          else delete after.personal
          continue
        }
        if (field === 'artwork_phase') {
          const p = value as import('../types').VersionPhase
          if (!p || ['subtitle','uncensored','cracked','ltx','leaked'].some(k=>typeof p[k as keyof typeof p] !== 'boolean') || (p.definition !== null && !['8K','4K','1440p','1080p','720p','480p','HD','SD'].includes(p.definition))) throw '无效版本标记'
          if (JSON.stringify(after.artwork_phase) !== JSON.stringify(p)) {
            changes.push({field,before:clone(after.artwork_phase ?? null),after:clone(p)})
            after.artwork_phase=clone(p)
            if(after.artwork)after.artwork.phase=clone(p)
            after.provenance={...after.provenance,artwork_phase:'manual'}
          }
          continue
        }
        if (!EDITABLE_FIELDS.some(f => f.key === field)) throw '不可人工编辑字段'
        if (['actors', 'tags', 'directors'].includes(field)) {
          if (!Array.isArray(value) || value.some(v => field === 'actors' ? !v || typeof v.name !== 'string' || !['female','male','unknown'].includes(v.gender ?? 'unknown') : typeof v !== 'string')) throw '列表字段格式无效'
          if (field === 'actors') {
            const existing = new Set(after.actors.map(actor => actor.thumb))
            for (const { thumb } of value) {
              if (thumb == null || existing.has(thumb)) continue
              try {
                if (typeof thumb === 'string' && ['http:', 'https:'].includes(new URL(thumb).protocol)) continue
              } catch { /* Report malformed addresses consistently with other unsupported URLs. */ }
              throw '演员头像网址必须是有效的 HTTP 或 HTTPS 地址'
            }
          }
        } else if (field === 'runtime_min') { if (value !== null && (typeof value !== 'number' || !Number.isInteger(value) || value < 0 || value > 4294967295)) throw '片长格式无效' }
        else if (value !== null && typeof value !== 'string') throw '文本字段格式无效'
        const old = after[field as keyof Metadata]
        if (JSON.stringify(old) === JSON.stringify(value)) continue
        changes.push({ field, before: clone(old), after: clone(value) })
        Object.assign(after, { [field]: clone(value) })
        if(after.name_projection)delete after.name_projection[field]
        after.locked_fields = [...new Set([...(after.locked_fields ?? []), field])]
        after.provenance = { ...after.provenance, [field]: 'manual' }
      }
      const warnings: string[] = []
      let posterPreview: number[] | undefined
      croppedArtwork = null
      if ('artwork_phase' in patch && after.artwork_phase && syncPoster) {
        const source = artworkOriginals.get(code)
        const movie = movies.find(m => m.code === code)!
        if (!source && (movie.missingPoster || after.artwork)) {
          warnings.push('缺少保留原图，海报未更新。请先通过海报裁剪保留原图，再勾选「重新写入已有版本标记」。')
        } else {
          const original = source ? bytesUrl(source) : posterSvg(code, movie.hue)
          const image = await versionPoster(original, after.artwork?.crop ?? null, after.artwork_phase, settings.badges, warnings)
          croppedArtwork = { token:String(id), image, original:source }
          posterPreview = Array.from(atob(image.split(',')[1]), c => c.charCodeAt(0))
        }
      }
      revisionSettings = clone(settings)
      revision = { token: String(id), root: settings.library_root ?? '/Library', dir: detail.dir, code, before: clone(detail.meta), after, changes, warnings, posterPreview }
      return clone(revision)
    } finally { end() }
  },
  async nfoExportPreview(codes,language,requestId){
    const id=begin(requestId)
    try{
      if(!codes.length)throw '请选择影片'
      const captured=clone(settings),items:RevisionPreview[]=[],root=settings.library_root??'/Library',token=String(id)
      for(const code of [...new Set(codes)]){
        if(job?.cancelled)throw '已取消'
        const detail=await mockApi.libraryGet(code);if(!detail)throw '影片不在媒体库中'
        const after=clone(detail.meta);after.nfo_language=language;recoverText(after)
        const changes:RevisionPreview['changes']=[]
        for(const field of EDITABLE_FIELDS.map(f=>f.key)){
          const before=projectText(detail.meta).meta[field as keyof Metadata],value=projectText(after).meta[field as keyof Metadata]
          if(JSON.stringify(before)!==JSON.stringify(value))changes.push({field,before:clone(before),after:clone(value)})
        }
        items.push({token,root,dir:detail.dir,nfoPath:detail.dir+'/'+code+'.nfo',code,before:clone(detail.meta),after,changes,warnings:projectText(after).warnings})
      }
      if(job?.cancelled)throw '已取消'
      if(JSON.stringify(settings)!==JSON.stringify(captured))throw '设置已变化，请重新预览'
      languageSettings=captured;languageBatch={token,root,items};return clone(languageBatch)
    }finally{end()}
  },
  async nfoExportApply(token,root,requestId){
    const jobId=begin(requestId)
    const p=languageBatch,captured=languageSettings;languageBatch=null;languageSettings=null
    try{
     if(!p||p.token!==token||p.root!==root||JSON.stringify(captured)!==JSON.stringify(settings))throw '预览已过期，请重新预览'
     const results:import('../types').RevisionResult[]=[],failed:string[]=[]
     for(const preview of p.items){await sleep(40);if(job?.cancelled)break
      try{const detail=await mockApi.libraryGet(preview.code);if(!detail||detail.dir!==preview.dir||JSON.stringify(detail.meta)!==JSON.stringify(preview.before))throw '预览后磁盘内容已变化'
       if(JSON.stringify(captured)!==JSON.stringify(settings))throw '设置已变化，请重新预览'
       const m=movies.find(m=>m.code===preview.code)!,journalId=`language-${Date.now()}-${jobId}-${results.length}`
       history.unshift({id:journalId,ts:Date.now(),status:'applied',itemCount:1,opCount:2,codes:[preview.code],trashed:0,pendingOperations:0,error:null,added:[],revision:{root,code:preview.code,before:clone(preview.before),after:clone(preview.after),movie:clone(m)}})
       originalDirs.set(preview.code,detail.dir);edited.set(preview.code,clone(preview.after));results.push({jobId,root,code:preview.code,journalId,error:null,indexError:null})
       emitMock('library:changed',{jobId});emitMock('nfo:export',{jobId,completed:results.length,failed:failed.length})
      }catch(e){failed.push(`${preview.code}：${e}`)}
     }
     return {jobId,results,failed,cancelled:job?.cancelled??false}
    }finally{end()}
  },
  async batchEditPreview(codes,edit,requestId) {
    const id=begin(requestId)
    editBatch=null;editSettings=null
    try {
      if(!codes.length||codes.length>200)throw '请选择 1–200 部影片'
      const captured=clone(settings),items:RevisionPreview[]=[],root=settings.library_root??'/Library',token=String(id)
      const failures: string[] = []
      if (edit.kind === 'refresh' && (!edit.fields.length || edit.fields.length > EDITABLE_FIELDS.length || edit.fields.some(k => !EDITABLE_FIELDS.some(f => f.key === k)))) throw '请选择有效的补刮字段'
      let add:string[]=[],remove:string[]=[]
      if(edit.kind==='tags'){
        const clean=(values:string[])=>{if(values.length>50||values.some(v=>!v.trim()||new TextEncoder().encode(v.trim()).length>200||/[\x00-\x1f\x7f]/.test(v.trim())))throw '标签格式无效';return [...new Set(values.map(v=>v.trim()))]}
        add=clean(edit.add);remove=clean(edit.remove)
        if(!add.length&&!remove.length||add.some(v=>remove.includes(v)))throw '请填写有效且不重叠的增删标签'
      }
      for(const code of [...new Set(codes)]) {
        if(job?.cancelled)throw '已取消'
        if (edit.kind === 'mediaInfo') {
          const detail = await mockApi.libraryGet(code)
          if (!detail?.files.length) { failures.push(`${code}：没有可分析的视频文件`); continue }
          const after = clone(detail.meta), changes: RevisionPreview['changes'] = []
          after.media_info = Object.fromEntries(detail.files.map((f,i) => [baseName(f.path), {
            size:f.size, modifiedMs:null, container:'MPEG-4', durationMs:900000, bitRate:Math.round(f.size*8/900),
            video:[{codec:'AVC', width:i ? 1280 : 1920, height:i ? 720 : 1080, fps:24, bitDepth:8, hdr:null}],
            audio:[{codec:'AAC', channels:2, sampleRate:48000, language:'en'}],
            subtitles:[{codec:'Timed Text',language:'zh'}],
          }]))
          if (JSON.stringify(after.media_info) !== JSON.stringify(detail.meta.media_info)) {
            changes.push({field:'media_info',before:Object.keys(detail.meta.media_info??{}).length,after:detail.files.length})
          }
          const warnings: string[] = []
          if (edit.exportNfo) {
            if (movies.find(m => m.code === code)?.hasStreamDetails) warnings.push('NFO 已有轨道信息，保留原内容')
            else changes.push({field:'streamdetails',before:null,after:baseName(detail.files[0].path)})
          }
          items.push({token,root,dir:detail.dir,code,before:clone(detail.meta),after,changes,warnings})
          emitMock('batch:edit', {jobId:id, completed:items.length, failed:failures.length,code})
          continue
        }
        if (edit.kind === 'refresh') {
          try {
            const detail = await mockApi.libraryGet(code)
            if (!detail) throw '影片不在媒体库中'
            const after = clone(detail.meta)
            const fields = edit.fields.filter(key => !after.locked_fields?.includes(key) && (edit.replace || !hasValue(after[key as keyof Metadata])))
            if (fields.length) await refreshFields(code, detail, after, { ...edit, fields })
            const changes: RevisionPreview['changes'] = []
            const beforeView = projectText(detail.meta).meta
            const afterView = projectText(after)
            for (const key of fields) {
              const before = beforeView[key as keyof Metadata], next = afterView.meta[key as keyof Metadata]
              if (JSON.stringify(before) !== JSON.stringify(next)) changes.push({ field: key, before, after: next })
            }
            items.push({ token, root, dir: detail.dir, code, before: clone(detail.meta), after: changes.length ? after : clone(detail.meta), changes, warnings: afterView.warnings })
          } catch (e) { failures.push(`${code}：${e}`) }
          emitMock('batch:edit', { jobId: id, completed: items.length, failed: failures.length, code })
          continue
        }
        const detail=await mockApi.libraryGet(code);if(!detail)throw '影片不在媒体库中'
        const after=clone(detail.meta),changes:RevisionPreview['changes']=[]
        if (edit.kind === 'watched') {
          const before = !!after.personal?.watched
          if (before !== edit.watched) {
            changes.push({ field:'watched', before, after:edit.watched })
            after.personal = { rating:null, note:'', ...after.personal, watched:edit.watched }
            if (!edit.watched && !after.personal.rating && !after.personal.note) delete after.personal
          }
        } else if(edit.kind==='favorite') {if(!!after.favorite!==edit.favorite){changes.push({field:'favorite',before:!!after.favorite,after:edit.favorite});after.favorite=edit.favorite}}
        else {
          const tags=after.tags.filter(v=>!remove.includes(v));for(const value of add)if(!tags.includes(value))tags.push(value)
          if(JSON.stringify(tags)!==JSON.stringify(after.tags)){changes.push({field:'tags',before:[...after.tags],after:tags});after.tags=tags;after.locked_fields=[...new Set([...(after.locked_fields??[]),'tags'])];after.provenance={...after.provenance,tags:'manual'};if(after.name_projection)delete after.name_projection.tags}
        }
        items.push({token,root,dir:detail.dir,code,before:clone(detail.meta),after,changes})
      }
      if(job?.cancelled)throw '已取消'
      if(JSON.stringify(settings)!==JSON.stringify(captured))throw '设置已变化，请重新预览'
      editSettings=captured;editBatch={token,root,items};return {token,root,failures,items:items.map(({code,changes,warnings,after})=>({code,changes:clone(changes),warnings:clone(warnings),
        ...(edit.kind === 'mediaInfo' ? {mediaInfo:clone(after.media_info)} : {})}))}
    }finally{end()}
  },
  async batchEditApply(token,root,requestId){
    const jobId=begin(requestId)
    const p=editBatch?.token===token?editBatch:null,captured=editSettings
    if(p){editBatch=null;editSettings=null}
    try{
     if(!p||p.token!==token||p.root!==root||JSON.stringify(captured)!==JSON.stringify(settings))throw '预览已过期，请重新预览'
     return await applyRevisionBatch(jobId,root,p.items,captured!)
    }finally{end()}
  },
  async actorBatchPreview(codes,findSources,requestId) {
    const jobId=begin(requestId)
    avatarBatch=null
    try {
      const cfg=settings.actor_hosting
      if(!cfg.enabled)throw '请先在设置 → 媒体服务器中启用演员头像托管'
      if(!cfg.directory||!/^https?:\/\//.test(cfg.base_url))throw '请填写头像保存目录和 HTTP(S) URL 前缀'
      if(!codes.length)throw '当前范围没有影片'
      const captured=clone(settings),root=settings.library_root??'/Library',token=String(jobId)
      const items:import('../types').ActorBatchItem[]=[],updates:RevisionPreview[]=[]
      const unique=[...new Set(codes)].sort()
      for(const code of unique){
        if(job?.cancelled)throw '已取消'
        const item={code,local:0,hosted:0,ready:0,missing:0,needsCast:false,newCast:[] as string[],warnings:[] as string[]}
        const detail=await mockApi.libraryGet(code)
        if(detail){
          const before=detail.meta,after=clone(before)
          item.needsCast=!before.actors.length
          const available=detail.localActorNames??[]
          if(findSources&&!before.locked_fields?.includes('actors')){
            const candidates=mockAvatarCandidates(before,(detail.contentType??'censored') as ContentType)
            if(item.needsCast){
              after.actors=clone(candidates.find(cast=>cast.length&&new Set(cast.map(a=>a.name)).size===cast.length)??[])
              item.newCast=after.actors.map(actor=>actor.name)
            }else{
              for(const actor of after.actors){
                if(actor.thumb||available.includes(actor.name))continue
                const matched=candidates.map(cast=>cast.filter(a=>a.name===actor.name))
                const urls=new Set(matched.flat().flatMap(a=>a.thumb?[a.thumb]:[]))
                if(matched.some(a=>a.length>1)||urls.size>1)item.warnings.push(`${actor.name}：同名或头像来源不一致，请手动核对`)
                else if(urls.size)actor.thumb=[...urls][0]
              }
            }
          }
          for(const actor of after.actors){
            const local=available.includes(actor.name)
            if(local)item.local++
            if(!actor.thumb){if(!local)item.missing++;continue}
            const hash=await crypto.subtle.digest('SHA-256', new TextEncoder().encode(actor.thumb))
            const file=Array.from(new Uint8Array(hash),b=>b.toString(16).padStart(2,'0')).join('')+'.png'
            const hosted=after.hosted_actor_images??={}
            const url=cfg.base_url.replace(/\/+$/,'')+'/'+(hosted[actor.thumb]?.file??file)
            if(hosted[actor.thumb]?.url===url){item.hosted++;continue}
            hosted[actor.thumb]={file:hosted[actor.thumb]?.file??file,url}
            item.ready++
          }
          if(item.ready||item.newCast.length)updates.push({token,root,code,dir:detail.dir,before:clone(before),after,changes:[]})
        }else item.warnings.push('影片不在媒体库中')
        items.push(item)
        emitMock('actor:preview',{jobId,done:items.length,total:unique.length})
      }
      if(job?.cancelled)throw '已取消'
      if(JSON.stringify(settings)!==JSON.stringify(captured))throw '设置已变化，请重新预览'
      if(updates.length)avatarBatch={token,root,settings:captured,items:updates}
      return {token,root,actionable:updates.length,items}
    }finally{end()}
  },
  async actorBatchApply(token,root,requestId) {
    const jobId=begin(requestId)
    const batch=avatarBatch?.token===token?avatarBatch:null
    if(batch)avatarBatch=null
    try{
      if(!batch||batch.root!==root||JSON.stringify(batch.settings)!==JSON.stringify(settings))throw '预览已过期，请重新预览'
      return await applyRevisionBatch(jobId,root,batch.items,batch.settings)
    }finally{end()}
  },
  async actorBatchDiscard(token) {
    if(avatarBatch?.token===token)avatarBatch=null
  },
  async templatePreview(directory,file) {
    return previewTemplate(directory,file)
  },
  async batchEditDiscard(token) {
    if(editBatch?.token===token){editBatch=null;editSettings=null}
  },
  async metadataSourceCandidates(code) {
    const detail=await mockApi.libraryGet(code)
    if(!detail)throw '影片不在媒体库中'
    const contentType=(detail.contentType??'censored') as keyof Settings['routes']
    const route=sourceRoute(code,contentType)
    const candidates: Record<string, import('../types').SourceCandidate[]>=Object.fromEntries(EDITABLE_FIELDS.map(f=>[f.key,[]]))
    for(const cfg of settings.sources.filter(s=>s.enabled&&route.includes(s.id))) {
      const snapshot=detail.meta.raw_sources?.[cfg.id]
      if(!snapshot||snapshot.code!==code||snapshot.content_type!==contentType||snapshot.cache_identity!==await identity(cfg.base,cfg.cookie,settings.proxy,effectiveApi(cfg)))continue
      for(const field of EDITABLE_FIELDS) {
        const value=snapshot.fields[field.key as keyof Metadata]
        if(value==null||Array.isArray(value)&&!value.length||typeof value==='string'&&!value.trim())continue
        candidates[field.key].push({source:cfg.id,value:clone(value),fetchedAt:snapshot.fetched_at})
      }
    }
    return candidates
  },
  async metadataUpdatePreview(code, update,requestId) {
    const id=begin(requestId)
    try {
      const detail=await mockApi.libraryGet(code)
      if (!detail) throw '影片不在媒体库中'
      const after=clone(detail.meta), changes: RevisionPreview['changes']=[]
      const capturedSettings=clone(settings)
      const contentType=(detail.contentType??'censored') as keyof Settings['routes']
      const route=sourceRoute(code,contentType)
      if (update.kind==='refresh' && update.url?.trim()) urlSource(update.url.trim(), route)
      const nonempty=(v: unknown) => v!=null && (Array.isArray(v) ? v.length>0 : typeof v==='string' ? v.trim().length>0 : true)
      if(update.kind==='translate'){
        if(!settings.ai.enabled)throw '请先在设置 → AI 汉化中启用并配置翻译服务'
        await sleep(900)
        if(job?.cancelled)throw '翻译已取消'
        recoverText(after)
        const text: import('../types').TextVersion = {provenance:{}}
        for(const field of ['title','plot'] as const){
          if(settings.ai[field]&&!after.locked_fields?.includes(field)&&after.text_versions?.original[field]){
            text[field]=field==='title'?'海边的旅行':'朋友们一起探索海边小镇。'
            text.provenance![field]='ai';after[field]=text[field];after.provenance={...after.provenance,[field]:'localized:zh-Hans'}
          }
        }
        if(!text.title&&!text.plot)throw '没有可翻译的日文原文'
        after.text_versions!.localized['zh-Hans']={...after.text_versions!.localized['zh-Hans'],...text}
      }else if(update.kind==='actorImages'){
        const cfg=settings.actor_hosting
        if(!cfg.enabled)throw '请先在设置 → 媒体服务器中启用演员头像托管'
        if(!cfg.directory||!/^https?:\/\//.test(cfg.base_url))throw '请填写头像保存目录和 HTTP(S) URL 前缀'
        const images:NonNullable<Metadata['hosted_actor_images']>={}
        for(const actor of after.actors){if(!actor.thumb)continue;const file='a'.repeat(64)+'.png';images[actor.thumb]={file,url:cfg.base_url.replace(/\/+$/,'')+'/'+file}}
        if(!Object.keys(images).length)throw '没有可发布的演员头像，请先更新演员来源'
        after.hosted_actor_images=images
        changes.push({field:'hosted_actor_images',before:detail.meta.hosted_actor_images??{},after:images})
      }else if(update.kind==='textVersion'){
        if(!/^[a-zA-Z]{2,8}(?:-[a-zA-Z0-9]{1,8})*$/.test(update.language))throw '语言标签须为 BCP 47，如 zh-Hans、en 或 ja'
        recoverText(after);const canonical=update.language.split('-').map((p,i)=>i===0?p.toLowerCase():p.length===4?p[0].toUpperCase()+p.slice(1).toLowerCase():p.length===2?p.toUpperCase():p.toLowerCase()).join('-');const version=after.text_versions!.localized[canonical]??={}
        for(const field of ['title','plot'] as const){const value=update.text[field];if(value!=null){version[field]=value;version.provenance={...version.provenance,[field]:'manual'};if(update.select&&!after.locked_fields?.includes(field)){after[field]=value;after.provenance={...after.provenance,[field]:`localized:${canonical}`}}}}
      }else if (update.kind==='nfoLanguage') {
        after.nfo_language=update.language
        recoverText(after)
      }else if (update.kind==='revalidateLinks') {
        if (!after.placements?.some(p=>p.mode==='symlink')) throw '没有登记的媒体链接';
        const before=clone(after.placements); after.placements=after.placements.map(p=>({...p,source_proof:'mock-revalidated'}));changes.push({field:'placements',before,after:clone(after.placements)});
      } else if (update.kind==='favorite') {
        if (!!after.favorite !== update.favorite) changes.push({ field: 'favorite', before: !!after.favorite, after: update.favorite })
        after.favorite = update.favorite
      } else if (update.kind==='lock') {
        if (!FIELDS.some(f=>f.key===update.field)) throw '未知锁定字段'
        after.locked_fields=[...new Set([...(after.locked_fields??[]).filter(f=>f!==update.field), ...(update.locked?[update.field]:[])])]
      } else if (update.kind==='source') {
        if (!EDITABLE_FIELDS.some(f=>f.key===update.field)) throw '该字段不支持来源重选'
        const snapshot=after.raw_sources?.[update.source]
        const cfg=settings.sources.find(s=>s.id===update.source && s.enabled)
        if (!snapshot || !cfg || !(await mockApi.metadataSourceCandidates(code))[update.field]?.some(candidate=>candidate.source===update.source)) throw '该字段没有这个来源的有效非空候选，请更新缓存'
        const value=snapshot.fields[update.field as keyof Metadata]
        if (!nonempty(value)) throw '该来源没有这个字段的非空候选'
        Object.assign(after,{[update.field]:clone(value)});invalidateText(after,update.field)
        after.provenance={...after.provenance,[update.field]:update.source};recoverText(after)
        if(snapshot.fields.source_url)after.source_urls={...after.source_urls,[update.source]:publicUrl(snapshot.fields.source_url)}
        else delete after.source_urls[update.source]
        if(after.name_projection)delete after.name_projection[update.field]
        after.locked_fields=(after.locked_fields??[]).filter(f=>f!==update.field)
        Object.assign(after,projectNames(after,settings.name_rules,[update.field]).metadata)
        after.locked_fields=[...new Set([...(after.locked_fields??[]),update.field])]
      } else {
        await refreshFields(code, detail, after, update)
      }
      for (const field of EDITABLE_FIELDS.map(f=>f.key)) {
        const old=projectText(detail.meta).meta[field as keyof Metadata], value=projectText(after).meta[field as keyof Metadata]
        if (JSON.stringify(old)!==JSON.stringify(value)) changes.push({field,before:clone(old),after:clone(value)})
      }
      if (job?.cancelled) throw '已取消'
      if (JSON.stringify(settings)!==JSON.stringify(capturedSettings)) throw '媒体库或设置已变化，请重新预览'
      revisionSettings=clone(capturedSettings)
      revision={token:String(id),root:settings.library_root??'/Library',dir:detail.dir,nfoPath:detail.dir+'/'+code+'.nfo',code,before:clone(detail.meta),after,changes,warnings:projectText(after).warnings}
      return clone(revision)
    } finally {end()}
  },
  async revisionSave(token, root, code) {
    const jobId = begin()
    try {
      const p = revision, expectedSettings=revisionSettings; revision = null;revisionSettings=null
      if(expectedSettings&&JSON.stringify(expectedSettings)!==JSON.stringify(settings))throw '设置已变化，预览已过期，请重新预览'
      if (!p || p.token !== token || p.root !== root || p.code !== code || root !== settings.library_root) throw '预览已过期，请重新预览'
      const detail = await mockApi.libraryGet(code)
      if (!detail || JSON.stringify(detail.meta) !== JSON.stringify(p.before)) throw '预览后磁盘内容已变化'
      const m = movies.find(m => m.code === code)!
      const journalId = `revision-${Date.now()}-${jobId}`
      history.unshift({ id: journalId, ts:Date.now(), status: 'applied', itemCount: 1, opCount: 2, codes: [code], trashed: 0, pendingOperations: 0, error: null, added: [], revision: { root, code, before: clone(p.before), after: clone(p.after), movie: clone(m), imageBefore:artworkImages.get(code), imageAfter:croppedArtwork?.token===token?croppedArtwork.image:undefined } })
      if (croppedArtwork?.token === token) {
        artworkImages.set(code, croppedArtwork.image)
        if (croppedArtwork.original) artworkOriginals.set(code, croppedArtwork.original)
        croppedArtwork = null
      }
      originalDirs.set(code, detail.dir); edited.set(code, clone(p.after))
      m.title = p.after.title ?? ''; m.plot = p.after.plot ?? ''; m.actors = p.after.actors.map(a => a.name); m.tags = [...p.after.tags]; m.studio = p.after.studio ?? ''; m.publisher = p.after.publisher ?? ''; m.series = p.after.series; m.releaseDate = p.after.release_date ?? ''; m.runtime = p.after.runtime_min ?? 0; m.favorite = !!p.after.favorite
      emitMock('library:changed', {jobId:job?.id??0})
      return { jobId, root, code, journalId, error: null, indexError: null }
    } finally { end() }
  },
  async openSourceUrl(url) {
    if (!['http:', 'https:'].includes(new URL(url).protocol)) throw '来源链接仅支持 HTTP/HTTPS'
    window.open(url, '_blank', 'noopener,noreferrer')
  },

  async packageRestorePreview(directory,rules,requestId) {
    const id=begin(requestId)
    try {
      const root=settings.library_root
      if(!root)throw '请先设置媒体库'
      return await restoreReview(root,historyGeneration,JSON.stringify(settings),String(id),directory,rules,code=>mockApi.libraryGet(code),()=>!!job?.cancelled)
    } finally {end()}
  },
  async packageRestoreApply(token,codes,requestId){
    const jobId=begin(requestId)
    try {
      const root=settings.library_root??''
      const pending=takeRestore(root,historyGeneration,JSON.stringify(settings),token,codes)
      const results:import('../types').RevisionResult[]=[], failed:string[]=[]
      for(const candidate of pending){
        if(job?.cancelled)break
        const {before,after,assets}=candidate, code=before.code
        const current=await mockApi.libraryGet(code), m=movies.find(m=>m.code===code)
        if(!current || !m || JSON.stringify(current)!==JSON.stringify(before)){failed.push(code+'：目标或资料已变化，请重新预览');continue}
        const journalId='restore-'+jobId+'-'+results.length
        const poster=assets.find(a=>a.kind==='poster')
        const extra=assets.filter(a=>a.kind!=='poster').map(a=>{
          const key=a.kind==='avatar'?before.dir+'/.actors/'+a.name:before.dir+'/fanart'
          return {key,before:restoredAssets.get(key),after:a.data}
        })
        history.unshift({id:journalId,ts:Date.now(),status:'applied',itemCount:1,opCount:2+assets.length,codes:[code],trashed:0,pendingOperations:0,error:null,added:[],restoredAssets:extra,
          revision:{root,code,before:clone(before.meta),after:clone(after),movie:clone(m),imageBefore:artworkImages.get(code),imageAfter:poster?.data}})
        originalDirs.set(code,before.dir)
        edited.set(code,clone(after))
        Object.assign(m,{title:after.title??'',plot:after.plot??'',actors:after.actors.map(a=>a.name),tags:[...after.tags],studio:after.studio??'',publisher:after.publisher??'',series:after.series,releaseDate:after.release_date??'',runtime:after.runtime_min??0,favorite:after.favorite??before.favorite})
        if(poster){artworkImages.set(code,poster.data);m.missingPoster=false}
        if(assets.some(a=>a.kind==='fanart'))m.missingFanart=false
        for(const a of extra)restoredAssets.set(a.key,a.after)
        results.push({jobId,root,code,journalId,error:null,indexError:null})
        emitMock('package:progress',{jobId,done:results.length+failed.length,total:pending.length})
      }
      if(results.length)emitMock('library:changed',{jobId})
      return {jobId,results,failed,cancelled:!!job?.cancelled}
    } finally {end()}
  },
  async supplementPreview(code,itemId,requestId) {
    const id=begin(requestId)
    try {
      if(itemId!==undefined && !scan.some(s=>s.id===itemId&&s.code?.id===code)) throw '导入列表已变化，请重新预览'
      const movie=await mockApi.libraryGet(code)
      if(!movie) throw '媒体库中没有匹配编号的影片。请先整理入库，或核对影片编号。'
      return previewSupplement(movie,settings.library_root??'',historyGeneration,String(id))
    } finally {end()}
  },
  async supplementApply(token,kinds,requestId) {
    const id=begin(requestId)
    try {
      const {code,added}=applySupplement(token,kinds,settings.library_root??'',historyGeneration)
      const movie=movies.find(m=>m.code===code)!
      const written=added.map(e=>e.path!)
      const journalId=written.length?'supplement-'+id:null
      if (journalId) {
        const poster=added.some(e=>e.kind==='poster'),fanart=added.some(e=>e.kind==='fanart')
        history.unshift({id:journalId,ts:Date.now(),status:'applied',itemCount:1,opCount:written.length,codes:[code],trashed:0,pendingOperations:0,error:null,added:[],supplemented:written,repaired:{code,poster,fanart}})
        if(poster)movie.missingPoster=false
        if(fanart)movie.missingFanart=false
        emitMock('library:changed',{jobId:id})
      }
      return {written,journalId,skipped:[],cancelled:false}
    } finally {end()}
  },
  async repairImagesStart(code) {
    const id = begin()
    const root = settings.library_root ?? '/Library'
    ;(async () => {
      await sleep(600)
      const cancelled = !!job?.cancelled
      const m = movies.find((x) => x.code === code)
      const poster = !!m?.missingPoster, fanart = !!m?.missingFanart
      const written = cancelled ? 0 : Number(poster) + Number(fanart)
      let journalId: string | null = null
      if (m && (poster || fanart)) {
        const operations: string[] = []
        if (written) {
          if (poster) operations.push(`写入海报 · ${code}`)
          if (fanart) operations.push(`写入背景图 · ${code}`)
          m.missingPoster = false; m.missingFanart = false
          emitMock('library:changed', { jobId: id })
        }
        journalId = `repair-${Date.now()}-${id}`
        history.unshift({ id: journalId, ts: Date.now(), status: cancelled ? 'partial' : 'applied',
          itemCount: written ? 1 : 0, opCount: operations.length, operations, codes: written ? [code] : [],
          trashed: 0, pendingOperations: 0, error: null, added: [], repaired: written ? { code, poster, fanart } : undefined })
      }
      end()
      emitMock('repair:done', { jobId: id, root, code, written, failed: m ? [] : [[code, '影片不在媒体库中']], cancelled, journalId, indexError: null, warnings: m && !written && !cancelled ? ['没有可补的缺失图片'] : [] })
    })()
    return id
  },

  async libraryFacets(): Promise<Facets> {
    const years = new Map<number, number>()
    const types = new Map<string, number>()
    for (const m of movies) {
      years.set(m.year, (years.get(m.year) ?? 0) + 1)
      types.set(m.contentType, (types.get(m.contentType) ?? 0) + 1)
    }
    const count = (kind: FacetKind): [string, number][] => {
      const n = new Map<string, number>()
      for (const m of movies) for (const v of facetValues(m)[kind]) n.set(v, (n.get(v) ?? 0) + 1)
      return [...n].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 300)
    }
    return {
      total: movies.length,
      years: [...years].sort((a, b) => b[0] - a[0]),
      contentTypes: [...types].sort((a, b) => b[1] - a[1]),
      tags: count('tag'), actors: count('actor'), studios: count('studio'), series: count('series'), badges: count('badge'),
      favorites: movies.filter((m) => m.favorite).length,
      resolutions: count('resolution'), videoCodecs: count('videoCodec'), audioCodecs: count('audioCodec'), subtitleTracks: count('subtitleTrack'),
    }
  },

  async libraryPruneMissing(root, automatic, requestId, _removeMissing) {
    if (root !== settings.library_root) throw '媒体库已变化，请重新刷新'
    if (job && automatic) return { root, removed: 0, skipped: true }
    begin(requestId)
    try {
      // Preview has no filesystem; all synthetic movie files remain present.
      if (job?.cancelled) throw '刷新已取消'
      return { root, removed: 0, relocated: 0, refreshed: 0, ambiguous: 0, missingCodes: [], skipped: false }
    } finally { end() }
  },

  async libraryRebuild() {
    const id = begin()
    ;(async () => {
      const total = 40
      for (let i = 1; i <= total; i++) {
        await sleep(40)
        if (job?.cancelled) break
        emitMock('library:progress', { root: settings.library_root ?? '', jobId: id, done: i, total })
      }
      const cancelled = !!job?.cancelled
      end()
      emitMock('library:rebuilt', { root: settings.library_root ?? '', error: null, jobId: id, count: movies.length, cancelled })
      emitMock('library:changed', {jobId:job?.id??0})
    })()
    return id
  },

  async libraryTrash(code, keepMedia, permanent = false) {
    const id = begin()
    try {
      await sleep(120)
      const i = movies.findIndex((m) => m.code === code)
      if (i < 0) throw '影片不在媒体库中'
      movies.splice(i, 1)
      console.info(permanent ? '[mock] permanently delete' : '[mock] trash', code, keepMedia ? 'metadata' : 'all')
      emitMock('library:changed', { jobId: id })
      return { missing: false, trashed: keepMedia ? 3 : 1 }
    } finally { end() }
  },

  async play(code, part, requestId) {
    await openMedia('play',code,part,requestId)
  },
  async openLogDir() {
    console.info('[mock] open log dir')
  },

  async reveal(code, part, requestId) {
    await openMedia('reveal',code,part,requestId)
  },

  cachedPoster: async () => null,
  posterUrl: (path, revision) => assetUrl(path, revision),
}
