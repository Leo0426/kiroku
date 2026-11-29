import { expect, test } from '@playwright/test'
import { overrideApi } from './helpers'

test('library tools preview, publish, and undo a batch of actor avatars', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('kiroku-mock-settings-v2', JSON.stringify({
    library_root: '/mock/library',
    actor_hosting: { enabled: true, directory: '/mock/avatars', base_url: 'https://nas.example.test/avatars/' },
  })))
  await overrideApi(page, `
    const listMoviesForAvatar = api.libraryList.bind(api);
    api.libraryList = query => listMoviesForAvatar({...query,text:'ABQ-100'});
    const getMovieForAvatar = api.libraryGet.bind(api);
    api.libraryGet = async code => {
      const movie = await getMovieForAvatar(code);
      if (code === 'ABQ-100' && movie && movie.meta.actors.every(a => a.name !== '示例演员')) {
        movie.meta.actors = [{name: '示例演员', gender: 'unknown', thumb: 'https://images.example.test/avatar.png'}];
      }
      return movie;
    };
  `)
  await page.goto('/')
  await page.getByRole('button', { name: '媒体库工具', exact: true }).click()
  await page.getByRole('button', { name: '批量补演员头像', exact: true }).click()
  const panel = page.getByRole('region', { name: '批量补演员头像', exact: true })
  await panel.getByLabel('头像 影片范围').selectOption('selection')
  await panel.getByRole('checkbox', { name: '头像 ABQ-100', exact: true }).check()
  await panel.getByRole('button', { name: '预览补头像', exact: true }).click()
  await expect(panel).toContainText('将写回 1 部影片')
  await panel.getByRole('button', { name: '确认批量补头像', exact: true }).click()
  await expect(panel).toContainText('已保存 1 部影片')
  await panel.getByRole('button', { name: '撤销本批头像更新', exact: true }).click()
  await expect(panel).toContainText('已撤销本批头像更新')
})
