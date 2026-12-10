import manifest from '../assets/qingque/manifest.json'

const urls = import.meta.glob('../assets/qingque/{pets,skills}/*.glb', {
  eager: true,
  query: '?url',
  import: 'default',
}) as Record<string, string>

function assetUrl(sourcePath: string): string {
  const [directory, file] = sourcePath.split('/')
  const targetDirectory = directory === '宠物' ? 'pets' : directory === '技能' ? 'skills' : ''
  if (!targetDirectory || !file) throw new Error(`青雀资源路径无效：${sourcePath}`)
  const key = `../assets/qingque/${targetDirectory}/${file}`
  const url = urls[key]
  if (!url) throw new Error(`青雀资源未接入：${key}`)
  return url
}

export type QingqueLod = {
  lod: 0 | 1 | 2
  root_node: string
  geometry_ratio: number
  triangles: number
  bytes: number
  bounds_gltf_m: { min: number[]; max: number[] }
  url: string
}

export type QingquePet = {
  resource_id: string
  stage_id: 'mengqi' | 'jingjin' | 'tongda'
  display_name: string
  height_m: number
  rigged: boolean
  animations: string[]
  lods: QingqueLod[]
}

export const qingquePets: QingquePet[] = manifest.pets.map(pet => ({
  ...pet,
  stage_id: pet.stage_id as QingquePet['stage_id'],
  lods: pet.lods.map(lod => ({ ...lod, lod: lod.lod as 0 | 1 | 2, url: assetUrl(lod.path) })),
}))

export const qingqueSkills = manifest.skills.map(skill => ({
  ...skill,
  url: assetUrl(skill.path),
}))

export function qingquePetFor(line: string, level: number, career: string | null): QingquePet | null {
  if (line !== 'chinese') return null
  const stage = career ? 'tongda' : level >= 30 ? 'jingjin' : 'mengqi'
  return qingquePets.find(pet => pet.stage_id === stage) ?? null
}

export function qingqueSkillById(resourceId: string) {
  return qingqueSkills.find(skill => skill.resource_id === resourceId) ?? null
}

export { manifest as qingqueManifest }
