import { expect, test, type Locator } from '@playwright/test'
import { seedLibrary } from './helpers'

function buttonBoxes(buttons: Locator) {
  return buttons.evaluateAll(elements => elements.map(el => {
    const { x, y, width, height } = el.getBoundingClientRect()
    return { x, y, width, height }
  }))
}

test('detail tools are compact and language export opens without losing its draft', async ({ page }) => {
  await seedLibrary(page)
  await page.goto('/')
  await page.locator('button.pcard').first().click()
  const panel = page.getByLabel('影片详情', { exact: true })
  const tools = panel.getByRole('region', { name: '影片工具', exact: true })
  await expect(tools).toBeVisible()
  await expect(panel.getByLabel('NFO 导出语言')).not.toBeVisible()
  const buttons = tools.getByRole('button')
  await expect(buttons).toHaveCount(9)
  await expect(tools.getByRole('button', { name: /观看记录/ })).toBeVisible()
  const edit = await tools.getByRole('button', { name: '编辑元数据', exact: true }).boundingBox()
  const update = await tools.getByRole('button', { name: '更新与来源', exact: true }).boundingBox()
  expect(Math.abs(edit!.y - update!.y)).toBeLessThan(3)
  await tools.getByRole('button', { name: '语言与 NFO', exact: true }).click()
  await panel.getByLabel('NFO 导出语言').selectOption('original')
  await tools.getByRole('button', { name: '语言与 NFO', exact: true }).click()
  await tools.getByRole('button', { name: '语言与 NFO', exact: true }).click()
  await expect(panel.getByLabel('NFO 导出语言')).toHaveValue('original')
  await page.screenshot({ path: '/tmp/kiroku-detail-layout.png' })
})

test('expanded editors fit a narrow detail panel and can be cancelled', async ({ page }) => {
  await seedLibrary(page)
  await page.setViewportSize({ width: 720, height: 720 })
  await page.goto('/')
  await page.locator('button.pcard').first().click()
  const panel = page.getByLabel('影片详情', { exact: true })
  await panel.getByRole('button', { name: '编辑元数据', exact: true }).click()
  await expect(panel.getByLabel('编辑标题', { exact: true })).toBeVisible()
  expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
  await panel.getByRole('button', { name: '取消编辑', exact: true }).click()
  await expect(panel.getByRole('button', { name: '编辑元数据', exact: true })).toBeVisible()
})

test('tool buttons use equal columns and editor actions share an aligned row', async ({ page }) => {
  await seedLibrary(page)
  await page.goto('/')
  await page.locator('button.pcard').first().click()
  const panel = page.getByLabel('影片详情', { exact: true })
  const tools = panel.getByRole('region', { name: '影片工具', exact: true })
  const triggers = tools.locator('.tool-grid > section > button:first-child')
  const toolBoxes = () => buttonBoxes(triggers)

  async function expectColumns(columns: number) {
    await expect.poll(async () => new Set((await toolBoxes()).map(box => box.x)).size).toBe(columns)
    const boxes = await toolBoxes()
    expect(boxes).toHaveLength(9)
    for (const [i, box] of boxes.entries()) {
      expect(box.width).toBeCloseTo(boxes[0].width, 0)
      expect(box.height).toBeCloseTo(boxes[0].height, 0)
      expect(box.x).toBeCloseTo(boxes[i % columns].x, 0)
      expect(box.y).toBeCloseTo(boxes[i - i % columns].y, 0)
    }
  }

  await expectColumns(3)
  const editor = tools.getByLabel('人工编辑', { exact: true })
  await editor.getByRole('button', { name: '编辑元数据', exact: true }).click()
  await expect(page.getByRole('complementary', { name: '影片详情' })).toBeVisible()
  await editor.getByLabel('编辑标题', { exact: true }).fill('示例标题')
  const previewButton = editor.getByRole('button', { name: '预览差异', exact: true })
  const [previewBox, cancelBox] = await buttonBoxes(editor.locator('form .tool-actions > button'))
  expect(previewBox.y).toBeCloseTo(cancelBox.y, 0)
  expect(previewBox.width).toBeCloseTo(cancelBox.width, 0)
  expect(previewBox.height).toBeCloseTo(cancelBox.height, 0)
  await previewButton.click()
  const preview = editor.getByLabel('修订差异预览')
  const save = preview.getByRole('button', { name: '确认保存', exact: true })
  await expect(save).toBeVisible()
  const [saveBox, backBox] = await buttonBoxes(preview.locator('.tool-actions > button'))
  expect(saveBox.y).toBeCloseTo(backBox.y, 0)
  expect(saveBox.width).toBeCloseTo(backBox.width, 0)
  expect(saveBox.height).toBeCloseTo(backBox.height, 0)

  await page.setViewportSize({ width: 390, height: 780 })
  await expectColumns(2)
  await page.evaluate(() => document.documentElement.style.setProperty('--text-scale', '1.3'))
  await expectColumns(2)
  expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
})

