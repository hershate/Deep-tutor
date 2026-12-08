import qingqueCovers from '../assets/qingque/covers.json'
import yinhuCovers from '../assets/yinhu/covers.json'

type CoverManifest = {
  pets: Record<string, string>
  skills: Record<string, string>
}

const manifests: Record<string, CoverManifest> = {
  qingque: qingqueCovers,
  yinhu: yinhuCovers,
}

const urls = import.meta.glob('../assets/{qingque,yinhu}/previews/{pets,skills}/*.png', {
  eager: true,
  query: '?url',
  import: 'default',
}) as Record<string, string>

export function modelCoverFor(resourceId: string): string | null {
  for (const [family, manifest] of Object.entries(manifests)) {
    const relative = manifest.pets[resourceId] ?? manifest.skills[resourceId]
    if (!relative) continue
    const url = urls[`../assets/${family}/previews/${relative}`]
    if (!url) throw new Error(`模型封面未接入：${resourceId}`)
    return url
  }
  return null
}
