import type { BadgeCfg, BadgeKind, Corner, CropBox, VersionPhase } from '../types'

const stamps = import.meta.glob<string>('../../../../../crates/kiroku-core/assets/watermarks/*.png', {
  eager: true, query: '?url', import: 'default',
})

async function decode(src: string) {
  const image = new Image()
  image.src = src
  await image.decode()
  return image
}

// Render from the original mock artwork on every edit, including removals.
export async function versionPoster(original: string, crop: CropBox | null, phase: VersionPhase, badges: BadgeCfg, warnings: string[]) {
  const image = await decode(original)
  const area = crop ?? { x: 0, y: 0, width: 309, height: 438 }
  const canvas = document.createElement('canvas')
  canvas.width = area.width
  canvas.height = area.height
  const ctx = canvas.getContext('2d')!
  if (crop) ctx.drawImage(image, crop.x, crop.y, crop.width, crop.height, 0, 0, area.width, area.height)
  else ctx.drawImage(image, 0, 0, area.width, area.height)
  const offset: Record<Corner, number> = { top_left: 0, top_right: 0, bottom_left: 0, bottom_right: 0 }
  const h = Math.max(16, Math.round(area.height * Math.min(.25, Math.max(.03, badges.scale))))
  const pad = Math.max(4, Math.floor(h / 8))
  const kinds: BadgeKind[] = ['subtitle', 'uncensored', 'cracked', 'ltx', 'leaked', 'definition']
  for (const kind of kinds) {
    if (!phase[kind] || (kind === 'leaked' && phase.cracked)) continue
    const stem = kind === 'definition' ? phase.definition!.toLowerCase() : kind
    const corner = badges.corners[kind]
    if (!corner) {
      warnings.push(stem.toUpperCase() + ' 角标已设为不显示。可在「设置 → 封面角标」调整位置。')
      continue
    }
    const src = stamps['../../../../../crates/kiroku-core/assets/watermarks/' + stem + '.png']
    if (!src) continue
    const stamp = await decode(src)
    const w = Math.round(h * stamp.naturalWidth / stamp.naturalHeight)
    const x = corner.endsWith('right') ? area.width - pad - w : pad
    const y = corner.startsWith('bottom') ? area.height - pad - offset[corner] - h : pad + offset[corner]
    ctx.drawImage(stamp, x, y, w, h)
    offset[corner] += h + Math.max(4, Math.floor(h / 10))
  }
  return canvas.toDataURL('image/jpeg', .92)
}
