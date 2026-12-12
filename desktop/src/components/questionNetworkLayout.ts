import * as THREE from 'three'
import type { QuestionNetwork } from '../backend/practiceBank'

export function layout(network: QuestionNetwork) {
  const positions = new Map<string, THREE.Vector3>()
  const subjects = network.nodes.filter(node => node.level === 1)
  const sections = network.nodes.filter(node => node.level === 2)
  const leaves = network.nodes.filter(node => node.level === 3)
  subjects.forEach((node, index) => {
    const angle = index / Math.max(1, subjects.length) * Math.PI * 2
    positions.set(node.id, new THREE.Vector3(Math.cos(angle) * 6, 0, Math.sin(angle) * 6))
  })
  sections.forEach((node, index) => {
    const parent = network.edges.find(edge => edge.kind === 'contains' && edge.to === node.id)
    const center = parent ? positions.get(parent.from) ?? new THREE.Vector3() : new THREE.Vector3()
    const angle = index / Math.max(1, sections.length) * Math.PI * 2
    positions.set(node.id, center.clone().multiplyScalar(0.55).add(new THREE.Vector3(Math.cos(angle) * 3.2, (index % 3 - 1) * 0.8, Math.sin(angle) * 3.2)))
  })
  leaves.forEach((node, index) => {
    const parent = network.edges.find(edge => edge.kind === 'contains' && edge.to === node.id)
    const center = parent ? positions.get(parent.from) ?? new THREE.Vector3() : new THREE.Vector3()
    const angle = index / Math.max(1, leaves.length) * Math.PI * 2
    positions.set(node.id, center.clone().add(new THREE.Vector3(Math.cos(angle) * 1.5, (index % 5 - 2) * 0.35, Math.sin(angle) * 1.5)))
  })
  return positions
}
