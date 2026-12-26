import {expect,test} from '@playwright/test'
import {seedLibrary,overrideApi} from './helpers'
test.beforeEach(async({page})=>seedLibrary(page))
test('append is previewed then saved and undone',async({page})=>{
 await overrideApi(page,`window.testApi=api;api.pickMediaFiles=async()=>['/mock/in/ABQ-100-CD2.mp4'];`)
 await page.goto('/');await page.locator('button.pcard').first().click();const panel=page.getByLabel('影片详情',{exact:true});
 await panel.getByRole('button',{name:'追加视频或字幕',exact:true}).click();await panel.getByRole('button',{name:'选择文件',exact:true}).click();await panel.getByRole('button',{name:'预览追加',exact:true}).click();await expect(panel.getByText('保留现有元数据和海报')).toBeVisible();
 await panel.getByRole('button',{name:'确认追加',exact:true}).click();await expect(panel.getByText(/追加完成/)).toBeVisible();await panel.getByRole('button',{name:'撤销本次追加',exact:true}).click();await expect(panel.getByText('本次追加已撤销')).toBeVisible();
})
test('sources can be checked and a failed source retried',async({page})=>{
 await overrideApi(page,`api.sourcesCheck=async(ids)=>[{sourceId:'javdb',outcome:ids?.includes('javdb')
   ? {status:'ok',reason:'authenticated',httpStatus:200}
   : {status:'failed',reason:'needLogin',httpStatus:401},elapsedMs:12,checkedAt:1780000000}];`)
 await page.goto('/')
 await page.getByRole('button',{name:'设置',exact:true}).click()
 await page.getByRole('tab',{name:'数据源',exact:true}).click()
 const checks = page.getByRole('region', {name:'来源自检'})
 await checks.getByRole('button',{name:'检测已用来源',exact:true}).click()
 await expect(checks.getByText('站点要求登录，请核对 Cookie · HTTP 401')).toBeVisible()
 await checks.getByRole('button',{name:'重测 JavDB',exact:true}).click()
 await expect(checks.getByText('站点可达，已登录 · HTTP 200')).toBeVisible()
})
test('health report displays issues without starting playback',async({page})=>{
 await overrideApi(page,`window.testPlayed=false;api.play=async()=>{window.testPlayed=true};api.libraryHealth=async()=>({root:'/mock/library',scannedAt:1780000000,scanned:1,cancelled:false,issues:[{kind:'missingVideo',severity:'error',dir:'/mock/library/ABQ-100',code:'ABQ-100',path:'/mock/library/ABQ-100',message:'影片目录没有视频',action:'reveal'}]});`)
 await page.goto('/');await page.getByRole('button',{name:'媒体库工具',exact:true}).click();await page.getByRole('button',{name:'检查媒体库',exact:true}).click();await expect(page.getByText('影片目录没有视频')).toBeVisible();expect(await page.evaluate(()=>(window as any).testPlayed)).toBe(false);await page.getByRole('button',{name:'导入整理',exact:true}).click();await expect(page.getByRole('button',{name:'添加文件夹',exact:true})).toBeVisible();
})
test('maintenance requires selection and confirmation before collection',async({page})=>{
 await overrideApi(page,`window.collected=false;api.maintenancePreview=async()=>({token:'safe',root:'/mock/library',logDir:'/mock/logs',policy:{historyDays:90,logDays:90},scannedAt:1780000000,candidateBytes:12,protected:['仍被有效撤销记录引用'],candidates:[{id:'original:unused',kind:'original',paths:['/mock/library/.kiroku-original-unused.png'],bytes:12,description:'无引用旧原图'}]});api.maintenanceApply=async()=>{window.collected=true;return {removed:1,skipped:[],failed:[],cancelled:false}};`)
 await page.goto('/');await page.getByRole('button',{name:'历史',exact:true}).click();await page.getByRole('button',{name:'空间维护',exact:true}).click();await page.getByRole('button',{name:'预览空间清理',exact:true}).click();expect(await page.evaluate(()=>(window as any).collected)).toBe(false);await expect(page.getByRole('button',{name:'清理选中项',exact:true})).toBeDisabled();await page.getByRole('checkbox',{name:'选择 original:unused',exact:true}).check();await page.getByRole('button',{name:'清理选中项',exact:true}).click();await expect(page.getByRole('alertdialog')).toBeVisible();await page.getByRole('alertdialog').getByRole('button',{name:'移到废纸篓',exact:true}).click();await expect(page.getByText('已移到废纸篓：1 个文件')).toBeVisible();expect(await page.evaluate(()=>(window as any).collected)).toBe(true);
})
test('saving other settings preserves a separately saved retention policy',async({page})=>{
 await overrideApi(page,'window.testApi=api;');await page.goto('/');await page.getByRole('button',{name:'设置',exact:true}).click();await page.getByRole('tab',{name:'高级',exact:true}).click();await page.getByRole('spinbutton',{name:'历史与原图保留天数',exact:true}).fill('30');await page.getByRole('button',{name:'保存保留期',exact:true}).click();await expect.poll(()=>page.evaluate(async()=>(await (window as any).testApi.getSettings()).retention.historyDays)).toBe(30);await page.getByRole('tab',{name:'数据源',exact:true}).click();await page.getByRole('spinbutton',{name:'同站点请求间隔(秒)',exact:true}).fill('6');await page.getByRole('button',{name:/^保存更改/}).click();await expect.poll(()=>page.evaluate(async()=>(await (window as any).testApi.getSettings()).min_interval_secs)).toBe(6);expect(await page.evaluate(async()=>(await (window as any).testApi.getSettings()).retention.historyDays)).toBe(30);
})
test('changing append target and explicit video revokes prepared confirmation',async({page})=>{
 await overrideApi(page,`api.appendTargets=async()=>['/mock/library/a','/mock/library/b'];api.appendTargetVideos=async(code,dir)=>[dir+'/one.mp4',dir+'/two.mp4'];api.pickMediaFiles=async()=>['/mock/subtitle.srt'];api.appendPreview=async(code,inputs,target)=>({token:'old',root:'/mock/library',code,targetDir:target,ops:[{MoveFile:{from:inputs[0],to:target+'/subtitle.srt'}}],skipped:[],conflicts:[]});`)
 await page.goto('/');await page.locator('button.pcard').first().click();const panel=page.getByLabel('影片详情',{exact:true});await panel.getByRole('button',{name:'追加视频或字幕',exact:true}).click();await panel.getByLabel('追加目标目录',{exact:true}).selectOption('/mock/library/a');await panel.getByRole('button',{name:'选择文件',exact:true}).click();await panel.getByRole('button',{name:'预览追加',exact:true}).click();await expect(panel.getByRole('button',{name:'确认追加',exact:true})).toBeVisible();await panel.getByLabel('追加目标目录',{exact:true}).selectOption('/mock/library/b');await expect(panel.getByRole('button',{name:'确认追加',exact:true})).toHaveCount(0);await panel.getByLabel('字幕目标视频',{exact:true}).selectOption('/mock/library/b/one.mp4');await panel.getByRole('button',{name:'预览追加',exact:true}).click();await panel.getByLabel('字幕目标视频',{exact:true}).selectOption('/mock/library/b/two.mp4');await expect(panel.getByRole('button',{name:'确认追加',exact:true})).toHaveCount(0);
})
test('health repair owns early completion, cancellation, and direct detail navigation',async({page})=>{
 await overrideApi(page,`window.testApi=api;window.cancelledRepair=false;api.libraryHealth=async()=>({root:'/mock/library',scannedAt:1780000000,scanned:1,cancelled:false,issues:[{kind:'missingArtwork',severity:'warning',dir:'/mock/library/ABQ-100',code:'ABQ-100',path:'/mock/library/ABQ-100/poster.jpg',message:'缺少 poster 图片',action:'repairImages'}]});api.repairImagesStart=async()=>88;api.jobCancel=async(id)=>{window.cancelledRepair=id===88;return true};window.finishRepair=async()=>{const {emitMock}=await import('/src/lib/events.ts');emitMock('repair:done',{jobId:88,root:'/mock/library',code:'ABQ-100',written:0,failed:[['poster','下载失败']],warnings:[],cancelled:true,journalId:null,indexError:null});};`)
 await page.goto('/');await page.getByRole('button',{name:'媒体库工具',exact:true}).click();await page.getByRole('button',{name:'检查媒体库',exact:true}).click();const health=page.getByLabel('媒体库健康检查',{exact:true});await health.getByRole('button',{name:'补缺图',exact:true}).click();await health.getByRole('button',{name:'停止补图',exact:true}).click();expect(await page.evaluate(()=>(window as any).cancelledRepair)).toBe(true);await page.evaluate(()=>(window as any).finishRepair());await expect(health.getByText('下载失败')).toBeVisible();await health.getByRole('button',{name:'查看影片详情',exact:true}).click();await expect(page.getByLabel('影片详情',{exact:true}).getByText('ABQ-100',{exact:true})).toBeVisible();
})

