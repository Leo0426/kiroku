<script lang="ts">
  import type { MediaInfo } from '../lib/types'
  import { fmtDuration } from '../lib/format'
  let { info }: { info: MediaInfo } = $props()
  const join = (items: (string | null | undefined)[]) => items.filter(Boolean).join(' · ')
</script>

<div class="tracks">
  <span>{join([info.container, info.durationMs && fmtDuration(info.durationMs / 1000) || null, info.bitRate ? (info.bitRate / 1e6).toFixed(2) + ' Mb/s' : null])}</span>
  {#each info.video as v}
    <span>视频　{join([v.width + '×' + v.height, v.codec, v.fps ? v.fps + ' fps' : null, v.bitDepth ? v.bitDepth + ' 位' : null, v.hdr])}</span>
  {/each}
  {#each info.audio as a, i}
    <span>音轨 {i + 1}　{join([a.codec, a.language, a.channels ? a.channels + ' 声道' : null, a.sampleRate ? a.sampleRate / 1000 + ' kHz' : null])}</span>
  {/each}
  {#each info.subtitles as t, i}
    <span>内嵌字幕 {i + 1}　{join([t.codec, t.language || '语言未知'])}</span>
  {/each}
</div>

<style>
  .tracks { display:grid; gap:3px; font-variant-numeric:tabular-nums; font-size:var(--fs-sm); color:var(--text-2); overflow-wrap:anywhere; }
</style>
