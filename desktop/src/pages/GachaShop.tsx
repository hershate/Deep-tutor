import { useCallback, useEffect, useRef, useState } from 'react'
import { Check, CircleAlert, Download, LoaderCircle, RefreshCw, Search, ShieldCheck, Sparkles, X } from '../components/icons'
import { Badge, Button, ConfirmDialog, EmptyState, GameWorkspaceNav, Modal, RevealExport, SectionHeader } from '../components/UI'
import type { PageId } from '../data'
import { GamePageHeading, GameTabs, acquiredViaName, starLabel } from '../components/GameUI'
import { backendErrorMessage, expectedOutcomeHint, reportBackendError } from '../backend/client'
import { localId } from '../ids'
import { gameBackend } from '../backend/game'
import type { GachaHistoryEntry, GachaPoolView, GameCurrencies, InventoryItem, ShopEntry, ShopView } from '../backend/game'

const tabs = ['祈愿', '商店', '装备背包', '抽取历史']
type Confirmation = { kind: 'pull'; pool: 'standard' | 'banner'; pulls: 1 | 10 } | { kind: 'buy'; entry: ShopEntry }

export default function GachaShop({ notify, onNavigate }: { notify: (message: string) => void; onNavigate: (page: PageId) => void }) {
  const [inventory, setInventory] = useState<InventoryItem[] | null>(null)
  const [history, setHistory] = useState<GachaHistoryEntry[]>([])
  const [shop, setShop] = useState<ShopView | null>(null)
  const [currencies, setCurrencies] = useState<GameCurrencies | null>(null)
  const [tab, setTab] = useState('祈愿')
  const [loadError, setLoadError] = useState('')
  const [busy, setBusy] = useState('')
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null)
  const [revealed, setRevealed] = useState<GachaHistoryEntry[] | null>(null)
  const [revealOrdered, setRevealOrdered] = useState(false)
  const [skipReveal, setSkipReveal] = useState(false)
  const [inventoryQuery, setInventoryQuery] = useState('')
  const [inventoryFilter, setInventoryFilter] = useState('全部')
  const [historyPool, setHistoryPool] = useState('全部')
  const [historyStars, setHistoryStars] = useState(0)
  const [historyExhausted, setHistoryExhausted] = useState(false)
  const [exportPath, setExportPath] = useState('')
  const disposed = useRef(false)
  const sequence = useRef(0)

  const loadAll = useCallback(async () => {
    const ticket = ++sequence.current
    try {
      const [nextInventory, nextHistory, nextShop, nextOverview] = await Promise.all([
        gameBackend.listInventory(), gameBackend.listGachaHistory(), gameBackend.getShop(), gameBackend.overview(),
      ])
      if (disposed.current || ticket !== sequence.current) return
      setInventory(nextInventory)
      setHistory(nextHistory)
      setShop(nextShop)
      setCurrencies(nextOverview.currencies)
      setHistoryExhausted(nextHistory.length < 90)
      setLoadError('')
    } catch (cause) {
      if (!disposed.current && ticket === sequence.current) setLoadError(backendErrorMessage(cause))
    }
  }, [])
  useEffect(() => {
    disposed.current = false
    void loadAll()
    return () => { disposed.current = true }
  }, [loadAll])

  const reportOrHint = (error: unknown) => {
    const hint = expectedOutcomeHint(error)
    if (hint) notify(hint)
    else reportBackendError(error, 'write')
  }
  const confirmAction = () => {
    if (!confirmation || busy) return
    const action = confirmation
    setConfirmation(null)
    if (action.kind === 'pull') {
      setBusy(`pull-${action.pool}-${action.pulls}`)
      void gameBackend.gachaPull(action.pool, action.pulls, localId())
        .then(entries => {
          if (entries.length) { setRevealed(entries); setRevealOrdered(false); setSkipReveal(false) }
          notify(`祈愿完成，本次获得 ${entries.length} 件装备`)
          return loadAll()
        })
        .catch(reportOrHint)
        .finally(() => setBusy(''))
    } else {
      setBusy(`buy-${action.entry.itemId}`)
      void gameBackend.buyEquipment(action.entry.itemId, localId())
        .then(next => { setInventory(next); notify(`已购入 ${action.entry.name}`); return loadAll() })
        .catch(reportOrHint)
        .finally(() => setBusy(''))
    }
  }
  const toggleCarry = (item: InventoryItem) => {
    if (busy) return
    if (!item.carried && (inventory?.filter(entry => entry.carried).length ?? 0) >= 4) { notify('携带已满（4/4），请先取消一件装备'); return }
    setBusy(`carry-${item.id}`)
    void gameBackend.toggleCarryItem(item.id, !item.carried)
      .then(next => { setInventory(next); notify(item.carried ? `已取消携带 ${item.name}` : `已携带 ${item.name}，效果只作用于游戏世界`) })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }
  const loadMoreHistory = () => {
    if (busy || !history.length || historyExhausted) return
    setBusy('history')
    const ticket = ++sequence.current
    void gameBackend.listGachaHistory(history[history.length - 1].id, 50)
      .then(older => {
        if (disposed.current || ticket !== sequence.current) return
        setHistory(current => [...current, ...older.filter(entry => !current.some(existing => existing.id === entry.id))])
        setHistoryExhausted(older.length < 50)
      })
      .catch(error => reportBackendError(error))
      .finally(() => setBusy(''))
  }
  const exportHistory = () => {
    if (busy) return
    setBusy('export')
    void gameBackend.saveGachaHistory()
      .then(destination => destination ? gameBackend.exportGachaHistoryFile(destination).then(result => ({ destination, result })) : null)
      .then(receipt => {
        if (!receipt) return
        setExportPath(receipt.destination)
        notify(`完整祈愿历史已导出（${receipt.result.bytes.toLocaleString()} 字节），含每次抽取的种子与顺序`)
      })
      .catch(error => reportBackendError(error, 'write'))
      .finally(() => setBusy(''))
  }

  const visibleInventory = (inventory ?? []).filter(item => {
    const matchesQuery = !inventoryQuery || `${item.name}${item.effectText}`.toLowerCase().includes(inventoryQuery.toLowerCase())
    const matchesFilter = inventoryFilter === '全部' || (inventoryFilter === '携带中' && item.carried) || (inventoryFilter !== '携带中' && item.stars === Number(inventoryFilter))
    return matchesQuery && matchesFilter
  })
  const visibleHistory = history.filter(entry => (historyPool === '全部' || entry.pool === historyPool) && (!historyStars || entry.stars === historyStars))
  const displayedReveal = revealed ? [...revealed].sort((a, b) => revealOrdered ? a.id - b.id : b.stars - a.stars || a.id - b.id) : []
  const confirmationText = confirmation?.kind === 'pull'
    ? `将从${confirmation.pool === 'banner' ? '限定池' : '常驻池'}抽取 ${confirmation.pulls} 次，消耗 ${confirmation.pulls === 10 ? 900 : 100} 能量；结果按本地种子生成并逐抽落库。`
    : confirmation?.kind === 'buy' ? `购买 ${confirmation.entry.name}（${starLabel(confirmation.entry.stars)}），消耗 ${confirmation.entry.cost} 能量；${confirmation.entry.effectText}。` : ''

  return <div className="page gacha-page"><GameWorkspaceNav current="gacha" onNavigate={onNavigate} />
    <GamePageHeading title="祈愿与商店" description="能量只能来自真实学习、复习、专注与秘境。概率公开、结果可复现，无任何充值入口。" currencies={currencies ?? undefined} actions={<Button variant="secondary" size="sm" onClick={() => void loadAll()}><RefreshCw size={15} />刷新</Button>} />
    {loadError && <div className="form-error" role="alert"><CircleAlert size={16} /><span>{loadError}</span><Button variant="ghost" size="sm" onClick={() => void loadAll()}>重新读取</Button></div>}
    {!inventory && !loadError && <div className="page-loading" role="status"><LoaderCircle size={22} className="spin" />正在读取祈愿、装备与历史…</div>}
    {inventory && shop && <>
      <div className="gacha-trust-note"><ShieldCheck size={17} /><span>5★ 基础 0.6%、综合 1.6%，90 抽硬保底；4★ 基础 5.1%、综合 13%，10 抽保底。卡池物品也有商店或秘境等非抽卡获取途径。</span></div>
      <GameTabs items={tabs} value={tab} onChange={setTab} label="祈愿商店栏目" />

      {tab === '祈愿' && <div className="gacha-pool-grid">{shop.pools.map(pool => <PoolCard key={pool.pool} pool={pool} balance={shop.balanceVitality} busy={busy !== ''} onPull={(poolId, pulls) => setConfirmation({ kind: 'pull', pool: poolId, pulls })} />)}</div>}

      {tab === '商店' && <section className="gacha-section surface"><SectionHeader title="制式装备直购" description="1–3★ 制式装备使用能量购买；效果只作用于游戏经济与秘境辅助，不影响判分。" />
        <div className="shop-grid">{shop.entries.map(entry => {
          const owned = inventory.find(item => item.itemId === entry.itemId)?.count ?? 0
          return <article className="shop-item" key={entry.itemId}><div className={`equipment-glyph stars-${entry.stars}`}><Sparkles size={22} /></div><div className="shop-item-copy"><Badge tone={entry.stars >= 4 ? 'amber' : 'neutral'}>{starLabel(entry.stars)}</Badge><h2>{entry.name}</h2><p>{entry.effectText}</p><small>已拥有 {owned} 件 · 同名叠层生效</small></div><Button variant="secondary" size="sm" disabled={busy !== '' || shop.balanceVitality < entry.cost} title={shop.balanceVitality < entry.cost ? `能量不足，还差 ${entry.cost - shop.balanceVitality}` : undefined} onClick={() => setConfirmation({ kind: 'buy', entry })}>{entry.cost} 能量</Button></article>
        })}</div>
      </section>}

      {tab === '装备背包' && <section className="gacha-section surface"><SectionHeader title="装备背包" description={`携带 ${inventory.filter(item => item.carried).length}/4 · 同名装备计数 × 每件效果`} />
        <div className="inventory-toolbar"><div className="search-field"><Search size={16} /><input value={inventoryQuery} onChange={event => setInventoryQuery(event.target.value)} placeholder="搜索装备或效果…" aria-label="搜索装备或效果" /></div><div className="filter-row">{['全部', '携带中', '1', '2', '3', '4', '5'].map(item => <button key={item} className={inventoryFilter === item ? 'active' : ''} aria-pressed={inventoryFilter === item} onClick={() => setInventoryFilter(item)}>{item === '全部' || item === '携带中' ? item : `${item}★`}</button>)}</div></div>
        {visibleInventory.length ? <div className="inventory-list">{visibleInventory.map(item => <article className={`inventory-row ${item.carried ? 'is-carried' : ''}`} key={item.id}><div className={`equipment-glyph stars-${item.stars}`}><Sparkles size={20} /></div><div className="inventory-copy"><div><Badge tone={item.stars >= 5 ? 'amber' : item.stars === 4 ? 'blue' : 'neutral'}>{starLabel(item.stars)}</Badge><h3>{item.name}</h3></div><p>{item.effectText}{item.count > 1 ? ` · ${item.count} 件叠层` : ''}</p><small>拥有 {item.count} 件 · {acquiredViaName(item.acquiredVia)}</small></div><Button variant={item.carried ? 'secondary' : 'primary'} size="sm" disabled={busy !== ''} onClick={() => toggleCarry(item)}>{item.carried ? '取消携带' : '携带'}</Button></article>)}</div> : <EmptyState title={inventory.length ? '没有匹配的装备' : '背包还是空的'} description={inventory.length ? '清除搜索或切换星级与携带筛选。' : '通过祈愿、商店或秘境获得第一件装备。'} action={!inventory.length ? <Button onClick={() => setTab('商店')}>前往商店</Button> : undefined} />}
      </section>}

      {tab === '抽取历史' && <section className="gacha-section surface"><SectionHeader title="完整抽取记录" description={`当前载入 ${history.length} 条 · 种子逐抽落库，可复现审计`} action={<div className="heading-actions"><Button variant="secondary" size="sm" disabled={busy !== ''} onClick={exportHistory}>{busy === 'export' ? <LoaderCircle size={15} className="spin" /> : <Download size={15} />}导出 JSON</Button>{exportPath && <RevealExport path={exportPath} />}</div>} />
        <div className="inventory-toolbar"><div className="filter-row"><span>卡池</span>{[['全部', '全部'], ['standard', '常驻'], ['banner', '限定']].map(([id, label]) => <button key={id} className={historyPool === id ? 'active' : ''} aria-pressed={historyPool === id} onClick={() => setHistoryPool(id)}>{label}</button>)}<span>星级</span>{[0, 4, 5].map(value => <button key={value} className={historyStars === value ? 'active' : ''} aria-pressed={historyStars === value} onClick={() => setHistoryStars(value)}>{value ? `${value}★` : '全部'}</button>)}</div></div>
        {visibleHistory.length ? <div className="gacha-history-list">{visibleHistory.map(entry => <article className="gacha-history-row" key={entry.id}><Badge tone={entry.stars >= 5 ? 'amber' : entry.stars === 4 ? 'blue' : 'neutral'}>{starLabel(entry.stars)}{entry.isUp ? ' · UP' : ''}</Badge><div><strong>{entry.name}</strong><span>{entry.pool === 'banner' ? '限定池' : '常驻池'} · 第 {entry.id} 抽 · {new Date(entry.createdAt).toLocaleString('zh-CN')}</span></div><details><summary>审计</summary><code>{entry.seed}</code></details></article>)}</div> : <EmptyState title="当前筛选没有记录" description="切换卡池或星级，或者完成一次学习后再进行祈愿。" />}
        {!historyExhausted && history.length > 0 && <Button variant="secondary" disabled={busy === 'history'} onClick={loadMoreHistory}>{busy === 'history' ? '正在读取…' : '载入更早的 50 条'}</Button>}
      </section>}
    </>}

    <ConfirmDialog open={Boolean(confirmation)} onClose={() => setConfirmation(null)} onConfirm={confirmAction} title={confirmation?.kind === 'pull' ? `确认祈愿 ${confirmation.pulls} 次？` : '确认购买装备？'} description={confirmationText} confirmLabel={confirmation?.kind === 'pull' ? `祈愿并消耗 ${confirmation.pulls === 10 ? 900 : 100} 能量` : confirmation?.kind === 'buy' ? `购买并消耗 ${confirmation.entry.cost} 能量` : '确认'} busy={busy !== ''} />
    <Modal open={Boolean(revealed)} onClose={() => setRevealed(null)} title="本次祈愿结果" wide>
      <div className="gacha-reveal-head"><p>结果已写入历史；默认按品质展示，可切换为真实抽取顺序。</p><Button variant="ghost" size="sm" onClick={() => setSkipReveal(true)}><X size={14} />跳过动画</Button></div>
      <div className="gacha-reveal-grid">{displayedReveal.map((entry, index) => <article className={`gacha-reveal-card stars-${entry.stars} ${skipReveal ? 'is-static' : ''}`} style={{ animationDelay: skipReveal ? '0ms' : `${index * 110}ms` }} key={entry.id}><Badge tone={entry.stars >= 5 ? 'amber' : entry.stars === 4 ? 'blue' : 'neutral'}>{starLabel(entry.stars)}{entry.isUp ? ' · UP' : ''}</Badge><Sparkles size={25} /><strong>{entry.name}</strong><span>{entry.pool === 'banner' ? '限定池' : '常驻池'} · 第 {entry.id} 抽</span></article>)}</div>
      <div className="gacha-reveal-footer"><Button variant="ghost" size="sm" onClick={() => setRevealOrdered(current => !current)}>{revealOrdered ? '按品质排序' : '按抽取顺序'}</Button><div><Button variant="secondary" onClick={() => { setRevealed(null); setTab('抽取历史') }}>查看历史</Button><Button onClick={() => setRevealed(null)}><Check size={16} />完成</Button></div></div>
    </Modal>
  </div>
}

