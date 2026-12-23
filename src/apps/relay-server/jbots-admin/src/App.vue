<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { ElAlert, ElButton, ElCard, ElInput, ElTag, ElTooltip } from 'element-plus'
import { HttpError, listGroups, post, revealBinding, type Device, type Group } from './api'
import './style.css'
import AdminDialog from './AdminDialog.vue'

function controlLabel(allowed: Device['remoteControlAllowed']) {
  return allowed === true ? '允许远程控制' : allowed === false ? '禁止远程控制' : '远程控制权限未知'
}

const phase = ref<'checking' | 'unavailable' | 'login' | 'ready'>('checking')
const busy = ref(false)
const stale = ref(false)
const error = ref('')
const notice = ref('')
const groups = shallowRef<Group[]>([])
const username = ref('')
const password = ref('')
type BindingTarget = { mode: 'create' } | { mode: 'existing' | 'remark'; group: Group }
const bindingTarget = shallowRef<BindingTarget>()
const bindingName = ref('')
const bindingPassword = ref('')
const bindingConfirmation = ref('')
const revealTarget = shallowRef<{ group: Group; controller: AbortController }>()
const removal = shallowRef<{ group: Group; device?: Device }>()
const revealedPassword = ref<string>()
const revealError = ref('')
const revealBusy = ref(false)
let revealTimer: number | undefined

const bindingGroup = computed(() => bindingTarget.value?.mode !== 'create' ? bindingTarget.value?.group : undefined)
const editingRemark = computed(() => bindingTarget.value?.mode === 'remark')
const bindingTitle = computed(() => {
  if (editingRemark.value) return '修改备注'
  if (bindingGroup.value) return bindingGroup.value.hasBinding ? '修改绑定密码' : '设置绑定密码'
  return '新增绑定密码'
})
const bindingRemark = computed(() => bindingName.value.trim())
const validRemark = computed(() => Array.from(bindingRemark.value).length <= 80 && !/\p{Cc}/u.test(bindingRemark.value))
const bindingLength = computed(() => Array.from(bindingPassword.value).length)
const validBindingLength = computed(() => bindingLength.value >= 6 && bindingLength.value <= 256)
const matchingBinding = computed(() => bindingPassword.value === bindingConfirmation.value)
const validBinding = computed(() => validBindingLength.value && matchingBinding.value)
const canSaveBinding = computed(() => {
  if (bindingGroup.value && stale.value) return false
  if (editingRemark.value) return validRemark.value
  return validBinding.value && (bindingTarget.value?.mode !== 'create' || validRemark.value)
})

function clearPasswords() {
  password.value = ''
  bindingPassword.value = ''
  bindingConfirmation.value = ''
}

function closeBinding() {
  if (bindingTarget.value) error.value = ''
  bindingTarget.value = undefined
  bindingName.value = ''
  clearPasswords()
}

function openBinding(target: BindingTarget) {
  if (phase.value !== 'ready' || busy.value || bindingTarget.value || revealTarget.value) return
  if (target.mode !== 'create' && (stale.value || !groups.value.includes(target.group))) return
  if (target.mode === 'existing' && typeof target.group.hasBinding !== 'boolean') return
  error.value = ''
  notice.value = ''
  bindingName.value = target.mode === 'remark' ? groupRemark(target.group) : ''
  bindingTarget.value = target
}

function closeReveal() {
  const target = revealTarget.value
  revealTarget.value = undefined
  revealedPassword.value = undefined
  revealError.value = ''
  revealBusy.value = false
  window.clearTimeout(revealTimer)
  revealTimer = undefined
  target?.controller.abort()
}

