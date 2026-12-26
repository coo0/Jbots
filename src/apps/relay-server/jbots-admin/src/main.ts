import { createApp } from 'vue'
import 'element-plus/dist/index.css'
import 'element-plus/theme-chalk/dark/css-vars.css'
import App from './App.vue'

const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
const syncTheme = () => document.documentElement.classList.toggle('dark', systemTheme.matches)
syncTheme()
systemTheme.addEventListener('change', syncTheme)

const app = createApp(App)
app.onUnmount(() => systemTheme.removeEventListener('change', syncTheme))
app.mount('#app')