test('duplicate verification is opt in and either file can be located from the read-only report', async ({page}) => {
  await overrideApi(page, `window.reveals = []; api.revealLibraryPath = async path => { window.reveals.push(path) }`)
  await page.goto('/')
  await page.getByRole('button',{name:'媒体库工具',exact:true}).click()
  const health = page.getByRole('region',{name:'媒体库健康检查'})
  const check = health.getByRole('checkbox',{name:'按内容检查重复视频'})
  await expect(check).not.toBeChecked()
  await health.getByRole('button',{name:'检查媒体库',exact:true}).click()
  await expect(health.getByText(/个影片目录 · /)).toBeVisible()
  await expect(health.locator('.issue').getByText(/视频内容相同/)).toHaveCount(0)
  await check.check()
  await health.getByRole('button',{name:'检查媒体库',exact:true}).click()
  await expect(health.locator('.issue').getByText(/视频内容相同/)).toBeVisible()
  await health.getByLabel('问题类型').selectOption({label:'视频内容相同'})
  await health.getByRole('button',{name:'定位视频',exact:true}).click()
  await health.getByRole('button',{name:'定位另一项',exact:true}).click()
  const paths = await page.evaluate(() => (window as any).reveals as string[])
  expect(new Set(paths).size).toBe(2)
  expect(paths.every(path=>path.endsWith('.mp4'))).toBe(true)
  await expect(health.getByRole('button',{name:/删除/})).toHaveCount(0)
})

