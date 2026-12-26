<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { ElAlert, ElButton, ElInput } from 'element-plus'
import {
  checkFnosUpdate, getGateway, HttpError, isGatewayPath, listGroups,
  migrateLegacyBindings, post, revealBinding, type Device, type GatewayInfo, type Group,
} from './api'
import './styles/style.css'
import AdminDialog from './components/AdminDialog.vue'
import AccountsView from './views/AccountsView.vue'
import LoginView from './views/LoginView.vue'
import { deviceName, groupName, groupRemark } from './utils/display'

const gatewayMode = isGatewayPath(window.location.pathname)
const insecureTransport = window.location.protocol !== 'https:'
const brandIcon = './assets/icon.png'
const gateway = shallowRef<GatewayInfo>()
const migrationOpen = ref(false)
const migrationPassword = ref('')
let migrationOffered = false
let recheckAfterRestore = false
const settingsOpen = ref(false)
const phase = ref<'checking' | 'unavailable' | 'login' | 'ready'>('checking')
const busy = ref(false)
const stale = ref(false)
const error = ref('')
const notice = ref('')
const groups = shallowRef<Group[]>([])
const fnosVersion = ref<string | null>(null)
const pollFailed = ref(false)
const accountUnavailable = computed(() => stale.value || pollFailed.value)
const deviceCounts = computed(() => {
  const devices = groups.value.flatMap(group => group.devices)
  return { online: devices.filter(device => device.online === true).length, total: devices.length }
})
const canCheckUpdate = computed(() => phase.value === 'ready' && (gatewayMode || Boolean(fnosVersion.value)))
const availableVersion = ref<string | null>(null)
const updateStatus = ref<'current' | 'failed'>()
const checkingUpdate = ref(false)
let updateRequest: AbortController | undefined
let updateTimer: number | undefined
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
  if (bindingGroup.value && accountUnavailable.value) return false
  if (editingRemark.value) return validRemark.value
  return validBinding.value && (bindingTarget.value?.mode !== 'create' || validRemark.value)
})

function clearPasswords() {
  password.value = ''
  bindingPassword.value = ''
  bindingConfirmation.value = ''
  migrationPassword.value = ''
}

function closeBinding() {
  if (bindingTarget.value) error.value = ''
  bindingTarget.value = undefined
  bindingName.value = ''
  clearPasswords()
}

function openBinding(target: BindingTarget) {
  if (phase.value !== 'ready' || busy.value || bindingTarget.value || revealTarget.value) return
  if (target.mode !== 'create' && (accountUnavailable.value || !groups.value.includes(target.group))) return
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
  if (phase.value !== 'ready' || busy.value || accountUnavailable.value || bindingTarget.value || revealTarget.value) return
  if (!group.hasBinding || !groups.value.includes(group)) return
  revealTarget.value = { group, controller: new AbortController() }
  if (group.canReveal !== true) return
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
    if (handleAccessError(cause)) return
    switch (status) {
      case 403: revealError.value = '当前会话无权查看此密码。'; break
      case 429: revealError.value = '查看请求过于频繁，请稍后再试。'; break
      case 409: revealError.value = '此密码当前无法查看，请刷新账号列表后重试。'; break
      default: revealError.value = `无法查看绑定密码：${describe(cause)}`
    }
  } finally {
    if (revealTarget.value === target) revealBusy.value = false
  }
}

function endSession() {
  phase.value = gatewayMode ? 'unavailable' : 'login'
  gateway.value = undefined
  migrationOpen.value = false
  settingsOpen.value = false
  removal.value = undefined
  resetUpdate()
  closeReveal()
  closeBinding()
  groups.value = []
  fnosVersion.value = null
  stale.value = false
  username.value = ''
  notice.value = ''
}

