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
  versionCode?: string | null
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
  readonly status: number

  constructor(status: number) {
    super(`请求失败（HTTP ${status}）`)
    this.status = status
  }
}

let gatewayCsrf = ''
const gatewayPath = '/app/jbots-relay'

export function isGatewayPath(pathname: string): boolean {
  return pathname === gatewayPath || pathname.startsWith(`${gatewayPath}/`)
}

async function request(action: string, options?: RequestInit): Promise<Response> {
  const gateway = isGatewayPath(window.location.pathname)
  const response = await fetch(`${gateway ? gatewayPath : '/admin'}/api/${action}`, {
    credentials: 'same-origin',
    mode: 'same-origin',
    referrerPolicy: 'same-origin',
    cache: 'no-store',
    redirect: gateway ? 'manual' : 'error',
    ...options,
  })
  if (response.type === 'opaqueredirect') throw new HttpError(401)
  if (!response.ok) throw new HttpError(response.status)
  return response
}

export interface GatewayInfo {
  port: number
  migrationRequired: boolean
}

export async function getGateway(): Promise<GatewayInfo> {
  const response = await request('gateway')
  const data = await response.json() as (Partial<GatewayInfo> & { csrf?: string }) | null
  if (typeof data?.port !== 'number' || !Number.isInteger(data.port) || data.port < 1 || data.port > 65535 ||
      typeof data.migrationRequired !== 'boolean') {
    throw new Error('网关信息响应无效')
  }
  gatewayCsrf = typeof data.csrf === 'string' ? data.csrf : ''
  return { port: data.port, migrationRequired: data.migrationRequired }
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
    headers: { 'Content-Type': 'application/json', 'X-JBots-Admin': '1',
      ...(gatewayCsrf && isGatewayPath(window.location.pathname) ? { 'X-JBots-CSRF': gatewayCsrf } : {}),
    },
    body: JSON.stringify(body),
    signal,
  })
}

export async function post<A extends keyof AdminRequests>(action: A, body: AdminRequests[A]): Promise<void> {
  await postRequest(action, body)
}

export async function migrateLegacyBindings(password: string): Promise<void> {
  const response = await postRequest('migrate', { password })
  if (response.status !== 204) throw new Error('迁移响应无效')
}

export async function revealBinding(group: string, signal: AbortSignal): Promise<string> {
  const data = await (await postRequest('reveal', { group }, signal)).json() as { password?: unknown } | null
  if (typeof data?.password !== 'string') throw new Error('绑定密码响应无效')
  return data.password
}

export async function checkFnosUpdate(manual: boolean, signal: AbortSignal): Promise<{ version: string | null; cached: boolean }> {
  const data = await (await postRequest('updates/check', { manual }, signal)).json() as { version?: unknown; cached?: unknown } | null
  if (!data || typeof data.cached !== 'boolean' ||
      (data.version !== null && (typeof data.version !== 'string' || !/^\d+\.\d+\.\d+$/.test(data.version)))) {
    throw new Error('更新检查响应无效')
  }
  return { version: data.version, cached: data.cached }
}