async function openReveal(group: Group) {
  if (phase.value !== 'ready' || busy.value || stale.value || bindingTarget.value || revealTarget.value) return
  if (!group.hasBinding || !groups.value.includes(group)) return
  revealTarget.value = { group, controller: new AbortController() }
  if (!group.canReveal) return
  const target = revealTarget.value
  revealError.value = ''
  revealBusy.value = true
  try {
    const result = await revealBinding(target.group.id, target.controller.signal)
    // A response for a closed dialog must not populate a newly opened one, even for the same group.
    if (revealTarget.value !== target) return
    if (phase.value !== 'ready' || document.hidden || !document.hasFocus()) {
      closeReveal()
      return
    }
    revealedPassword.value = result
    revealTimer = window.setTimeout(closeReveal, 15_000)
  } catch (cause) {
    if (revealTarget.value !== target) return
    const status = cause instanceof HttpError ? cause.status : undefined
    switch (status) {
      case 401:
        endSession()
        error.value = '会话已失效，请重新登录。'
        break
      case 403: revealError.value = '当前会话无权查看此密码。'; break
      case 429: revealError.value = '查看请求过于频繁，请稍后再试。'; break
      case 409: revealError.value = '旧密码无法显示，请先更新绑定密码。'; break
      default: revealError.value = `无法查看绑定密码：${describe(cause)}`
    }
  } finally {
    if (revealTarget.value === target) revealBusy.value = false
  }
}

function endSession() {
  removal.value = undefined
  closeReveal()
  closeBinding()
  groups.value = []
  stale.value = false
  username.value = ''
  notice.value = ''
  phase.value = 'login'
}

function describe(cause: unknown) {
  if (!(cause instanceof HttpError)) return '无法连接服务或读取响应，请稍后重试。'
  switch (cause.status) {
    case 400: return '请求无效，请刷新页面后重试。'
    case 409: return '此绑定密码已存在，请使用其他密码。'
    case 422: return '备注无效。去除首尾空白后，备注不得超过 80 个字符，也不能包含控制字符。'
    case 429: return '服务正忙，请稍后重试。'
    case 500: return '服务端保存失败，请检查服务端存储权限。'
    case 507: return '已达到 32 个绑定上限，无法新增绑定。'
    default: return cause.message
  }
}

async function run(label: string, task: () => Promise<void>, loginAttempt = false) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  notice.value = ''
  try {
    await task()
  } catch (cause) {
    if (cause instanceof HttpError && cause.status === 401 && !loginAttempt) {
      endSession()
      error.value = '会话已失效，请重新登录。'
    } else if (loginAttempt && cause instanceof HttpError && [401, 403].includes(cause.status)) {
      error.value = '登录失败，请核对用户名和密码。'
    } else {
      error.value = `${label}：${describe(cause)}`
    }
  } finally {
    busy.value = false
  }
}

const visible = ref(!document.hidden)
const pollFailed = ref(false)
// Dialogs keep references to the selected rows. Never replace them during an edit or a mutation.
watch(() => visible.value && phase.value === 'ready' && !busy.value && !stale.value &&
  !bindingTarget.value && !revealTarget.value && !removal.value, (enabled, _, onCleanup) => {
  if (!enabled) return
  let pending: AbortController | undefined
  const timer = window.setInterval(async () => {
    if (pending) return
    const request = new AbortController()
    pending = request
    const deadline = window.setTimeout(() => request.abort(), 10_000)
    try {
      const next = await listGroups(request.signal)
      if (!pending) return
      groups.value = next
      pollFailed.value = false
    } catch (cause) {
      if (!pending) return
      if (cause instanceof HttpError && cause.status === 401) {
        endSession()
        error.value = '会话已失效，请重新登录。'
      } else {
        pollFailed.value = true
      }
    } finally {
      window.clearTimeout(deadline)
      pending = undefined
    }
  }, 15_000)
  onCleanup(() => {
    window.clearInterval(timer)
    pending?.abort()
    pending = undefined
  })
}, { flush: 'sync' })

async function loadGroups() {
  closeReveal()
  pollFailed.value = false
  stale.value = true
  groups.value = await listGroups()
  stale.value = false
  phase.value = 'ready'
}

