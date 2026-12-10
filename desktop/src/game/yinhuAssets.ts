import manifest from '../assets/yinhu/manifest.json'
import type { QingquePet as PetModel } from './qingqueAssets'

const urls = import.meta.glob('../assets/yinhu/{pets,skills}/*.glb', {
  eager: true,
  query: '?url',
  import: 'default',
}) as Record<string, string>

function assetUrl(sourcePath: string): string {
  const [directory, file] = sourcePath.split('/')
  const targetDirectory = directory === '宠物' ? 'pets' : directory === '技能' ? 'skills' : ''
  if (!targetDirectory || !file) throw new Error(`银狐资源路径无效：${sourcePath}`)
  const key = `../assets/yinhu/${targetDirectory}/${file}`
  const url = urls[key]
  if (!url) throw new Error(`银狐资源未接入：${key}`)
  return url
}

export const yinhuPets: PetModel[] = manifest.pets.map(pet => ({
  ...pet,
  stage_id: pet.stage_id as PetModel['stage_id'],
  lods: pet.lods.map(lod => ({ ...lod, lod: lod.lod as 0 | 1 | 2, url: assetUrl(lod.path) })),
}))

export const yinhuSkills = manifest.skills.map(skill => ({
  ...skill,
  url: assetUrl(skill.path),
}))

export function yinhuPetFor(line: string, level: number, career: string | null): PetModel | null {
  if (line !== 'math') return null
  const stage = career ? 'tongda' : level >= 30 ? 'jingjin' : 'mengqi'
  return yinhuPets.find(pet => pet.stage_id === stage) ?? null
}
