<script setup lang="ts">
import { ElDialog } from 'element-plus'

defineProps<{ title: string; busy?: boolean }>()
const emit = defineEmits<{ close: [] }>()
</script>

<template>
  <ElDialog
    class="admin-dialog" :model-value="true" :title="title" width="min(27rem, calc(100% - 2rem))"
    :show-close="!busy" :close-on-press-escape="!busy" :close-on-click-modal="false"
    @update:model-value="!$event && emit('close')"
  >
    <slot />
  </ElDialog>
</template>

<style>
.admin-dialog.el-dialog {
  --el-dialog-border-radius: 1rem;
  --el-dialog-padding-primary: clamp(1rem, 4vw, 1.5rem);
  overflow-wrap: anywhere;
}
.admin-dialog .el-dialog__title { font-weight: 600; }
.admin-dialog .actions { justify-content: flex-end; padding-top: 0.25rem; }
.admin-dialog .actions .el-button { min-width: 5rem; height: 2.25rem; }
</style>
