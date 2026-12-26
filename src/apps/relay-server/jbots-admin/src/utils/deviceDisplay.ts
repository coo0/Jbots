import type { Device } from '../api'

export function deviceIcon(device: Device) {
  const os = device.os?.trim() ?? ''
  if (device.deviceKind === 'watch') return 'watch'
  // Older servers only supply the combined OS and version, not a device kind.
  const android = /^android(?:\s|$)/i.test(os)
  const formFactor = device.device_form_factor ?? device.deviceFormFactor
  const mobileFormFactor = formFactor === 'tablet' || formFactor === 'phone'
  if (device.deviceKind === 'mobile' || android || /^(ios|ipados)(?:\s|$)/i.test(os) ||
      (!device.deviceKind && mobileFormFactor)) {
    if (mobileFormFactor) return formFactor
    return android ? 'android' : 'mobile'
  }
  if (device.deviceKind === 'desktop' || device.deviceKind === 'cli' ||
      (!device.deviceKind && /^(windows|macos|linux)(?:\s|$)/i.test(os))) return 'computer'
  return 'device'
}

function deviceKindLabel(device: Device) {
  const icon = deviceIcon(device)
  return { android: '移动设备', mobile: '移动设备', phone: '手机', tablet: '平板', watch: '手表', computer: '电脑', device: '设备' }[icon]
}

export function deviceLabel(device: Device) {
  return [device.os?.trim(), deviceKindLabel(device)].filter(Boolean).join(' ')
}

export function deviceDetails(device: Device, lastSeen: string) {
  return [deviceKindLabel(device), device.os?.trim() || '系统未知',
    `客户端 ${device.version?.trim() || '未知'}`,
    device.versionCode && `构建号 ${device.versionCode}`, `最后在线 ${lastSeen}`].filter(Boolean).join(' · ')
}

export function controlLabel(device: Device) {
  if (deviceIcon(device) !== 'computer') return ''
  if (typeof device.remoteControlAllowed !== 'boolean') return '远程控制权限未上报'
  const label = device.remoteControlAllowed ? '允许远程控制' : '禁止远程控制'
  return device.online === true ? label : `上次上报：${label}`
}

export function deviceStatus(device: Device) {
  const presence = device.online === true ? 'online' : device.online === false ? 'offline' : 'unknown'
  const control = deviceIcon(device) !== 'computer' ? null :
    device.remoteControlAllowed === true ? 'allowed' : device.remoteControlAllowed === false ? 'denied' : 'unknown'
  const presenceLabel = { online: '在线', offline: '离线', unknown: '在线状态未知' }[presence]
  return { presence, control, label: [presenceLabel, controlLabel(device)].filter(Boolean).join(' · ') }
}
