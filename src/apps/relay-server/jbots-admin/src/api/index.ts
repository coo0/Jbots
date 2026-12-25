export interface Device {
  id: string
  name: string
  deviceKind?: string | null
  deviceFormFactor?: string | null
  device_form_factor?: string | null
  online?: boolean | null
  remoteControlAllowed?: boolean | null
  os?: string | null
  version?: string | null
  lastSeenAt?: number | null
}

export interface Group {
  id: string
  name: string
  number?: number
  createdAt?: number | null
  enabled: boolean
  approvalRequired: boolean
  hasBinding: boolean
  canReveal?: boolean
  devices: Device[]
  pending: Device[]
}

interface AdminRequests {
  login: { username: string; password: string }
  binding:
    | { create: true; name?: string; password: string; group?: never }
    | { group: string; password: string; create?: never; name?: never }
  remark: { group: string; name: string }
  revoke: { group: string; request: string }
  delete: { group: string }
  logout: Record<string, never>
}

export class HttpError extends Error {
  constructor(readonly status: number) {
    super(`请求失败（HTTP ${status}）`)
  }
}

async function request(action: string, options?: RequestInit): Promise<Response> {
  const response = await fetch(`/admin/api/${action}`, {
    credentials: 'same-origin',
    cache: 'no-store',
    redirect: 'error',
    ...options,
  })
  if (!response.ok) throw new HttpError(response.status)
  return response
}

export async function listGroups(signal?: AbortSignal): Promise<{ groups: Group[]; fnosVersion: string | null }> {
  const response = await request('groups', { signal })
  const data = await response.json() as { groups?: Group[] } | null
  if (!Array.isArray(data?.groups) || !data.groups.every(group =>
    typeof group?.id === 'string' && typeof group.name === 'string' && Array.isArray(group.devices) &&
    group.devices.every((device: Device) => typeof device?.id === 'string' && typeof device.name === 'string')
  )) throw new Error('设备列表响应无效')
  return { groups: data.groups, fnosVersion: response.headers.get('x-jbots-fnos-version') }
}

function postRequest(action: string, body: object, signal?: AbortSignal) {
  return request(action, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-JBots-Admin': '1' },
    body: JSON.stringify(body),
    signal,
  })
}

export async function post<A extends keyof AdminRequests>(action: A, body: AdminRequests[A]): Promise<void> {
  await postRequest(action, body)
}

export async function revealBinding(group: string, signal: AbortSignal): Promise<string> {
  const data = await (await postRequest('reveal', { group }, signal)).json() as { password?: unknown } | null
  if (typeof data?.password !== 'string') throw new Error('绑定密码响应无效')
  return data.password
}

const updateStatuses = ['disabled', 'current', 'manual', 'paused', 'outsideRollout', 'failed', 'busy'] as const

export interface UpdateReport {
  status: typeof updateStatuses[number]
  checkedAt: number | null
  version: string | null
  build: number | null
  notes: string | null
  url: string | null
  error: string | null
}

export async function downloadFnosUpdate(url: string, signal: AbortSignal): Promise<string> {
  const response = await postRequest('updates/download', { url }, signal)
  const digest = response.headers.get('x-jbots-sha256')
  const filename = url.slice(url.lastIndexOf('/') + 1)
  if (!digest || !/^[0-9a-f]{64}$/.test(digest) ||
      response.headers.get('content-type') !== 'application/octet-stream' ||
      response.headers.get('content-disposition') !== `attachment; filename="${filename}"`) {
    throw new Error('更新包响应无效')
  }
  const blob = await response.blob()
  if (!blob.size || blob.size !== Number(response.headers.get('content-length'))) throw new Error('更新包不完整')
  signal.throwIfAborted()
  const link = document.createElement('a')
  link.href = URL.createObjectURL(blob)
  link.download = filename
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(link.href), 60_000)
  return digest
}

export async function checkFnosUpdate(): Promise<UpdateReport> {
  const data = await (await postRequest('updates/check', {})).json() as UpdateReport | null
  if (!data || !updateStatuses.includes(data.status) ||
      ![data.version, data.notes, data.url, data.error].every(value => value === null || typeof value === 'string') ||
      ![data.checkedAt, data.build].every(value => value === null || Number.isSafeInteger(value))) {
    throw new Error('更新检查响应无效')
  }
  return data
}
