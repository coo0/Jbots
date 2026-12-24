<script setup lang="ts">
import { ElButton, ElCard } from 'element-plus'
import type { Device, Group } from '../api'
import DeviceRow from '../components/DeviceRow.vue'
import { createdTime, groupName } from '../utils/display'

defineProps<{ groups: Group[]; busy: boolean; stale: boolean; pollFailed: boolean }>()
const emit = defineEmits<{
  refresh: []
  reveal: [group: Group]
  binding: [target: { mode: 'remark' | 'existing'; group: Group }]
  remove: [group: Group, device?: Device]
}>()
</script>

<template>
  <div class="section-header">
    <h2>账号与设备</h2>
    <ElButton text :disabled="busy" @click="emit('refresh')">刷新</ElButton>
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
              :disabled="busy || stale" @click="emit('reveal', group)"
            >
              <svg width="19" height="19" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.8" fill="none" aria-hidden="true">
                <path d="M2 12Q12 -3 22 12Q12 27 2 12Z" />
                <circle cx="12" cy="12" r="3" />
              </svg>
            </ElButton>
          </div>
        </div>
        <div class="actions">
          <ElButton plain :disabled="busy || stale" @click="emit('binding', { mode: 'remark', group })">修改备注</ElButton>
          <ElButton v-if="typeof group.hasBinding === 'boolean'" plain :disabled="busy || stale" @click="emit('binding', { mode: 'existing', group })">
            {{ group.hasBinding ? '修改绑定密码' : '设置绑定密码' }}
          </ElButton>
          <ElButton type="danger" plain :disabled="busy || stale" @click="emit('remove', group)">删除账号</ElButton>
        </div>
      </div>
      <p v-if="typeof group.hasBinding !== 'boolean'" class="muted panel-description">服务端未返回绑定状态，暂不能设置或修改此账号的绑定密码。</p>
      <p class="panel-description muted">已绑定设备（{{ group.devices.length }} 台）</p>
      <ul v-if="group.devices.length" class="device-list">
        <DeviceRow
          v-for="device in group.devices" :key="device.id" :device="device" :disabled="busy || stale"
          @remove="emit('remove', group, device)"
        />
      </ul>
      <p v-else class="empty-state muted">还没有绑定设备。</p>
    </section>
  </ElCard>
</template>