function PoolCard({ pool, balance, busy, onPull }: { pool: GachaPoolView; balance: number; busy: boolean; onPull: (pool: 'standard' | 'banner', pulls: 1 | 10) => void }) {
  const id = pool.pool === 'banner' ? 'banner' : 'standard'
  const name = id === 'banner' ? '限定祈愿' : '常驻祈愿'
  return <section className={`gacha-pool-card gacha-pool-${id}`}><div className="gacha-pool-title"><div><Badge tone={id === 'banner' ? 'amber' : 'blue'}>规则版本 v{pool.ruleVersion}</Badge><h2>{name}</h2></div><Sparkles size={28} /></div>
    <div className="pity-grid"><div><span>距 5★ 硬保底</span><strong>{Math.max(90 - pool.fivePity, 0)}<small> 抽</small></strong></div><div><span>距 4★ 保底</span><strong>{Math.max(10 - pool.fourPity, 0)}<small> 抽</small></strong></div><div><span>累计抽取</span><strong>{pool.totalPulls}<small> 次</small></strong></div></div>
    {id === 'banner' && <p className="pool-guarantee">大保底{pool.guaranteedUp ? '已垫（下一个 5★ 必为 UP）' : '未垫'} · 命定值 {pool.fatePoint}/2</p>}
    <details className="pool-rules"><summary>查看概率与保底规则</summary><p>5★ 基础 0.6%，综合 1.6%；74 抽起进入软保底，最多 90 抽必得。4★ 基础 5.1%，综合 13%，最多 10 抽必得。{id === 'banner' ? 'UP 综合 50%；歪后下一个 5★ 必为 UP，命定值满 2 必中定轨。' : '常驻物品与限定物品均有非抽卡获取途径。'}低星陪跑按当前规则自动折算为能量。</p></details>
    <div className="pool-actions"><Button disabled={busy || balance < 100} title={balance < 100 ? `能量不足，还差 ${100 - balance}` : undefined} onClick={() => onPull(id, 1)}>单抽 · 100 能量</Button><Button variant="secondary" disabled={busy || balance < 900} title={balance < 900 ? `能量不足，还差 ${900 - balance}` : undefined} onClick={() => onPull(id, 10)}>十连 · 900 能量</Button></div>
  </section>
}
