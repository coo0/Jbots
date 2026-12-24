<script setup lang="ts">
import { ElButton } from 'element-plus'
import type { Device } from '../api'
import { deviceIcon, deviceLabel, deviceDetails } from '../utils/deviceDisplay'
import { createdTime, deviceName } from '../utils/display'
import DeviceStatus from './DeviceStatus.vue'

defineProps<{ device: Device; disabled: boolean }>()
const emit = defineEmits<{ remove: [] }>()

const devicePaths = {
  android: 'M2 17a10 10 0 0 1 20 0ZM7 8 5 4m12 4 2-4M8 13h.1M16 13h.1',
  mobile: 'M6 3h12v18H6zM10 17h4',
  phone: 'M8 2h8a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2ZM11 18h2',
  tablet: 'M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM18 11v2',
  watch: 'M5 6h14v12H5zM8 6V2h8v4m0 12v4H8v-4',
  computer: 'M2 3h20v14H2zM8 21h8m-4-4v4',
  device: 'M4 4h16v16H4zM8 9h8M8 14h4',
}
</script>

<template>
  <li>
    <div class="device-title">
      <svg role="img" :aria-label="deviceLabel(device)" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
        <path :d="devicePaths[deviceIcon(device)]" />
      </svg>
      <strong>{{ deviceName(device) }}</strong>
      <DeviceStatus :device="device" :name="deviceName(device)" />
      <ElButton size="small" type="danger" plain :disabled="disabled" @click="emit('remove')">移除</ElButton>
    </div>
    <span class="device-meta muted">{{ deviceDetails(device, createdTime(device.lastSeenAt)) }}</span>
  </li>
</template>
