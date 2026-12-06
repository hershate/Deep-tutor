import { useCallback, useEffect, useRef, useState } from 'react'
import { CircleAlert, LoaderCircle, RefreshCw, Sparkles } from '../components/icons'
import { Badge, Button, SectionHeader } from '../components/UI'
import { backendErrorMessage, reportBackendError } from '../backend/client'
import { localId } from '../ids'
import {
  gameBackend,
  type GachaHistoryEntry,
  type InventoryItem,
  type ShopView,
} from '../backend/game'

/** 祈愿与商店：能量驱动的抽卡（概率公示见下方文案）与制式装备直购。 */
const starLabel = (stars: number) => '★'.repeat(Math.max(1, Math.min(5, stars)))

export default function GachaShop({ notify }: { notify: (message: string) => void }) {
  const [inventory, setInventory] = useState<InventoryItem[] | null>(null)
  const [history, setHistory] = useState<GachaHistoryEntry[] | null>(null)
  const [shop, setShop] = useState<ShopView | null>(null)
  const [loadError, setLoadError] = useState('')
  const [busy, setBusy] = useState('')
  const disposed = useRef(false)

  const loadAll = useCallback(async () => {
    const [inventory, history, shop] = await Promise.all([
      gameBackend.listInventory(),
      gameBackend.listGachaHistory(),
      gameBackend.getShop(),
    ])
    if (disposed.current) return
    setInventory(inventory)
    setHistory(history)
    setShop(shop)
  }, [])

  useEffect(() => {
    void loadAll().catch(error => { if (!disposed.current) { setLoadError(backendErrorMessage(error)); reportBackendError(error) } })
    return () => { disposed.current = true }
  }, [loadAll])

  const withBusy = (tag: string, action: () => Promise<unknown>, done?: string) => {
    if (busy) return
    setBusy(tag)
    void action()
      .then(() => { if (done) notify(done); return loadAll() })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const pull = (pool: 'standard' | 'banner', pulls: 1 | 10) =>
    withBusy(`pull-${pool}-${pulls}`, () => gameBackend.gachaPull(pool, pulls, localId()), '祈愿完成，结果见抽卡历史')

  return <div className="page gacha-page">
    <div className="page-heading"><div><h1><Sparkles size={22} /> 祈愿与商店</h1><p>能量只能来自真实学习：刷题、打卡、专注与秘境。无任何充值入口。</p></div><Button variant="ghost" onClick={() => void loadAll().catch(reportBackendError)}><RefreshCw size={15} />刷新</Button></div>
    {loadError && <div className="form-error" role="alert"><CircleAlert size={16} />{loadError}</div>}
    {!inventory && !loadError && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取…</div>}
    {inventory && shop && <>
      <section className="surface gacha-section">
        <SectionHeader title="祈愿" description="常驻池与限定池共享同一目录；5★ 基础 0.6%、90 抽硬保底、74 抽起软保底，4★ 10 抽保底，大小保底 50/50；限定池歪卡积命定值，满 2 必中 UP。" action={<Badge tone="green">能量 {shop.balanceVitality}</Badge>} />
        <div className="pet-actions">
          <Button disabled={busy !== '' || shop.balanceVitality < 100} onClick={() => pull('standard', 1)}>常驻单抽（100 能量）</Button>
          <Button disabled={busy !== '' || shop.balanceVitality < 900} onClick={() => pull('standard', 10)}>常驻十连（900 能量）</Button>
          <Button variant="secondary" disabled={busy !== '' || shop.balanceVitality < 100} onClick={() => pull('banner', 1)}>限定单抽（100 能量）</Button>
          <Button variant="secondary" disabled={busy !== '' || shop.balanceVitality < 900} onClick={() => pull('banner', 10)}>限定十连（900 能量）</Button>
        </div>
        <p className="form-help">概率公示：5★ 基础 0.6%（综合 1.6%，90 抽内必出，74 抽起每抽提升）；4★ 基础 5.1%（综合 13%，10 抽内必出）。限定池 UP 综合 50%：歪后下一个 5★ 必为 UP；命定值满 2 必中定轨。所有随机结果由本地种子生成，逐抽落库可复现审计。</p>
      </section>
      <section className="surface">
        <SectionHeader title="商店 · 制式装备" description="能量直购；4★ 与 5★ 仅可通过祈愿与秘境获得。" />
        <div className="pet-actions">{shop.entries.map(entry => <Button key={entry.itemId} variant="secondary" size="sm" disabled={busy !== '' || shop.balanceVitality < entry.cost} onClick={() => withBusy(`buy-${entry.itemId}`, () => gameBackend.buyEquipment(entry.itemId, localId()), `已购入 ${entry.name}`)}>{entry.name}（{starLabel(entry.stars)} · {entry.cost} 能量）</Button>)}</div>
      </section>
      <section className="surface">
        <SectionHeader title="装备背包" description="点击切换携带状态；最多同时携带 4 件。" />
        {inventory.length ? <div className="pet-actions">{inventory.map(item => <Button key={item.id} variant={item.carried ? 'primary' : 'ghost'} size="sm" disabled={busy !== ''} onClick={() => withBusy(`carry-${item.id}`, () => gameBackend.toggleCarryItem(item.id, !item.carried))}>{item.name}（{starLabel(item.stars)}{item.carried ? ' · 携带中' : ''} · 已拥有 {item.count} 件）</Button>)}</div> : <p className="form-help">背包是空的：通过祈愿、商店或秘境获得装备。</p>}
      </section>
      <section className="surface">
        <SectionHeader title="抽卡历史（最近 90 抽）" description="种子逐抽落库，结果可复现审计。" />
        {history?.length ? <div className="gacha-history">{history.map(entry => <div className="dungeon-question" key={entry.id}><Badge tone={entry.stars >= 5 ? 'amber' : entry.stars === 4 ? 'blue' : 'neutral'}>{starLabel(entry.stars)}{entry.isUp ? ' · UP' : ''}</Badge><strong>{entry.name}</strong><span className="form-help">{entry.pool === 'banner' ? '限定池' : '常驻池'} · 种子 {entry.seed}</span></div>)}</div> : <p className="form-help">还没有祈愿记录。</p>}
      </section>
    </>}
    {!inventory && <Button variant="ghost" onClick={() => void loadAll().catch(reportBackendError)}><RefreshCw size={15} />重试</Button>}
  </div>
}