function handleAccessError(cause: unknown): boolean {
  if (!(cause instanceof HttpError) || (cause.status !== 401 && !(gatewayMode && cause.status === 403))) return false
  endSession()
  error.value = !gatewayMode ? '会话已失效，请重新登录。'
    : cause.status === 403 ? '仅飞牛管理员可访问 JBots Server。'
      : '飞牛会话已失效，请登录飞牛并从应用中心重新打开 JBots Server。'
  return true
}

function describe(cause: unknown) {
  if (!(cause instanceof HttpError)) return '无法连接服务或读取响应，请稍后重试。'
  switch (cause.status) {
    case 400: return '请求无效，请刷新页面后重试。'
    case 409: return '此绑定密码已存在，请使用其他密码。'
    case 422: return '备注无效。去除首尾空白后，备注不得超过 80 个字符，也不能包含控制字符。'
    case 428: return '飞牛网关未能验证请求来源，请刷新管理台后重试。'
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
    if (!loginAttempt && handleAccessError(cause)) return
    if (loginAttempt && cause instanceof HttpError && [401, 403].includes(cause.status)) {
      error.value = '登录失败，请核对用户名和密码。'
    } else {
      error.value = `${label}：${describe(cause)}`
    }
  } finally {
    busy.value = false
    if (recheckAfterRestore) {
      recheckAfterRestore = false
      endSession()
      void checkSession()
    }
  }
}

