import type { CollectionNamespace } from './client'

export type SnapshotVersions = Record<CollectionNamespace | 'drafts', number>

export const snapshotCollectionNamespaces: readonly CollectionNamespace[] = ['tasks', 'notes', 'resources', 'projects', 'preferences']

export function changedSnapshotNamespaces(current: SnapshotVersions, next: SnapshotVersions) {
  return snapshotCollectionNamespaces.filter(namespace => current[namespace] !== next[namespace])
}

export function sameSnapshotVersions(left: SnapshotVersions, right: SnapshotVersions) {
  return snapshotCollectionNamespaces.every(namespace => left[namespace] === right[namespace]) && left.drafts === right.drafts
}
