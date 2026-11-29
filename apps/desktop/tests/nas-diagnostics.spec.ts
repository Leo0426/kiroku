import {expect,test} from '@playwright/test'
import {seedLibrary,overrideApi} from './helpers'

test('NAS diagnostics stay hidden before and after loading an unconfigured installation', async ({page}) => {
 await seedLibrary(page)
 await overrideApi(page,`api.nasStatus=()=>new Promise(resolve=>{window.resolveNasStatus=resolve});`)
 await page.goto('/')
 const nav=page.getByRole('navigation',{name:'主导航'})
 const nas=page.getByText(/^NAS 文件操作(?: ·|$)/)
 await nav.getByRole('button',{name:'导入整理',exact:true}).click()
 await expect.poll(()=>page.evaluate(()=>typeof (window as any).resolveNasStatus)).toBe('function')
 await expect(nas).toHaveCount(0)
 await page.evaluate(()=>{
  (window as any).resolveNasStatus({state:'disabled',message:'未配置 NAS SSH',localRoot:null,remoteRoot:null})
  delete (window as any).resolveNasStatus
 })
 await expect(nas).toHaveCount(0)
 await nav.getByRole('button',{name:'设置',exact:true}).click()
 await page.locator('[data-tab="organize"]').click()
 await expect.poll(()=>page.evaluate(()=>typeof (window as any).resolveNasStatus)).toBe('function')
 await expect(nas).toHaveCount(0)
 await page.evaluate(()=>(window as any).resolveNasStatus({
  state:'disabled',message:'未配置 NAS SSH',localRoot:null,remoteRoot:null
 }))
 await expect(nas).toHaveCount(0)
})

test('invalid NAS opt-in is visible before importing and never offers a probe',async({page})=>{
 await seedLibrary(page)
 await overrideApi(page,`api.nasStatus=async()=>({state:'invalid',message:'NAS 配置文件格式无效',localRoot:null,remoteRoot:null});`)
 await page.goto('/')
 await page.getByRole('navigation',{name:'主导航'}).getByRole('button',{name:'导入整理',exact:true}).click()
 const region=page.getByRole('region',{name:'NAS 文件操作'})
 await expect(region).toContainText('媒体写入已阻止')
 await expect(region).toContainText('nas-operations.json')
 await expect(region.getByRole('button',{name:'检测 NAS 文件操作'})).toHaveCount(0)
})

test('explicit NAS probe explains temporary writes and shows the result',async({page})=>{
 await seedLibrary(page)
 await overrideApi(page,`window.probes=0;api.nasStatus=async()=>({state:'unverified',message:'等待核验',localRoot:'/mock/mount',remoteRoot:'/media'});api.nasDiagnose=async()=>{window.probes++;return {state:'verified',message:'NAS 映射已核验',localRoot:'/mock/mount',remoteRoot:'/media'}};`)
 await page.goto('/')
 await page.getByRole('navigation',{name:'主导航'}).getByRole('button',{name:'设置',exact:true}).click()
 await page.locator('[data-tab="organize"]').click()
 const region=page.getByRole('region',{name:'NAS 文件操作'})
 const disclosure=page.locator('summary').getByText('NAS 文件操作',{exact:true})
 await expect(disclosure).toBeVisible()
 await expect(region).toBeHidden()
 await disclosure.click()
 await expect(region).toContainText('中性临时文件')
 expect(await page.evaluate(()=>(window as any).probes)).toBe(0)
 await region.getByRole('button',{name:'检测 NAS 文件操作'}).click()
 await expect(region).toContainText('映射已核验')
 expect(await page.evaluate(()=>(window as any).probes)).toBe(1)
 await page.getByRole('navigation',{name:'主导航'}).getByRole('button',{name:'导入整理',exact:true}).click()
 await expect(region).toHaveCount(0)
})
