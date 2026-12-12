import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import * as THREE from 'three'
import QuestionNetwork from '../src/components/QuestionNetwork'
import type { QuestionNetwork as NetworkFixture } from '../src/backend/practiceBank'

declare global {
  interface Window {
    __disposeCounts: Record<'geometry' | 'material' | 'texture', number>
    __networkFixture: NetworkFixture
  }
}

Object.assign(window, { __disposeCounts: { geometry: 0, material: 0, texture: 0 } })
for (const [key, type] of [['geometry', THREE.BufferGeometry], ['material', THREE.Material], ['texture', THREE.Texture]] as const) {
  const dispose = type.prototype.dispose
  type.prototype.dispose = function (...args) {
    window.__disposeCounts[key] += 1
    return dispose.apply(this, args)
  }
}

let setFixtureNonce = (_update: (value: number) => number) => {}
function Smoke() {
  const [nonce, setNonce] = useState(0)
  setFixtureNonce = setNonce
  return <QuestionNetwork target={{ questionId: 1, nonce }} onTargetConsumed={() => {
    Object.assign(window, { __appliedNodes: window.__networkFixture.nodes.length })
  }} />
}

const root = createRoot(document.getElementById('root')!)
root.render(<Smoke />)
Object.assign(window, {
  __smokeSetFixture: (fixture: NetworkFixture) => {
    window.__networkFixture = fixture
    setFixtureNonce(value => value + 1)
  },
  __smokeUnmount: () => root.unmount(),
})
