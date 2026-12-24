<script setup lang="ts">
import { ElButton, ElCard, ElInput } from 'element-plus'

defineProps<{ busy: boolean }>()
const username = defineModel<string>('username', { required: true })
const password = defineModel<string>('password', { required: true })
const emit = defineEmits<{ login: [] }>()
</script>

<template>
  <ElCard class="panel narrow login-panel" shadow="never">
    <h2>管理台登录</h2>
    <p class="muted panel-description">请使用此 NAS 管理台的用户名和密码。</p>
    <form class="form-stack" @submit.prevent="emit('login')">
      <div class="field">
        <label for="username">用户名</label>
        <ElInput id="username" v-model="username" autocomplete="username" :disabled="busy" />
      </div>
      <div class="field">
        <label for="password">登录密码</label>
        <ElInput id="password" v-model="password" type="password" autocomplete="current-password" :disabled="busy" />
      </div>
      <ElButton class="login-submit" type="primary" native-type="submit" :loading="busy" :disabled="!username.trim() || !password">登录</ElButton>
    </form>
  </ElCard>
</template>
