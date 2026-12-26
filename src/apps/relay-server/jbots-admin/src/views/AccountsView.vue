<script setup lang="ts">
import { reactive } from 'vue'
import { ElButton } from 'element-plus'
import type { Device, Group } from '../api'
import DeviceRow from '../components/DeviceRow.vue'
import { createdTime, groupName } from '../utils/display'

defineProps<{ groups: Group[]; busy: boolean; stale: boolean; pollFailed: boolean }>()
const emit = defineEmits<{
  refresh: []
  create: []
  reveal: [group: Group]
  binding: [target: { mode: 'remark' | 'existing'; group: Group }]
  remove: [group: Group, device?: Device]
}>()
const collapsed = reactive(new Set<string>())
</script>

<template>
  <div class="section-header accounts-header">
    <h2>账号与设备</h2>
    <small v-if="!stale && !pollFailed" class="muted">{{ groups.length }} 个账号</small>
    <div class="actions">
      <ElButton text :disabled="busy" @click="emit('refresh')">
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
          <path d="M20 9A9 9 0 1 0 20 16M20 3v6h-6" />
        </svg>
        刷新
      </ElButton>
      <ElButton type="primary" :disabled="busy" @click="emit('create')">＋ 新增绑定密码</ElButton>
    </div>
  </div>
  <p v-if="stale" class="muted" role="status">{{ busy ? '正在刷新账号列表…' : '账号列表未更新，请刷新后再操作已有账号。' }}</p>
  <p v-else-if="pollFailed" class="muted" role="status">自动刷新失败，当前显示上次获取的数据，稍后会自动重试。</p>
  <p v-else-if="!groups.length" class="panel empty-state muted">还没有账号，请先新增绑定密码。</p>

  <article v-for="group in groups" :key="group.id" class="panel account-card" :aria-label="groupName(group)" :aria-busy="busy">
    <div class="account-head">
      <ElButton text class="collapse-button" :aria-expanded="!collapsed.has(group.id)"
        :aria-label="`${collapsed.has(group.id) ? '展开' : '收起'} ${groupName(group)} 的设备`"
        @click="collapsed.has(group.id) ? collapsed.delete(group.id) : collapsed.add(group.id)"
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
          <path :d="collapsed.has(group.id) ? 'm9 6 6 6-6 6' : 'm6 9 6 6 6-6'" />
        </svg>
      </ElButton>
      <div class="account-details">
        <div class="account-title">
          <h3>{{ groupName(group) }}</h3>
          <small class="muted">{{ group.devices.length }} 台设备 · 创建于 {{ createdTime(group.createdAt) }}</small>
        </div>
        <div class="binding-summary muted">
          <span>绑定密码　{{ group.hasBinding ? '••••••••' : group.hasBinding === false ? '未设置' : '未知' }}</span>
          <ElButton v-if="group.hasBinding" text circle class="reveal-button" aria-label="查看绑定密码" title="查看绑定密码"
            :disabled="busy || stale || pollFailed" @click="emit('reveal', group)"
          >
            <svg width="18" height="18" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.8" fill="none" aria-hidden="true">
              <path d="M2 12Q12 -3 22 12Q12 27 2 12Z" />
              <circle cx="12" cy="12" r="3" />
            </svg>
          </ElButton>
        </div>
      </div>
      <div class="actions">
        <ElButton plain :disabled="busy || stale || pollFailed" @click="emit('binding', { mode: 'remark', group })">修改备注</ElButton>
        <ElButton v-if="typeof group.hasBinding === 'boolean'" plain :disabled="busy || stale || pollFailed" @click="emit('binding', { mode: 'existing', group })">
          {{ group.hasBinding ? '修改密码' : '设置密码' }}
        </ElButton>
        <ElButton type="danger" text :disabled="busy || stale || pollFailed" @click="emit('remove', group)">删除账号</ElButton>
      </div>
    </div>
    <p v-if="typeof group.hasBinding !== 'boolean'" class="muted account-hint">服务端未返回绑定状态，暂不能设置或修改此账号的绑定密码。</p>
    <div v-if="!collapsed.has(group.id)" class="account-devices">
      <ul v-if="group.devices.length" class="device-list">
        <DeviceRow v-for="device in group.devices" :key="device.id" :device="device" :disabled="busy || stale || pollFailed"
          @remove="emit('remove', group, device)"
        />
      </ul>
      <p v-else class="empty-state muted">尚未绑定设备，请在客户端输入中转地址和绑定密码。</p>
    </div>
  </article>
</template>
