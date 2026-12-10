import { useCallback, useEffect, useRef, useState } from 'react'
import { ArrowRight, CalendarClock, LoaderCircle, Plus, ShieldCheck, Users } from '../components/icons'
import type { PageId } from '../data'
import { Badge, Button, ConfirmDialog, EmptyState, Modal, SectionHeader } from '../components/UI'
import { backendErrorMessage, onBackendEvent, reportBackendError, isCancelRace } from '../backend/client'
import { communityBackend, type CommunityOverview } from '../backend/community'
import { clampToBytes } from '../limits'

const tabs = [
  ['friends', '同舟好友'],
  ['groups', '共学舟群'],
  ['teams', '远航小队'],
  ['rooms', '共学日程'],
] as const

type SocialTab = typeof tabs[number][0]

export default function Community({ notify, onNavigate, gameUIEnabled }: { notify: (message: string) => void; onNavigate: (page: PageId) => void; gameUIEnabled: boolean }) {
  const [data, setData] = useState<CommunityOverview | null>(null)
  const [tab, setTab] = useState<SocialTab>('groups')
  const [modal, setModal] = useState<'group' | 'room' | null>(null)
  const [busy, setBusy] = useState(false)
  const [loadError, setLoadError] = useState('')
  const [groupName, setGroupName] = useState('')
  const [groupTopic, setGroupTopic] = useState('')
  const [groupSchedule, setGroupSchedule] = useState('')
  const [roomTitle, setRoomTitle] = useState('')
  const [roomTopic, setRoomTopic] = useState('')
  const [roomStart, setRoomStart] = useState('')
  const [roomMinutes, setRoomMinutes] = useState(45)
  const [roomGroup, setRoomGroup] = useState<number | null>(null)
  const [cancelRoomId, setCancelRoomId] = useState<number | null>(null)
  const sequence = useRef(0)
  const refreshRef = useRef<() => void>(() => {})

  const refresh = useCallback(async () => {
    const ticket = ++sequence.current
    try {
      const next = await communityBackend.overview()
      if (ticket !== sequence.current) return
      setData(next)
      setLoadError('')
    } catch (cause) {
      if (ticket === sequence.current) setLoadError(backendErrorMessage(cause))
    }
  }, [])
  useEffect(() => { refreshRef.current = () => void refresh().catch(reportBackendError) }, [refresh])
  useEffect(() => { void refresh().catch(reportBackendError) }, [refresh])
  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    void onBackendEvent(event => {
      if (active && event.kind.startsWith('community.')) refreshRef.current()
    }).then(unlisten => { if (active) stop = unlisten; else unlisten() }).catch(reportBackendError)
    return () => { active = false; stop?.() }
  }, [])

  const createGroup = async () => {
    if (busy || !groupName.trim() || !groupTopic.trim() || !groupSchedule.trim()) return
    setBusy(true)
    try {
      await communityBackend.createGroup({ name: groupName, topic: groupTopic, schedule: groupSchedule })
      setGroupName(''); setGroupTopic(''); setGroupSchedule(''); setModal(null)
      await refresh()
      notify('本机共学舟群已创建，未虚构其他成员')
    } catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }
  const toggleGroup = async (id: number, joined: boolean) => {
    if (busy) return
    setBusy(true)
    try { await communityBackend.joinGroup(id, joined); await refresh(); notify(joined ? '已加入本机舟群' : '已退出本机舟群') }
    catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }
  const createRoom = async () => {
    if (busy || !roomTitle.trim() || !roomTopic.trim() || !roomStart) return
    const start = new Date(roomStart)
    if (Number.isNaN(start.getTime())) { notify('预约时间无效'); return }
    setBusy(true)
    try {
      const durationMinutes = Math.max(10, Math.min(240, roomMinutes || 10))
      await communityBackend.createRoom({ groupId: roomGroup, title: roomTitle, topic: roomTopic, startAt: start.toISOString(), durationMinutes })
      setRoomTitle(''); setRoomTopic(''); setRoomStart(''); setModal(null)
      await refresh()
      notify('共学日程已保存，可预约本机应用内提醒')
    } catch (cause) { reportBackendError(cause, 'write') } finally { setBusy(false) }
  }
  const reserve = async (id: number, reserved: boolean) => {
    if (busy) return
    setBusy(true)
    try {
      await (reserved ? communityBackend.cancelReservation(id) : communityBackend.reserve(id))
      await refresh()
      notify(reserved ? '已取消预约，未发送提醒已移除' : '预约已保存，提醒时间由后端计算')
    } catch (cause) {
      if (!isCancelRace(cause)) reportBackendError(cause, 'write')
    } finally { setBusy(false) }
  }
  const cancelRoom = async (id: number) => {
    if (busy) return
    setBusy(true)
    try { await communityBackend.cancelRoom(id); await refresh(); notify('共学日程已取消，相关预约与提醒已同步取消') }
    catch (cause) { if (!isCancelRace(cause)) reportBackendError(cause, 'write') } finally { setBusy(false) }
  }

  const upcoming = data?.rooms.filter(room => room.status === 'scheduled' && Date.parse(room.startAt) > Date.parse(data.now)).sort((a, b) => Date.parse(a.startAt) - Date.parse(b.startAt))[0]
  const serviceUnavailable = <div className="setting-note"><ShieldCheck size={17} /><span><code>social_service_unavailable</code>：尚未接入远程社交服务。这里不生成假好友、假消息、假在线状态或假组队。</span></div>

  return <div className="page community-page social-page">
    <div className="page-heading"><div><h1>同舟会</h1><p>本机共学关系、舟群、队伍与日程；远程社交需要真实服务，不使用模拟在线数据。</p></div><div className="heading-actions"><Button variant="secondary" onClick={() => onNavigate('forum')}>进入知海论坛<ArrowRight size={16} /></Button>{tab === 'groups' && <Button onClick={() => setModal('group')}><Plus size={18} />创建共学舟群</Button>}{tab === 'rooms' && <Button onClick={() => setModal('room')}><CalendarClock size={18} />安排共学日程</Button>}</div></div>
    {data && loadError && <div className="form-error" role="alert"><span>同舟会刷新失败，当前显示上次读取结果：{loadError}</span><Button variant="secondary" size="sm" onClick={() => void refresh()}>重试</Button></div>}
    <div className="community-layout"><main>
      <div className="community-toolbar"><div className="library-tabs">{tabs.map(([id, label]) => <button key={id} className={tab === id ? 'active' : ''} aria-pressed={tab === id} onClick={() => setTab(id)}>{label}</button>)}</div></div>
      {tab === 'friends' && <>{serviceUnavailable}<EmptyState title="同舟好友尚未接入远程服务" description="好友申请、接受、备注、删除和屏蔽会在真实账号与服务接入后开放；当前不展示虚构好友或在线状态。" /></>}
      {tab === 'teams' && <>{serviceUnavailable}<EmptyState title="远航小队尚未接入远程服务" description="小队邀请、准备与退出需要真实成员和持久化服务。现有秘境仍可单人挑战，判分与奖励始终独立。" action={gameUIEnabled ? <Button variant="secondary" onClick={() => onNavigate('dungeon')}>查看单人秘境</Button> : undefined} /></>}
      {tab === 'groups' && <>
        <div className="section-actions"><Button variant="secondary" onClick={() => setModal('group')}><Plus size={16} />创建共学舟群</Button><Button onClick={() => setModal('room')}><CalendarClock size={16} />安排共学日程</Button></div>
        <div className="group-grid">{data?.groups.map(group => <article className="group-card" key={group.id}><div className="group-card-head"><Users size={22} /><Badge tone={group.joined ? 'green' : 'neutral'}>{group.joined ? '已加入' : '本机舟群'}</Badge></div><h2>{group.name}</h2><p>{group.topic}</p><div><span>{group.memberCount} 位本机成员</span><span>{group.schedule}</span></div><Button variant={group.joined ? 'secondary' : 'primary'} disabled={busy} onClick={() => void toggleGroup(group.id, !group.joined)}>{group.joined ? '退出舟群' : '加入舟群'}<ArrowRight size={16} /></Button></article>)}{data && !data.groups.length && <EmptyState title="还没有本机共学舟群" description="创建舟群、设置共学主题与常规时间，再决定是否加入。" action={<Button onClick={() => setModal('group')}>创建舟群</Button>} />}</div>
        <section className="surface setting-section"><SectionHeader title="舟群聊天边界" description="群公告、成员角色、未读、置顶、免打扰、草稿、历史搜索、引用回复与 @ 提醒属于远程群聊设计；当前没有真实消息服务，因此不提供伪造的聊天输入或消息列表。" />{serviceUnavailable}</section>
      </>}
      {tab === 'rooms' && <section className="surface community-room-list"><SectionHeader title="共学日程" description="沿用本机房间、预约和提醒；不创建在线音视频房间。" action={<Button size="sm" onClick={() => setModal('room')}><Plus size={15} />安排日程</Button>} />{data?.rooms.map(room => { const group = room.groupId !== null ? data.groups.find(item => item.id === room.groupId) ?? null : null; const groupJoined = !group || group.joined; return <div className="community-room-row" key={room.id}><div><Badge tone={room.status === 'cancelled' ? 'red' : room.reserved ? 'green' : 'neutral'}>{room.status === 'cancelled' ? '已取消' : room.reserved ? '已预约' : '可预约'}</Badge><h3>{room.title}</h3><p>{room.topic}</p><small>{new Date(room.startAt).toLocaleString()} · {room.durationMinutes} 分钟 · {room.reservationCount} 条有效预约{group ? ` · 舟群：${group.name}${group.joined ? '' : '（需先加入）'}` : ''}{room.reminderAt ? ` · 提醒 ${new Date(room.reminderAt).toLocaleString()}` : ''}</small></div><div>{room.status === 'scheduled' && <><Button size="sm" variant="secondary" disabled={busy || (!groupJoined && !room.reserved)} onClick={() => void reserve(room.id, room.reserved)}>{room.reserved ? '取消预约' : groupJoined ? '预约提醒' : '需先加入舟群'}</Button><Button size="sm" variant="ghost" onClick={() => setCancelRoomId(room.id)}>取消日程</Button></>}</div></div>})}{data && !data.rooms.length && <EmptyState title="还没有共学日程" description="保存真实学习安排，并在本机收到预约提醒。" action={<Button onClick={() => setModal('room')}>创建共学日程</Button>} />}</section>}
      {!data && <div className="page-loading" role={loadError ? 'alert' : 'status'}>{loadError ? <><p>{loadError}</p><Button onClick={() => void refresh()}>重新读取</Button></> : <><LoaderCircle size={20} className="spin" />正在读取真实同舟会数据…</>}</div>}
    </main><aside className="community-side">
      <section className="surface next-room"><div><CalendarClock size={20} />{upcoming && <Badge tone="green">{new Date(upcoming.startAt).toLocaleString()}</Badge>}</div>{upcoming ? <><h2>{upcoming.title}</h2><p>{upcoming.topic}</p><p>{upcoming.durationMinutes} 分钟 · {upcoming.reservationCount} 条有效预约</p><Button disabled={busy} onClick={() => void reserve(upcoming.id, upcoming.reserved)}>{upcoming.reserved ? '取消预约' : '预约提醒'}</Button></> : <><h2>安排一次共同学习</h2><p>保存本机共学日程，并按后端计算的时间收到应用内提醒。</p><Button onClick={() => setModal('room')}>创建共学日程</Button></>}</section>
      <section className="surface peer-progress"><SectionHeader title="本机共学记录" />{data && <><div><strong>{data.stats.joinedGroups}</strong><span>个已加入舟群</span></div><div><strong>{data.stats.activeReservations}</strong><span>条有效预约</span></div></>}<p>这些记录不影响学习成绩或游戏判分。</p></section>
    </aside></div>
    <Modal open={modal === 'group'} onClose={() => { if (!busy) setModal(null) }} title="创建本机共学舟群"><div className="form-stack"><label>舟群名称<input value={groupName} onChange={event => setGroupName(clampToBytes(event.target.value, 100))} /></label><label>共学主题<textarea rows={3} value={groupTopic} onChange={event => setGroupTopic(clampToBytes(event.target.value, 1000))} /></label><label>常规时间安排<input value={groupSchedule} onChange={event => setGroupSchedule(clampToBytes(event.target.value, 100))} placeholder="例如：每周三 20:00" /></label><p className="form-help">舟群初始没有虚构成员，加入状态只代表本机用户。</p><Button onClick={() => void createGroup()} disabled={busy || !groupName.trim() || !groupTopic.trim() || !groupSchedule.trim()}>创建舟群</Button></div></Modal>
    <ConfirmDialog open={cancelRoomId !== null} onClose={() => setCancelRoomId(null)} onConfirm={() => { const id = cancelRoomId; setCancelRoomId(null); if (id !== null) void cancelRoom(id) }} title="取消这个共学日程？" description="将同时取消该日程下的全部预约并移除未发送提醒；此操作不可恢复。" confirmLabel="确认取消日程" />
    <Modal open={modal === 'room'} onClose={() => { if (!busy) setModal(null) }} title="安排共学日程"><div className="form-stack"><label>标题<input value={roomTitle} onChange={event => setRoomTitle(clampToBytes(event.target.value, 200))} placeholder="例如：本周错题互讲" /></label><label>学习内容<textarea rows={3} value={roomTopic} onChange={event => setRoomTopic(clampToBytes(event.target.value, 2000))} /></label><label>开始时间<input type="datetime-local" min={new Date(Date.now() - new Date().getTimezoneOffset() * 60000).toISOString().slice(0, 16)} value={roomStart} onChange={event => setRoomStart(event.target.value)} /></label><label>时长（分钟）<input type="number" min={10} max={240} value={roomMinutes} onChange={event => setRoomMinutes(Math.round(Number(event.target.value) || 10))} /></label><label>关联舟群（可选）<select value={roomGroup ?? ''} onChange={event => setRoomGroup(Number(event.target.value) || null)}><option value="">不关联舟群</option>{data?.groups.map(group => <option key={group.id} value={group.id}>{group.name}</option>)}</select></label><p className="form-help">预约后由后端保存开始前 15 分钟的应用内提醒；这里不创建在线音视频房间。</p><Button onClick={() => void createRoom()} disabled={busy || !roomTitle.trim() || !roomTopic.trim() || !roomStart}>保存共学日程</Button></div></Modal>
  </div>
}