test('metadata expands in the drawer and keeps its draft when fields reflow', async ({ page }) => {
  await seedLibrary(page)
  await page.setViewportSize({ width: 1280, height: 900 })
  await page.goto('/')
  await page.locator('button.pcard').first().click()
  const panel = page.getByRole('complementary', { name: '影片详情', exact: true })
  const tools = panel.getByRole('region', { name: '影片工具', exact: true })
  const edit = tools.getByRole('button', { name: '编辑元数据', exact: true })
  const resize = page.getByRole('separator', { name: '调整详情宽度' })
  await expect(resize).toBeVisible()
  const bounds = await panel.boundingBox()
  await edit.click()
  const title = tools.getByLabel('编辑标题', { exact: true })
  await expect(title).toBeVisible()
  expect(await panel.boundingBox()).toEqual(bounds)
  await expect(resize).toBeVisible()

  const fields = tools.getByRole('group', { name: '影片资料', exact: true })
  const date = fields.getByLabel('编辑发行日期', { exact: true })
  const length = fields.getByLabel('编辑时长', { exact: true })
  const fieldBounds = () => fields.evaluate(el => ['编辑发行日期', '编辑时长'].map(label => {
    const { x, y, width } = el.querySelector(`[aria-label="${label}"]`)!.getBoundingClientRect()
    return { x, y, width }
  }))
  const [dateBox, lengthBox] = await fieldBounds()
  expect(dateBox.y).toBeCloseTo(lengthBox.y, 0)
  expect(dateBox.width).toBeCloseTo(lengthBox.width, 0)
  expect(dateBox.x + dateBox.width).toBeLessThan(lengthBox.x)
  await title.fill('示例草稿')

  await page.setViewportSize({ width: 390, height: 780 })
  await expect.poll(async () => {
    const [first, second] = await fieldBounds()
    return first.x === second.x && first.y < second.y
  }).toBe(true)
  await expect(date).toBeVisible()
  await expect(length).toBeVisible()
  await expect(title).toHaveValue('示例草稿')
  await page.setViewportSize({ width: 1280, height: 900 })
  await expect(title).toHaveValue('示例草稿')
  await tools.getByRole('button', { name: '取消编辑', exact: true }).click()
  await expect(title).not.toBeVisible()
  expect(await panel.boundingBox()).toEqual(bounds)
})

