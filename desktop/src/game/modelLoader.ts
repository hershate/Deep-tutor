import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js'

type ModelMetadata = {
  nodes?: Array<{ extras?: Record<string, unknown> }>
}

export function normalizeModelMetadata(json: ModelMetadata) {
  for (const node of json.nodes ?? []) {
    if (typeof node.extras?.pivot === 'string') {
      node.extras.pivot_name = node.extras.pivot
      delete node.extras.pivot
    }
  }
}

export function createModelLoader() {
  return new GLTFLoader().register(parser => ({
    name: 'DEEP_TUTOR_MODEL_METADATA',
    async beforeRoot() {
      normalizeModelMetadata(parser.json)
    },
  }))
}
