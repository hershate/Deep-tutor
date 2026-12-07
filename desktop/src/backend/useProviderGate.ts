import { useCallback, useEffect, useRef, useState } from 'react'
import { backend, backendErrorMessage, onBackendEvent, reportBackendError } from './client'
import type { ProviderProfile } from './client'
import { hasUsableProvider } from './providerGate'

export type ProviderGate = ReturnType<typeof useProviderGate>

export function useProviderGate(enabled = true) {
  const [profiles, setProfiles] = useState<ProviderProfile[]>([])
  const [activeId, setActiveId] = useState<string | null>(null)
  const [loading, setLoading] = useState(enabled)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState('')
  const sequence = useRef(0)

  const refresh = useCallback(async () => {
    if (!enabled) { setLoading(false); return }
    const ticket = ++sequence.current
    try {
      const [items, active] = await Promise.all([backend.listProviderProfiles(), backend.getActiveProvider()])
      if (ticket !== sequence.current) return
      setProfiles(items)
      setActiveId(active)
      setError('')
    } catch (cause) {
      if (ticket === sequence.current) setError(backendErrorMessage(cause))
    } finally {
      if (ticket === sequence.current) setLoading(false)
    }
  }, [enabled])

  useEffect(() => {
    if (!enabled) { setLoading(false); return }
    void refresh()
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && (event.kind === 'security.session_started' || ['provider.profile_saved', 'provider.active_changed', 'provider.deleted', 'provider.routing_saved'].includes(event.kind))) void refresh()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [enabled, refresh])

  const switchProvider = useCallback(async (id: string) => {
    setBusy(`provider-${id}`)
    setError('')
    try {
      await backend.setActiveProvider(id)
      await refresh()
      return true
    } catch (cause) {
      setError(backendErrorMessage(cause))
      return false
    } finally { setBusy('') }
  }, [refresh])

  const switchModel = useCallback(async (profile: ProviderProfile, defaultModel: string) => {
    if (!profile.models.includes(defaultModel) || profile.defaultModel === defaultModel) return true
    setBusy(`model-${profile.id}`)
    setError('')
    try {
      await backend.upsertProviderProfile({
        id: profile.id,
        name: profile.name,
        preset: profile.preset,
        kind: profile.kind,
        protocol: profile.protocol,
        baseUrl: profile.baseUrl,
        models: profile.models,
        defaultModel,
        enabled: profile.enabled,
        note: profile.note,
      })
      await refresh()
      return true
    } catch (cause) {
      setError(backendErrorMessage(cause))
      return false
    } finally { setBusy('') }
  }, [refresh])

  return {
    profiles,
    activeId,
    loading,
    error,
    busy,
    ready: enabled && hasUsableProvider(profiles),
    refresh,
    switchProvider,
    switchModel,
  }
}
