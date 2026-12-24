import type { Device, Group } from '../api'

function displayName(name: string, id: string) {
  const trimmed = name.trim()
  return trimmed === id ? '' : trimmed
}

export function groupRemark(group: Group) {
  return displayName(group.name, group.id)
}

export function groupName(group: Group) {
  const number = group.number ?? 0
  const label = `账号 ${String(Number.isSafeInteger(number) && number > 0 ? number : 1).padStart(2, '0')}`
  return groupRemark(group) || label
}

export function deviceName(device: Device) {
  return displayName(device.name, device.id) || '未命名设备'
}

export function createdTime(seconds?: number | null) {
  if (typeof seconds !== 'number' || seconds <= 0) return '未知'
  const date = new Date(seconds * 1000)
  if (!Number.isFinite(date.getTime())) return '未知'
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
}
