const REFERENCE_HEIGHT_M = 1.35

export function qingqueModelScale(heightM: number, sourceHeightM: number) {
  if (!Number.isFinite(heightM) || !Number.isFinite(sourceHeightM) || heightM <= 0 || sourceHeightM <= 0) {
    throw new Error('模型接入高度必须是正数')
  }
  return heightM / sourceHeightM
}

export function qingqueViewMetrics(heightM: number) {
  const unit = qingqueModelScale(heightM, REFERENCE_HEIGHT_M)
  return {
    cameraPosition: [2.3 * unit, 1.55 * unit, 3.1 * unit] as const,
    targetY: 0.68 * unit,
    near: 0.01 * unit,
    far: 100 * unit,
    minDistance: 1.1 * unit,
    maxDistance: 10 * unit,
    lodDistances: [0, 4.4 * unit, 7.5 * unit] as const,
    gridSize: 4 * unit,
  }
}
