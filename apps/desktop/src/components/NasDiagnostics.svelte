<script lang="ts">
 import {onMount,onDestroy} from 'svelte'
 import {api} from '../lib/api'
 import {cancellableJob,type CancellableJob} from '../lib/cancellable-job'
 import type {NasStatus} from '../lib/types'
 let {alertsOnly=false}:{alertsOnly?:boolean}=$props()
 let status=$state<NasStatus|null>(null),error=$state(''),busy=$state(false)
 let alive=true,task:CancellableJob<NasStatus>|null=null
 onMount(()=>{void api.nasStatus().then(s=>{if(alive)status=s}).catch(e=>{if(alive)error=String(e)})})
 onDestroy(()=>{alive=false;void task?.cancel()})
 async function diagnose(){
  if(busy)return
  busy=true;error=''
  const job=cancellableJob(id=>api.nasDiagnose(id),e=>{if(alive)error=`停止失败，请重试：${e}`});task=job
  try{const result=await job.promise;if(alive&&!job.cancelled)status=result}
  catch(e){if(alive)error=String(e)}finally{if(alive){busy=false;task=null}}
 }
</script>
{#if status?.state==='invalid'||(!status&&error)}
 <section class="nas-check" aria-label="NAS 文件操作">
  <strong>NAS 文件操作{status?' · 配置失败':''}</strong>
  {#if status}
   <p>{status.message}</p>
   <p role="alert">媒体写入已阻止。修正设置目录的 nas-operations.json 后重启应用。</p>
  {:else}
   <p role="alert">{error}</p>
  {/if}
 </section>
{:else if !alertsOnly&&status&&status.state!=='disabled'}
 <details class="nas-check">
  <summary>NAS 文件操作</summary>
  <section aria-label="NAS 文件操作">
   <p>{status.message}</p>
   {#if status.localRoot}<p class="path">{status.localRoot} → {status.remoteRoot}</p>{/if}
   <p>检测会在映射根目录创建并清理中性临时文件，检查连接、映射、硬链接和不覆盖移动；不改动媒体。检测通过不保证所有子目录或跨卷操作可用。</p>
   <button class="btn sm" disabled={busy} onclick={diagnose}>{busy?'正在检测…':'检测 NAS 文件操作'}</button>
   {#if busy}<button class="btn sm ghost" onclick={()=>task?.cancel()}>停止检测</button>{/if}
   {#if error}<p role="alert">{error}</p>{/if}
  </section>
 </details>
{/if}
<style>
 .nas-check{padding:16px;margin:12px 0;border:1px solid var(--line);border-radius:var(--r-md);font-size:var(--fs-sm)}
 summary{cursor:pointer;font-weight:600}
 p{margin:8px 0;color:var(--text-2);overflow-wrap:anywhere}.path{font-family:monospace}button{margin-right:8px}[role=alert]{color:var(--danger)}
</style>
