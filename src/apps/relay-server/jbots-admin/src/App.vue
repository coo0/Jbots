<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { ElAlert, ElButton, ElCard, ElInput } from 'element-plus'
import { checkFnosUpdate, downloadFnosUpdate, HttpError, listGroups, post, revealBinding, type Device, type Group, type UpdateReport } from './api'
import './styles/style.css'
import AdminDialog from './components/AdminDialog.vue'
import AccountsView from './views/AccountsView.vue'
import LoginView from './views/LoginView.vue'
import { createdTime, deviceName, groupName, groupRemark } from './utils/display'

const phase = ref<'checking' | 'unavailable' | 'login' | 'ready'>('checking')
const busy = ref(false)
const stale = ref(false)
const error = ref('')
const notice = ref('')
const groups = shallowRef<Group[]>([])
const fnosVersion = ref<string | null>(null)
const updateReport = shallowRef<UpdateReport>()
const checkingUpdate = ref(false)
const downloading = shallowRef<AbortController>()
const verifiedDigest = ref('')
const updateLabels: Record<UpdateReport['status'], string> = {
  disabled: '未配置可信更新源',
  current: '已是最新版本',
  manual: '发现新版，仅支持手动升级',
  paused: '此更新已暂停',
  outsideRollout: '此设备暂未纳入发布范围',
  failed: '无法确认是否有新版',
  busy: '已有检查正在进行，请稍后重试',
}
const updateErrors: Record<string, string> = {
  configuration: '可信更新源与公钥配置不正确。',
  network: '飞牛无法访问可信更新源，请检查网络后重试。',
  time: '更新目录尚未生效或已过期，请核对飞牛系统时间。',
  signature: '无法通过更新目录的签名验证。',
  rollback: '更新目录版本不可信，已拒绝使用。',
  installed: '无法确认本机安装包版本。',
  catalog: '更新目录无效或不含适用的安装包。',
  storage: '无法读取或保存本机更新状态，请检查服务端存储。',
}
const updateError = computed(() => {
  const code = updateReport.value?.error
  return code ? (Object.hasOwn(updateErrors, code) ? updateErrors[code] : code) : ''
})
const updateUrl = computed(() => {
  const report = updateReport.value
  const url = report?.status === 'manual' ? report.url : null
  // The backend supplies a signed-catalog URL; only render official HTTPS FPK links.
  return url && /^https:\/\/github\.com\/coo0\/Jbots\/releases\/download\/jbots-v[A-Za-z0-9.+-]+\/JBots-Server-[A-Za-z0-9.+-]+-x86_64-debug\.fpk$/.test(url)
    ? url : null
})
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
  fnosVersion.value = null
  verifiedDigest.value = ''
  updateReport.value = undefined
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
      groups.value = next.groups
      fnosVersion.value = next.fnosVersion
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
  const next = await listGroups()
  groups.value = next.groups
  fnosVersion.value = next.fnosVersion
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

function downloadUpdate() {
  const url = updateUrl.value
  if (phase.value !== 'ready' || !url) return
  return run('无法下载更新', async () => {
    const task = new AbortController()
    downloading.value = task
    verifiedDigest.value = ''
    try {
      verifiedDigest.value = await downloadFnosUpdate(url, task.signal)
    } catch (cause) {
      if (task.signal.aborted) notice.value = '已取消下载，当前服务未变更。'
      else if (cause instanceof HttpError && cause.status === 412) {
        updateReport.value = undefined
        error.value = '无法安全下载或验证 FPK，请检查网络和存储空间，重新检查版本后再试。'
      } else throw cause
    } finally {
      downloading.value = undefined
    }
  })
}

function checkUpdate() {
  if (phase.value !== 'ready' || !fnosVersion.value) return
  return run('无法检查更新', async () => {
    verifiedDigest.value = ''
    updateReport.value = undefined
    checkingUpdate.value = true
    try {
      updateReport.value = await checkFnosUpdate()
    } finally {
      checkingUpdate.value = false
    }
  })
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

function requestRemoval(group: Group, device?: Device) {
  error.value = ''
  removal.value = { group, device }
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
  downloading.value?.abort()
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

    <LoginView
      v-else-if="phase === 'login'" v-model:username="username" v-model:password="password"
      :busy="busy" @login="login"
    />

    <template v-else>
      <ElCard v-if="fnosVersion !== null" class="panel" shadow="never">
        <section aria-labelledby="fnos-update-title" :aria-busy="checkingUpdate">
          <div class="section-header">
            <h2 id="fnos-update-title">飞牛版本更新</h2>
            <ElButton plain :loading="checkingUpdate" :disabled="busy || !fnosVersion" @click="checkUpdate">检查更新</ElButton>
          </div>
          <div class="device-details">
            <p>本机版本：{{ fnosVersion || '未知' }}</p>
            <p>可用版本：{{ updateReport?.version ?? '—' }}</p>
            <p>检查时间：{{ updateReport?.checkedAt != null ? createdTime(updateReport.checkedAt) : '—' }}</p>
            <p class="muted" role="status">{{ checkingUpdate ? '正在检查更新…' : updateReport ? updateLabels[updateReport.status] : fnosVersion ? '尚未检查（仅手动）' : '无法确认本机版本，已停用更新检查。' }}</p>
          </div>
          <ElAlert v-if="updateError" :title="updateError" type="error" :closable="false" show-icon />
          <p v-if="updateReport?.error === 'network'" class="hint">可在联网电脑打开 <a href="https://github.com/coo0/Jbots/releases" target="_blank" rel="noopener noreferrer">官方发行页</a>，下载 FPK 并独立验签后在应用中心手动升级。飞牛未验证该文件。</p>
          <p v-if="updateReport?.notes" class="panel-description update-notes">版本说明：{{ updateReport.notes }}</p>
          <template v-if="updateUrl">
            <div class="actions">
              <ElButton type="primary" :disabled="busy" :loading="Boolean(downloading)" @click="downloadUpdate">由飞牛验证并下载 FPK</ElButton>
              <ElButton v-if="downloading" plain @click="downloading.abort()">取消下载</ElButton>
              <a :href="updateUrl" target="_blank" rel="noopener noreferrer">从 GitHub 直接下载（未经飞牛验证）</a>
            </div>
            <p v-if="verifiedDigest" class="panel-description update-notes" role="status">飞牛已验签，已交给浏览器保存。服务端 SHA256：{{ verifiedDigest }}</p>
            <p class="hint">管理台使用 HTTP，安装前请用独立可信的公钥和签名目录复验本地 FPK。升级会中断连接，请安排维护窗口，保留旧 FPK，停服并备份私有状态和权限。</p>
            <p class="hint">在飞牛应用中心选择手动安装同一应用（jbots-relay）的更高版本，不要卸载。升级后确认服务已启动，检查管理登录、端口、设备重连和分组隔离。</p>
            <p class="hint">升级失败时停止服务，保留当前状态和升级前快照。请先在隔离目录恢复验证，勿直接降级、覆盖数据库或重置证书。</p>
          </template>
          <ElAlert v-else-if="updateReport?.status === 'manual'" title="未收到安全的 FPK 链接，无法提供下载入口。" type="warning" :closable="false" show-icon />
        </section>
      </ElCard>

      <AccountsView
        :groups="groups" :busy="busy" :stale="stale" :poll-failed="pollFailed"
        @refresh="refresh" @binding="openBinding" @reveal="openReveal" @remove="requestRemoval"
      />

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