test('detail width can be dragged, remembered, reset and clamped to the window', async ({ page }) => {
  await seedLibrary(page)
  await page.goto('/')
  await page.locator('button.pcard').first().click()
  const panel = page.getByLabel('影片详情', {exact:true})
  const handle = page.getByRole('separator', {name:'调整详情宽度'})
  await expect(handle).toBeVisible()
  const initial = (await panel.boundingBox())!.width
  const edge = (await handle.boundingBox())!
  await page.mouse.move(edge.x + edge.width / 2, 250)
  await page.mouse.down()
  await page.mouse.move(edge.x + edge.width / 2 - 220, 250, {steps:8})
  await page.mouse.up()
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(initial + 220)
  await panel.getByRole('button', {name:'关闭详情'}).click()
  await page.locator('button.pcard').first().click()
  await expect(handle).toBeVisible()
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(initial + 220)
  await handle.focus()
  await page.keyboard.press('Home')
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(360)
  await panel.getByRole('button', {name:'编辑元数据',exact:true}).click()
  await expect(panel.getByLabel('编辑标题', {exact:true})).toBeVisible()
  expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
  await panel.getByRole('button', {name:'取消编辑'}).click()
  await handle.dblclick({position:{x:6,y:250}})
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(540)
  await handle.focus()
  await page.keyboard.press('End')
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(1096)
  await page.setViewportSize({width:800,height:720})
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(736)
  await page.setViewportSize({width:390,height:720})
  await expect(handle).toHaveCount(0)
  await expect.poll(async () => (await panel.boundingBox())!.width).toBe(390)
  expect(await panel.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
})

test('movie tool triggers remain available to collapse and reopen drafts', async ({ page }) => {
  await seedLibrary(page)
  await page.goto('/')
  await page.locator('button.pcard').first().click()
  const panel = page.getByLabel('影片详情', {exact:true})
  const tools = panel.getByRole('region', {name:'影片工具',exact:true})
  for (const [name, field] of [['编辑元数据','编辑标题'], ['更新与来源','详情页地址（可选）'], ['追加视频或字幕','追加目标目录'], ['语言与 NFO','NFO 导出语言']]) {
    const trigger = tools.getByRole('button', {name,exact:true})
    await trigger.click()
    await expect(trigger).toHaveAttribute('aria-expanded', 'true')
    const input = panel.getByLabel(field,{exact:true})
    await expect(input).toBeVisible()
    if(name==='编辑元数据') await input.fill('暂存标题')
    if(name==='更新与来源') await input.fill('https://example.invalid/draft')
    await expect(trigger).toBeEnabled()
    await trigger.click()
    await expect(trigger).toHaveAttribute('aria-expanded', 'false')
    await expect(input).not.toBeVisible()
    await trigger.click()
    await expect(input).toBeVisible()
    if(name==='编辑元数据') await expect(input).toHaveValue('暂存标题')
    if(name==='更新与来源') await expect(input).toHaveValue('https://example.invalid/draft')
    await trigger.click()
  }
  await expect(panel.getByRole('button', {name:'下一部影片',exact:true})).toBeEnabled()
  await panel.getByRole('button', {name:'下一部影片',exact:true}).click()
  for (const name of ['编辑元数据','更新与来源','追加视频或字幕','语言与 NFO']) {
    await expect(tools.getByRole('button', {name,exact:true})).toHaveAttribute('aria-expanded','false')
  }
  await tools.getByRole('button', {name:'编辑元数据',exact:true}).click()
  await expect(panel.getByLabel('编辑标题',{exact:true})).not.toHaveValue('暂存标题')
})


test('remembered large detail width never hides its poster behind navigation',async({page})=>{
 await seedLibrary(page)
 await page.addInitScript(()=>localStorage.setItem('kiroku.detail-width','1800'))
 await page.emulateMedia({reducedMotion:'no-preference'})
 await page.setViewportSize({width:960,height:720})
 await page.goto('/')
 await page.locator('button.pcard').first().click()
 const panel=page.getByLabel('影片详情',{exact:true})
 await expect(page.getByRole('separator',{name:'调整详情宽度'})).toBeVisible()
 for(const width of [960,800,1440,720,390]){
  await page.setViewportSize({width,height:720})
  await expect.poll(()=>panel.evaluate(el=>{
   const r=el.getBoundingClientRect(), nav=document.querySelector('[aria-label="主导航"]')!.getBoundingClientRect()
   return r.left >= (innerWidth>720?nav.right:0)-1 && r.right<=innerWidth+1 && el.scrollWidth<=el.clientWidth+1
  })).toBe(true)
  const poster=panel.getByRole('button',{name:'重新裁剪海报'})
  await poster.scrollIntoViewIfNeeded()
  await expect.poll(()=>poster.evaluate(el=>{
   const r=el.getBoundingClientRect();return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))
  })).toBe(true)
 }
})

test('stacked tool labels stay in place and every disclosure opens below all labels',async({page})=>{
 await seedLibrary(page);await page.setViewportSize({width:800,height:720});await page.goto('/');await page.locator('button.pcard').first().click()
 const panel=page.getByLabel('影片详情',{exact:true})
 const tools=panel.getByRole('region',{name:'影片工具',exact:true})
 const triggers=tools.locator('.tool-grid > section > button:first-child')
 const positions=()=>triggers.evaluateAll(els=>els.map(el=>{const r=el.getBoundingClientRect(),p=el.closest('.toolbox')!.getBoundingClientRect();return {x:r.x-p.x,y:r.y-p.y}}))
 await expect(page.getByRole('separator',{name:'调整详情宽度'})).toBeVisible()
 const closedLayout = await positions()
 const bounds = await panel.boundingBox()
 for(const name of ['编辑元数据','更新与来源','追加视频或字幕','演员头像','语言与 NFO']){
  const button=tools.getByRole('button',{name,exact:true})
  await button.click();await expect(button).toHaveAttribute('aria-expanded','true')
  await expect.poll(positions).toEqual(closedLayout)
  expect(await panel.boundingBox()).toEqual(bounds)
  const content=tools.locator('.tool-content:visible')
  await expect(content).toHaveCount(1)
  const lowest=await triggers.evaluateAll(els=>Math.max(...els.map(el=>el.getBoundingClientRect().bottom)))
  expect((await content.boundingBox())!.y).toBeGreaterThanOrEqual(lowest)
  await button.click();await expect(button).toHaveAttribute('aria-expanded','false')
  await expect(content).toHaveCount(0)
 }
})