function checkSession() {
  return run('无法加载账号列表', async () => {
    phase.value = 'checking'
    try {
      await loadGroups()
    } catch (cause) {
      if (cause instanceof HttpError && [401, 403].includes(cause.status)) {
        endSession()
      } else {
        phase.value = 'unavailable'
        throw cause
      }
    }
  })
}

function login() {
  if (busy.value || !username.value.trim() || !password.value) return
  return run('登录失败', async () => {
    const credentials = { username: username.value.trim(), password: password.value }
    password.value = ''
    await post('login', credentials)
    phase.value = 'ready'
    try {
      await loadGroups()
    } catch (cause) {
      if (cause instanceof HttpError && [401, 403].includes(cause.status)) {
        endSession()
        error.value = '无法建立管理会话，请重新登录。'
      } else {
        error.value = `已登录，但无法加载账号列表：${describe(cause)}`
      }
    }
  }, true)
}

function logout() {
  closeReveal()
  return run('退出失败', async () => {
    closeBinding()
    await post('logout', {})
    endSession()
  })
}

function refresh() {
  return run('无法刷新账号列表', loadGroups)
}

async function reloadAfterMutation() {
  try {
    await loadGroups()
  } catch (cause) {
    if (cause instanceof HttpError && cause.status === 401) throw cause
    error.value = `账号列表未更新：${describe(cause)} 请刷新后再操作。`
  }
}

function saveBinding() {
  const target = bindingTarget.value
  if (phase.value !== 'ready' || busy.value || !target || !canSaveBinding.value) return
  if (target.mode !== 'create' && !groups.value.includes(target.group)) return

  const title = bindingTitle.value
  const password = bindingPassword.value
  const name = bindingRemark.value
  return run(`无法${title}`, async () => {
    if (target.mode === 'remark') {
      await post('remark', { group: target.group.id, name })
    } else if (target.mode === 'create') {
      await post('binding', name ? { create: true, name, password } : { create: true, password })
    } else {
      await post('binding', { group: target.group.id, password })
    }
    closeBinding()
    notice.value = `${title}成功。`
    await reloadAfterMutation()
  })
}

function displayName(name: string, id: string) {
  const trimmed = name.trim()
  return trimmed === id ? '' : trimmed
}

function groupRemark(group: Group) {
  return displayName(group.name, group.id)
}

function groupName(group: Group) {
  const number = group.number ?? 0
  const label = `账号 ${String(Number.isSafeInteger(number) && number > 0 ? number : 1).padStart(2, '0')}`
  return groupRemark(group) || label
}

function deviceName(device: Device) {
  return displayName(device.name, device.id) || '未命名设备'
}

function createdTime(seconds?: number | null) {
  if (typeof seconds !== 'number' || seconds <= 0) return '未知'
  const date = new Date(seconds * 1000)
  if (!Number.isFinite(date.getTime())) return '未知'
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
}

function confirmRemoval() {
  const target = removal.value
  if (!target || busy.value || stale.value || phase.value !== 'ready') return
  const { group, device } = target
  if (!groups.value.includes(group) || (device && !group.devices.includes(device))) return
  return run(device ? '无法移除设备' : '无法删除账号', async () => {
    if (device) {
      await post('revoke', { group: group.id, request: device.id })
      notice.value = '设备已移除。'
    } else {
      await post('delete', { group: group.id })
      groups.value = groups.value.filter(item => item !== group)
      notice.value = '账号已删除。'
    }
    removal.value = undefined
    await reloadAfterMutation()
  })
}

function changeLegacyPassword(group: Group) {
  closeReveal()
  openBinding({ mode: 'existing', group })
}

function onPageHide() {
  closeReveal()
  clearPasswords()
}

function onVisibilityChange() {
  visible.value = !document.hidden
  if (document.hidden) closeReveal()
}

onMounted(() => {
  window.addEventListener('blur', closeReveal)
  window.addEventListener('pagehide', onPageHide)
  document.addEventListener('visibilitychange', onVisibilityChange)
  void checkSession()
})
onUnmounted(() => {
  window.removeEventListener('blur', closeReveal)
  window.removeEventListener('pagehide', onPageHide)
  document.removeEventListener('visibilitychange', onVisibilityChange)
  onPageHide()
})
</script>

