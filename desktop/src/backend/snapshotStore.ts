import { useSyncExternalStore } from 'react'
import type { AppSnapshot } from './client'

export const emptySnapshot: AppSnapshot = {
  tasks: [], notes: [], resources: [], projects: [],
  preferences: { proactive: true, hintsOnly: true, notifications: true, weeklyReport: true, highContrast: false, reducedMotion: false, largeText: false, gameUIEnabled: false, proactiveGeneration: false, theme: 'light' },
  versions: { tasks: 0, notes: 0, resources: 0, projects: 0, preferences: 0, drafts: 0 },
  lastEventId: 0,
  workspaceId: 0,
}

class SnapshotStore {
  current: AppSnapshot = emptySnapshot
  private listeners = new Set<() => void>()

  subscribe = (listener: () => void) => {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }

  set(next: AppSnapshot) {
    if (this.current === next) return
    this.current = next
    this.listeners.forEach(listener => listener())
  }
}

export const snapshotStore = new SnapshotStore()

export function useSnapshotSlice<K extends keyof AppSnapshot>(key: K): AppSnapshot[K] {
  return useSyncExternalStore(
    snapshotStore.subscribe,
    () => snapshotStore.current[key],
    () => snapshotStore.current[key],
  )
}
