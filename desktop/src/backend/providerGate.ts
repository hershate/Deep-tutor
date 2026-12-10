import type { ProviderProfile } from './client'

export function isUsableProvider(profile: ProviderProfile): boolean {
  return profile.enabled && Boolean(profile.name.trim() && profile.baseUrl.trim() && profile.defaultModel.trim())
}

export function hasUsableProvider(profiles: ProviderProfile[]): boolean {
  return profiles.some(isUsableProvider)
}