const visible = ref(!document.hidden)
// Dialogs keep references to the selected rows. Never replace them during an edit or a mutation.
watch(() => visible.value && phase.value === 'ready' && !busy.value && !stale.value &&
  !bindingTarget.value && !revealTarget.value && !removal.value && !migrationOpen.value && !settingsOpen.value, (enabled, _, onCleanup) => {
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
      groups.value = next.groups
      fnosVersion.value = next.fnosVersion
      pollFailed.value = false
    } catch (cause) {
      if (!pending) return
      if (!handleAccessError(cause)) pollFailed.value = true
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
  const sessionPhase = phase.value
  if (sessionPhase !== 'ready' && sessionPhase !== 'checking') return
  closeReveal()
  pollFailed.value = false
  stale.value = true
  const next = await listGroups()
  if (phase.value !== sessionPhase) return
  groups.value = next.groups
  fnosVersion.value = next.fnosVersion
  stale.value = false
  phase.value = 'ready'
}

function checkSession() {
  return run('无法加载账号列表', async () => {
    phase.value = 'checking'
    try {
      if (gatewayMode) gateway.value = await getGateway()
      await loadGroups()
      if (gateway.value?.migrationRequired && !migrationOffered) openMigration()
    } catch (cause) {
      if (!gatewayMode && cause instanceof HttpError && [401, 403].includes(cause.status)) {
        endSession()
      } else {
        phase.value = 'unavailable'
        throw cause
      }
    }
  })
}

function login() {
  if (gatewayMode || phase.value !== 'login' || busy.value || !username.value.trim() || !password.value) return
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
  if (gatewayMode) return
  closeReveal()
  return run('退出失败', async () => {
    closeBinding()
    await post('logout', {})
    endSession()
  })
}

function refresh() {
  return run('无法刷新账号列表', async () => {
    stale.value = true
    if (gatewayMode) {
      const next = await getGateway()
      if (phase.value !== 'ready') return
      gateway.value = next
    }
    await loadGroups()
  })
}

function openMigration() {
  if (phase.value !== 'ready' || !gateway.value?.migrationRequired) return
  migrationOffered = true
  error.value = ''
  migrationOpen.value = true
}

function closeMigration() {
  migrationOpen.value = false
  migrationPassword.value = ''
  error.value = ''
}

function migrate() {
  const current = gateway.value
  if (phase.value !== 'ready' || !current?.migrationRequired || !migrationOpen.value || busy.value || !migrationPassword.value) return
  const password = migrationPassword.value
  return run('无法迁移旧版绑定密码', async () => {
    migrationPassword.value = ''
    try {
      await migrateLegacyBindings(password)
    } catch (cause) {
      if (cause instanceof HttpError && cause.status === 401) {
        // The migration endpoint also returns 401 for an incorrect legacy password.
        // Recheck the gateway before showing a credential error or retaining any account data.
        try {
          const next = await getGateway()
          if (phase.value !== 'ready') return
          gateway.value = next
        } catch (accessError) {
          if (handleAccessError(accessError)) return
          endSession()
          throw accessError
        }
        if (!gateway.value.migrationRequired) {
          closeMigration()
          await reloadAfterMutation()
        } else {
          error.value = '旧版管理密码不正确，原有数据未更改。'
        }
        return
      }
      if (cause instanceof HttpError && [400, 409, 422].includes(cause.status)) {
        error.value = '迁移未完成，请核对旧版管理密码，或刷新以确认是否已迁移。'
        return
      }
      throw cause
    }
    if (phase.value !== 'ready') return
    gateway.value = { ...current, migrationRequired: false }
    closeMigration()
    notice.value = '迁移完成，原有账号和设备已保留。'
    await reloadAfterMutation()
  })
}

function clearUpdateStatus() {
  window.clearTimeout(updateTimer)
  updateTimer = undefined
  updateStatus.value = undefined
}

function resetUpdate() {
  updateRequest?.abort()
  updateRequest = undefined
  checkingUpdate.value = false
  availableVersion.value = null
  clearUpdateStatus()
}

function showUpdateStatus(status: 'current' | 'failed') {
  updateStatus.value = status
  updateTimer = window.setTimeout(clearUpdateStatus, 5_000)
}

async function checkUpdate(manual: boolean) {
  if (!canCheckUpdate.value || checkingUpdate.value) return
  // A manual check takes precedence over an in-flight automatic check.
  updateRequest?.abort()
  const request = new AbortController()
  updateRequest = request
  checkingUpdate.value = manual
  clearUpdateStatus()
  try {
    const { version, cached } = await checkFnosUpdate(manual, request.signal)
    if (updateRequest !== request) return
    availableVersion.value = version
    if (version === null && (manual || !cached)) showUpdateStatus('current')
  } catch (cause) {
    if (updateRequest !== request || handleAccessError(cause)) return
    showUpdateStatus('failed')
  } finally {
    if (updateRequest === request) {
      updateRequest = undefined
      checkingUpdate.value = false
    }
  }
}

watch(canCheckUpdate, enabled => {
  if (enabled) void checkUpdate(false)
  else resetUpdate()
})

async function reloadAfterMutation(refreshMigration = false) {
  try {
    await loadGroups()
  } catch (cause) {
    if (handleAccessError(cause)) return
    error.value = `账号列表未更新：${describe(cause)} 请刷新后再操作。`
    return
  }
  if (phase.value === 'ready' && refreshMigration && gateway.value?.migrationRequired) {
    try {
      const next = await getGateway()
      if (phase.value === 'ready') gateway.value = next
    } catch (cause) {
      if (!handleAccessError(cause)) error.value = '无法刷新旧密码迁移状态，请手动刷新。'
    }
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
    await reloadAfterMutation(target.mode === 'existing')
  })
}

function requestRemoval(group: Group, device?: Device) {
  if (phase.value !== 'ready' || busy.value || accountUnavailable.value || !groups.value.includes(group)) return
  error.value = ''
  removal.value = { group, device }
}

function confirmRemoval() {
  const target = removal.value
  if (!target || busy.value || accountUnavailable.value || phase.value !== 'ready') return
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
    await reloadAfterMutation(!device)
  })
}

function migrateFromReveal() {
  closeReveal()
  openMigration()
}

function changeLegacyPassword(group: Group) {
  closeReveal()
  openBinding({ mode: 'existing', group })
}

function onPageHide() {
  resetUpdate()
  closeReveal()
  clearPasswords()
}

function onVisibilityChange() {
  visible.value = !document.hidden
  if (document.hidden) {
    closeReveal()
    migrationPassword.value = ''
  }
}

