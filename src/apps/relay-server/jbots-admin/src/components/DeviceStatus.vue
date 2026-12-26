<script setup lang="ts">
import { computed } from 'vue'
import type { Device } from '../api'
import { deviceStatus } from '../utils/deviceDisplay'

const props = defineProps<{ device: Device; name: string }>()
const status = computed(() => deviceStatus(props.device))

// Reuse the Lucide shield outline for all three permission states.
const shieldPath = 'M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z'
</script>

<template>
  <span class="device-status" role="img" :aria-label="`${name}：${status.label}`"
    :data-presence="status.presence" :data-control="status.control">
    <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <template v-if="status.control">
        <path :d="shieldPath" />
        <path v-if="status.control === 'allowed'" d="m9 12 2 2 4-4" />
        <path v-else-if="status.control === 'denied'" d="m9.5 9.5 5 5m0-5-5 5" />
        <path v-else d="M9.8 9.4a2.25 2.25 0 0 1 4.4.6c0 1.5-2.2 2-2.2 3m0 3h.01" />
      </template>
      <g class="device-presence" :transform="status.control ? 'translate(19 19)' : 'translate(12 12)'">
        <circle v-if="status.control" class="device-presence-backdrop" r="5" stroke="none" />
        <circle v-if="status.presence === 'online'" r="3.75" fill="currentColor" stroke="none" />
        <template v-else-if="status.presence === 'offline'">
          <circle r="3.25" />
          <path d="M-1.35 0h2.7" />
        </template>
        <path v-else d="M-1.8-1.95a1.85 1.85 0 1 1 3.7 0C1.9-.8 0-.6 0 .65m0 2.7h.01" />
      </g>
    </svg>
    <span aria-hidden="true">{{ status.label }}</span>
  </span>
</template>