test('multiple versions of a single part can be filtered separately from multipart movies', async ({page}) => {
  await page.goto('/')
  await page.getByRole('button',{name:'筛选',exact:true}).click()
  await page.getByRole('checkbox',{name:'仅看多版本'}).check()
  await expect(page.getByText('同号多版本：是',{exact:true})).toBeVisible()
  await expect(page.locator('button.pcard').first()).toBeVisible()
  await page.locator('button.pcard').first().click()
  const panel=page.getByLabel('影片详情',{exact:true})
  await expect(panel.getByText(/-LTX\.mp4/).first()).toBeVisible()
  await expect(panel.getByText(/-CD[12]\.mp4/)).toHaveCount(0)
})

test('an appended LTX version keeps its real file name, badges and part until rollback', async ({page}) => {
  await page.goto('/')
  const result = await page.evaluate(async () => {
    const {api} = await import('/src/lib/api.ts')
    const code = (await api.libraryList({limit:10})).items.find(m=>m.parts===1)!.code
    const selected = () => api.libraryList({text:code,filters:[
      {kind:'multiVersion',value:'yes'}, {kind:'badge',value:'ltx'}, {kind:'badge',value:'subtitle'},
    ]})
    const original = await api.libraryGet(code)
    const draft = await api.appendPreview(code,[`/mock/in/${code}-LTX-C.mkv`])
    const log = await api.appendApply(draft.token)
    const after = await api.libraryGet(code)
    const visible = await selected()
    const undo = await api.rollback(log.journalId)
    const restored = await api.libraryGet(code)
    return {code, original:original?.files, target:draft.newVersions?.[0], after:after?.files,
      visible:visible.items.map(i=>i.code), failures:undo.failures,restored:restored?.files,remaining:(await selected()).total}
  })
  expect(result.target).toMatch(/ - 中字 LTX\.mkv$/)
  expect(result.after?.[0]).toEqual(result.original?.[0])
  expect(result.after?.[1]).toMatchObject({path:result.target,part:null})
  expect(result.visible).toEqual([result.code])
  expect(result.failures).toEqual([])
  expect(result.restored).toEqual(result.original)
  expect(result.remaining).toBe(0)
})