function onPageShow(event: PageTransitionEvent) {
  if (!event.persisted) return
  endSession()
  if (busy.value) {
    phase.value = 'checking'
    recheckAfterRestore = true
  } else {
    void checkSession()
  }
}

onMounted(() => {
  window.addEventListener('blur', closeReveal)
  window.addEventListener('pagehide', onPageHide)
  window.addEventListener('pageshow', onPageShow)
  document.addEventListener('visibilitychange', onVisibilityChange)
  void checkSession()
})
onUnmounted(() => {
  window.removeEventListener('blur', closeReveal)
  window.removeEventListener('pagehide', onPageHide)
  window.removeEventListener('pageshow', onPageShow)
  document.removeEventListener('visibilitychange', onVisibilityChange)
  onPageHide()
})
</script>

<template>
  <main class="shell">
    <header v-if="phase !== 'ready'" class="page-header" :class="{ 'login-header': phase === 'login' }">
      <div class="brand">
        <img class="brand-mark" :src="brandIcon" alt="" width="44" height="44" />
        <h1>JBots Server</h1>
      </div>
    </header>

    <ElAlert v-if="error && !bindingTarget && !removal && !migrationOpen" :title="error" type="error" :closable="false" show-icon />
    <ElAlert v-if="notice" :title="notice" type="success" :closable="false" show-icon />

    <p v-if="phase === 'checking'" class="status muted" role="status">{{ gatewayMode ? '正在加载飞牛管理台…' : '正在检查登录状态…' }}</p>
    <div v-else-if="phase === 'unavailable'" class="status">
      <ElButton :disabled="busy" @click="checkSession">重新加载</ElButton>
    </div>

    <LoginView
      v-else-if="phase === 'login'" v-model:username="username" v-model:password="password"
      :busy="busy" @login="login"
    />

    <template v-else>
      <header class="panel server-summary">
        <div class="brand summary-brand">
          <img class="brand-mark" :src="brandIcon" alt="" width="44" height="44" />
          <div>
            <h1>JBots Server</h1>
            <div class="muted summary-detail">
              <span v-if="accountUnavailable">状态待确认</span>
              <span v-else class="running">管理接口可用</span>
              <div class="summary-version">
                <span v-if="fnosVersion">v{{ fnosVersion }}</span>
                <ElButton
                  v-if="availableVersion" tag="a" type="danger" size="small" class="update-download"
                  :href="`https://github.com/coo0/Jbots/releases/tag/jbots-v${availableVersion}`" target="_blank" rel="noopener noreferrer"
                >↓ 下载 v{{ availableVersion }}</ElButton>
                <span class="update-status" :class="updateStatus" role="status">{{ updateStatus === 'current' ? '已是最新版本' : updateStatus === 'failed' ? '检查失败' : '' }}</span>
              </div>
            </div>
          </div>
        </div>
        <div v-if="gateway" class="summary-stat"><small>中转端口</small><strong>{{ gateway.port }}</strong></div>
        <div class="summary-stat"><small>在线设备</small><strong>{{ accountUnavailable ? '—' : deviceCounts.online }} <small v-if="!accountUnavailable">/ {{ deviceCounts.total }}</small></strong></div>
        <div class="actions">
          <ElButton
            v-if="gatewayMode || fnosVersion !== null" plain class="update-check"
            :disabled="busy || !canCheckUpdate || checkingUpdate" @click="checkUpdate(true)"
          >{{ checkingUpdate ? '检查中…' : '检查更新' }}</ElButton>
          <ElButton v-if="gateway" plain :disabled="busy" aria-label="应用设置" title="应用设置" @click="settingsOpen = true">
            <svg width="18" height="18" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.8" fill="none" aria-hidden="true">
              <path d="M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2M19 12a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-5 0a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z" />
            </svg>
          </ElButton>
          <ElButton v-if="!gatewayMode" plain :disabled="busy" @click="logout">退出登录</ElButton>
        </div>
      </header>

      <div v-if="gateway?.migrationRequired" class="migration-notice">
        <span>仅查看可恢复的旧版绑定密码需要迁移。新增、修改和查看新密码不受影响。</span>
        <ElButton plain :disabled="busy" @click="openMigration">继续迁移</ElButton>
      </div>

      <AdminDialog v-if="settingsOpen && gateway" title="应用设置" @close="settingsOpen = false">
        <p>由飞牛管理员会话授权，无需单独设置管理账号或 Web 端口。</p>
        <p class="panel-description">当前中转端口：<strong>{{ gateway.port }}</strong></p>
        <p class="panel-description muted">请前往飞牛应用中心修改中转端口。修改后，客户端与内网穿透配置均需使用新端口；请勿将管理接口用于穿透。</p>
        <div class="actions form-stack"><ElButton @click="settingsOpen = false">关闭</ElButton></div>
      </AdminDialog>

      <AdminDialog v-if="migrationOpen" title="迁移旧版绑定密码" :busy="busy" @close="closeMigration">
        <p>使用旧版管理密码恢复查看可迁移的旧版绑定密码。可跳过，现有设备连接不受影响。</p>
        <form class="form-stack" autocomplete="off" @submit.prevent="migrate">
          <ElAlert v-if="error" :title="error" type="error" :closable="false" show-icon />
          <p v-if="insecureTransport" class="hint">当前不是 HTTPS，请仅在可信网络内操作。</p>
          <div class="field">
            <label for="migration-password">旧版管理密码</label>
            <ElInput id="migration-password" v-model="migrationPassword" type="password" autocomplete="off" :disabled="busy" />
          </div>
          <div class="actions">
            <ElButton :disabled="busy" @click="closeMigration">稍后再说</ElButton>
            <ElButton type="primary" native-type="submit" :loading="busy" :disabled="!migrationPassword">完成迁移</ElButton>
          </div>
        </form>
      </AdminDialog>

      <AccountsView
        :groups="groups" :busy="busy" :stale="stale" :poll-failed="pollFailed"
        @refresh="refresh" @create="openBinding({ mode: 'create' })" @binding="openBinding" @reveal="openReveal" @remove="requestRemoval"
      />

      <AdminDialog
        v-if="removal" :title="removal.device ? '移除设备' : '删除账号'" :busy="busy"
        @close="removal = undefined; error = ''"
      >
        <p class="device-details">目标账号：<strong>{{ groupName(removal.group) }}</strong></p>
        <div class="form-stack">
          <ElAlert v-if="error" :title="error" type="error" :closable="false" show-icon />
          <p v-if="removal.device">移除「{{ deviceName(removal.device) }}」后，这台设备需要重新绑定才能加入。</p>
          <p v-else>删除后，该账号下 {{ removal.group.devices.length }} 台设备的授权都会被移除。此操作无法恢复。</p>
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
          <ElAlert v-if="revealTarget.group.canReveal && insecureTransport" title="HTTP 会明文传输密码。仅限可信内网直连，请勿通过公网、代理或穿透访问。" type="warning" :closable="false" show-icon />
        </div>
        <p v-if="typeof revealTarget.group.canReveal !== 'boolean'" class="muted panel-description">服务端未确认此密码可查看，暂不可显示。</p>
        <div v-else-if="revealTarget.group.canReveal === false" class="form-stack">
          <p v-if="gateway?.migrationRequired">此密码暂不可查看。若属于待迁移的旧版密码，可尝试迁移；也可以直接修改绑定密码。已绑定设备无需重新绑定。</p>
          <p v-else>此密码无法查看。修改绑定密码后即可查看新密码，已绑定设备无需重新绑定。</p>
          <div class="actions">
            <ElButton v-if="gateway?.migrationRequired" @click="migrateFromReveal">迁移旧版密码</ElButton>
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