<template>
  <main class="shell">
    <header class="page-header" :class="{ 'login-header': phase === 'login' }">
      <div class="brand">
        <img class="brand-mark" :src="'/admin/assets/icon.png'" alt="" width="44" height="44" />
        <h1>JBots Server</h1>
      </div>
      <div v-if="phase === 'ready' || phase === 'unavailable'" class="actions">
        <ElButton v-if="phase === 'ready'" type="primary" :disabled="busy" @click="openBinding({ mode: 'create' })">新增绑定密码</ElButton>
        <ElButton plain :disabled="busy" @click="logout">退出登录</ElButton>
      </div>
    </header>

    <ElAlert v-if="error && !bindingTarget && !removal" :title="error" type="error" :closable="false" show-icon />
    <ElAlert v-if="notice" :title="notice" type="success" :closable="false" show-icon />

    <p v-if="phase === 'checking'" class="status muted" role="status">正在检查登录状态…</p>
    <div v-else-if="phase === 'unavailable'" class="status">
      <ElButton :disabled="busy" @click="checkSession">重新加载</ElButton>
    </div>

    <ElCard v-else-if="phase === 'login'" class="panel narrow login-panel" shadow="never">
      <h2>管理台登录</h2>
      <p class="muted panel-description">请使用此 NAS 管理台的用户名和密码。</p>
      <form class="form-stack" @submit.prevent="login">
        <div class="field">
          <label for="username">用户名</label>
          <ElInput id="username" v-model="username" autocomplete="username" :disabled="busy" />
        </div>
        <div class="field">
          <label for="password">登录密码</label>
          <ElInput id="password" v-model="password" type="password" autocomplete="current-password" :disabled="busy" />
        </div>
        <ElButton class="login-submit" type="primary" native-type="submit" :loading="busy" :disabled="!username.trim() || !password">登录</ElButton>
      </form>
    </ElCard>

    <template v-else>
      <div class="section-header">
        <h2>账号与设备</h2>
        <ElButton text :disabled="busy" @click="refresh">刷新</ElButton>
      </div>
      <p v-if="stale" class="muted" role="status">{{ busy ? '正在刷新账号列表…' : '账号列表未更新，请刷新后再操作已有账号。' }}</p>
      <p v-else-if="pollFailed" class="muted" role="status">自动刷新失败，当前显示上次获取的数据，稍后会自动重试。</p>
      <p v-else-if="!groups.length" class="muted">还没有账号。点击「新增绑定密码」创建账号。</p>

      <ElCard v-for="group in groups" :key="group.id" class="panel" shadow="never">
        <section :aria-label="groupName(group)" :aria-busy="busy">
          <div class="section-header">
            <div class="device-details">
              <h3>{{ groupName(group) }}</h3>
              <p class="muted">创建时间：{{ createdTime(group.createdAt) }}</p>
              <div class="binding-summary muted">
                <span>绑定密码：{{ group.hasBinding ? '********' : group.hasBinding === false ? '未设置' : '未知' }}</span>
                <ElButton
                  v-if="group.hasBinding" text circle class="reveal-button" aria-label="查看绑定密码" title="查看绑定密码"
                  :disabled="busy || stale" @click="openReveal(group)"
                >
                  <svg width="19" height="19" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.8" fill="none" aria-hidden="true">
                    <path d="M2 12Q12 -3 22 12Q12 27 2 12Z" />
                    <circle cx="12" cy="12" r="3" />
                  </svg>
                </ElButton>
              </div>
            </div>
            <div class="actions">
              <ElButton plain :disabled="busy || stale" @click="openBinding({ mode: 'remark', group })">修改备注</ElButton>
              <ElButton v-if="typeof group.hasBinding === 'boolean'" plain :disabled="busy || stale" @click="openBinding({ mode: 'existing', group })">
                {{ group.hasBinding ? '修改绑定密码' : '设置绑定密码' }}
              </ElButton>
              <ElButton type="danger" plain :disabled="busy || stale" @click="error = ''; removal = { group }">删除账号</ElButton>
            </div>
          </div>
          <p v-if="typeof group.hasBinding !== 'boolean'" class="muted panel-description">服务端未返回绑定状态，暂不能设置或修改此账号的绑定密码。</p>
          <p class="panel-description muted">已绑定设备（{{ group.devices.length }} 台）</p>
          <ul v-if="group.devices.length" class="device-list">
            <li v-for="device in group.devices" :key="device.id">
              <div class="device-details">
                <div class="device-title">
                  <strong>{{ deviceName(device) }}</strong>
                  <ElTag size="small" :type="device.online === true ? 'success' : 'info'">
                    {{ device.online === true ? '在线' : device.online === false ? '离线' : '状态未知' }}
                  </ElTag>
                  <ElTooltip :content="controlLabel(device.remoteControlAllowed)">
                    <span tabindex="0" role="img" :aria-label="controlLabel(device.remoteControlAllowed)" style="display: inline-flex">
                      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path v-if="device.remoteControlAllowed === false" d="M2 2l20 20M8 6H20a2 2 0 0 1 2 2v8M2 6v10a2 2 0 0 0 2 2h14M8 22h8M12 18v4" />
                        <template v-else>
                          <rect x="2" y="3" width="20" height="14" rx="2" />
                          <path d="M8 21h8m-4-4v4" />
                          <path v-if="device.remoteControlAllowed === true" d="m9 10 2 2 4-4" />
                          <path v-else d="M10 8a2 2 0 1 1 2 2v1m0 3h.01" />
                        </template>
                      </svg>
                    </span>
                  </ElTooltip>
                </div>
                <p class="identifier">系统：{{ device.os || '未知' }} · 客户端版本：{{ device.version || '未知' }}</p>
                <p class="identifier">最后在线：{{ createdTime(device.lastSeenAt) }}</p>
              </div>
              <ElButton size="small" type="danger" text :disabled="busy || stale" @click="error = ''; removal = { group, device }">移除</ElButton>
            </li>
          </ul>
          <p v-else class="empty-state muted">还没有绑定设备。</p>
        </section>
      </ElCard>

      <AdminDialog
        v-if="removal" :title="removal.device ? '移除设备' : '删除账号'" :busy="busy"
        @close="removal = undefined; error = ''"
      >
        <p class="device-details">目标账号：<strong>{{ groupName(removal.group) }}</strong></p>
        <div class="form-stack">
          <ElAlert v-if="error" :title="error" type="error" :closable="false" show-icon />
          <p v-if="removal.device">移除「{{ deviceName(removal.device) }}」后，这台设备需要重新绑定才能加入。</p>
          <p v-else>删除后，该账号下所有设备的授权都会被移除。此操作无法恢复。</p>
          <div class="actions">
            <ElButton type="danger" :loading="busy" @click="confirmRemoval">{{ removal.device ? '移除设备' : '永久删除' }}</ElButton>
            <ElButton :disabled="busy" @click="removal = undefined; error = ''">取消</ElButton>
          </div>
        </div>
      </AdminDialog>

      <AdminDialog v-if="bindingTarget" :title="bindingTitle" :busy="busy" @close="closeBinding">
        <template v-if="bindingGroup">
          <p class="device-details">目标账号：<strong>{{ groupName(bindingGroup) }}</strong></p>
          <p v-if="!editingRemark && bindingGroup.hasBinding" class="muted panel-description">改密后，新设备使用新密码绑定，已绑定的设备无需重新绑定。</p>
        </template>
        <p v-else class="muted">新增账号后，在 JBots 客户端输入此密码即可绑定设备。此密码不是管理台登录密码。</p>
        <form class="form-stack" @submit.prevent="saveBinding">
          <ElAlert v-if="error" :title="error" type="error" :closable="false" show-icon />
          <div v-if="bindingTarget.mode !== 'existing'" class="field">
            <label for="binding-name">账号备注（可选）</label>
            <ElInput
              id="binding-name" v-model="bindingName" :disabled="busy"
              aria-describedby="remark-hint" :aria-invalid="!validRemark"
            />
            <p id="remark-hint" class="hint" :class="{ invalid: !validRemark }" aria-live="polite">
              {{ !validRemark ? '去除首尾空白后，备注不得超过 80 个字符，也不能包含控制字符。' : editingRemark ? '留空后保存即可清除备注。' : '最多 80 个字符。' }}
            </p>
          </div>
          <template v-if="!editingRemark">
            <div class="field">
              <label for="binding-password">{{ bindingGroup?.hasBinding ? '新绑定密码' : '绑定密码' }}</label>
              <ElInput
                id="binding-password" v-model="bindingPassword" type="password" show-password autocomplete="new-password"
                aria-describedby="binding-hint" :aria-invalid="bindingLength > 0 && !validBindingLength" :disabled="busy"
              />
              <p id="binding-hint" class="hint" :class="{ invalid: bindingLength > 0 && !validBindingLength }" aria-live="polite">
                请输入 6～256 个字符<span v-if="bindingLength">，当前 {{ bindingLength }} 个</span>。
              </p>
            </div>
            <div class="field">
              <label for="binding-confirmation">确认绑定密码</label>
              <ElInput
                id="binding-confirmation" v-model="bindingConfirmation" type="password" show-password autocomplete="new-password"
                aria-describedby="confirmation-hint" :aria-invalid="!!bindingConfirmation && !matchingBinding" :disabled="busy"
              />
              <p id="confirmation-hint" class="hint" :class="{ invalid: !!bindingConfirmation && !matchingBinding }" aria-live="polite">
                {{ !bindingConfirmation ? '请再次输入密码。' : matchingBinding ? '两次输入一致。' : '两次输入的密码不一致。' }}
              </p>
            </div>
          </template>
          <div class="actions">
            <ElButton type="primary" native-type="submit" :loading="busy" :disabled="!canSaveBinding">{{ editingRemark ? '保存备注' : bindingTitle }}</ElButton>
            <ElButton :disabled="busy" @click="closeBinding">取消</ElButton>
          </div>
        </form>
      </AdminDialog>

      <AdminDialog v-if="revealTarget" title="查看绑定密码" @close="closeReveal">
        <div class="field">
          <p class="device-details">目标账号：<strong>{{ groupName(revealTarget.group) }}</strong></p>
          <ElAlert v-if="revealTarget.group.canReveal" title="HTTP 会明文传输密码。仅限可信内网直连，请勿通过公网、代理或穿透访问。" type="warning" :closable="false" show-icon />
        </div>
        <div v-if="!revealTarget.group.canReveal" class="form-stack">
          <p>旧版未保存可查看的密码。请先修改绑定密码，之后即可查看。已绑定设备无需重新绑定。</p>
          <div class="actions">
            <ElButton type="primary" @click="changeLegacyPassword(revealTarget.group)">修改绑定密码</ElButton>
            <ElButton @click="closeReveal">取消</ElButton>
          </div>
        </div>
        <div v-else-if="revealedPassword !== undefined" class="form-stack">
          <div class="field">
            <p>绑定密码：</p>
            <code class="revealed-password">{{ revealedPassword }}</code>
            <p class="hint">15 秒后自动关闭；窗口失焦、页面隐藏或退出时也会清除。</p>
          </div>
          <div class="actions"><ElButton @click="closeReveal">关闭</ElButton></div>
        </div>
        <div v-else class="form-stack">
          <ElAlert v-if="revealError" :title="revealError" type="error" :closable="false" show-icon />
          <p v-else-if="revealBusy" role="status">正在读取绑定密码…</p>
          <div class="actions"><ElButton @click="closeReveal">关闭</ElButton></div>
        </div>
      </AdminDialog>
    </template>
  </main>
</template>
