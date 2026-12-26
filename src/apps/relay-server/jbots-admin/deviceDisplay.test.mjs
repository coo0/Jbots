import assert from 'node:assert/strict'
import test from 'node:test'
import { deviceDetails, controlLabel, deviceIcon, deviceLabel, deviceStatus } from './src/utils/deviceDisplay.ts'

test('Android registration is a controller even with no kind, misleading name or stale report', () => {
  const legacy = { id: 'a', name: 'Office tablet', os: 'Android 15', remoteControlAllowed: false }
  assert.equal(deviceIcon(legacy), 'android')
  assert.equal(deviceLabel(legacy), 'Android 15 移动设备')
  assert.equal(controlLabel(legacy), '')
  const mobile = { ...legacy, deviceKind: 'mobile', os: 'Android' }
  assert.equal(deviceLabel(mobile), 'Android 移动设备')
  assert.equal(deviceIcon({ ...mobile, deviceFormFactor: 'unknown' }), 'android')
  assert.equal(deviceIcon({ ...mobile, deviceFormFactor: 'phone' }), 'phone')
  assert.equal(deviceLabel({ ...mobile, deviceFormFactor: 'tablet' }), 'Android 平板')
  assert.equal(controlLabel({ ...mobile, os: null, remoteControlAllowed: true }), '')
  assert.equal(controlLabel({ ...mobile, deviceKind: 'watch' }), '')
})

test('permission status is independent of desktop presence and missing reports', () => {
  const desktop = { id: 'd', name: 'Android phone', deviceKind: 'desktop', online: true }
  assert.equal(deviceIcon(desktop), 'computer')
  assert.equal(controlLabel(desktop), '远程控制权限未上报')
  assert.equal(controlLabel({ ...desktop, remoteControlAllowed: false }), '禁止远程控制')
  assert.equal(controlLabel({ ...desktop, remoteControlAllowed: true, online: false }), '上次上报：允许远程控制')
  assert.equal(controlLabel({ id: 'e', name: 'Unlinked' }), '')
})

test('desktop badge keeps presence and reported permission independent', () => {
  const desktop = { id: 'pc', name: '电脑', deviceKind: 'desktop' }
  for (const [online, allowed, presence, control, label] of [
    [true, true, 'online', 'allowed', '在线 · 允许远程控制'],
    [true, false, 'online', 'denied', '在线 · 禁止远程控制'],
    [false, true, 'offline', 'allowed', '离线 · 上次上报：允许远程控制'],
    [false, false, 'offline', 'denied', '离线 · 上次上报：禁止远程控制'],
    [true, null, 'online', 'unknown', '在线 · 远程控制权限未上报'],
    [false, undefined, 'offline', 'unknown', '离线 · 远程控制权限未上报'],
    [null, false, 'unknown', 'denied', '在线状态未知 · 上次上报：禁止远程控制'],
    [undefined, null, 'unknown', 'unknown', '在线状态未知 · 远程控制权限未上报'],
  ]) {
    assert.deepEqual(deviceStatus({ ...desktop, online, remoteControlAllowed: allowed }), { presence, control, label })
  }
})

test('mobile badge uses only presence and never infers a form factor from its name or OS', () => {
  const android = { id: 'mobile', name: 'Android tablet', os: 'Android 15', remoteControlAllowed: true }
  assert.equal(deviceIcon(android), 'android')
  assert.equal(deviceIcon({ ...android, device_form_factor: 'phone' }), 'phone')
  assert.equal(deviceIcon({ ...android, device_form_factor: 'tablet' }), 'tablet')
  assert.equal(deviceIcon({ ...android, device_form_factor: 'other' }), 'android')
  assert.equal(deviceIcon({ id: 'watch', name: '手表', deviceKind: 'watch', device_form_factor: 'tablet' }), 'watch')
  for (const [online, presence, label] of [[true, 'online', '在线'], [false, 'offline', '离线'], [null, 'unknown', '在线状态未知']]) {
    assert.deepEqual(deviceStatus({ ...android, online }), { presence, control: null, label })
  }
})

test('unknown platform is not assigned desktop permissions, but known legacy desktops are preserved', () => {
  const device = { id: 'legacy', name: 'Windows desktop', os: 'Something else', remoteControlAllowed: false }
  assert.equal(deviceIcon(device), 'device')
  assert.deepEqual(deviceStatus(device), { presence: 'unknown', control: null, label: '在线状态未知' })
  assert.equal(deviceIcon({ ...device, os: 'Linux 6' }), 'computer')
  assert.equal(deviceIcon({ ...device, os: 'Linux 6', deviceKind: 'other' }), 'device')
})

test('inline metadata keeps all four fields in order even for legacy devices', () => {
  const device = { id: 't', name: 'Test', deviceKind: 'mobile', device_form_factor: 'tablet', os: 'Android 15', version: '2.0.0' }
  assert.equal(deviceDetails(device, '2026-12-24 16:30:00'), '平板 · Android 15 · 客户端 2.0.0 · 最后在线 2026-12-24 16:30:00')
  assert.equal(deviceDetails({ ...device, version: '2.0.7', versionCode: '9007199254740993' }, '未知'), '平板 · Android 15 · 客户端 2.0.7 · 构建号 9007199254740993 · 最后在线 未知')
  assert.equal(deviceDetails({ id: 'd', name: 'Desk', deviceKind: 'desktop' }, '未知'), '电脑 · 系统未知 · 客户端 未知 · 最后在线 未知')
})
