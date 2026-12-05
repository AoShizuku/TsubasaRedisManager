import { createApp } from 'vue'
import { createPinia } from 'pinia'
import './styles/index.css'
import App from './App.vue'
import { useSettingsStore } from './stores/settings'

const pinia = createPinia()
const app = createApp(App).use(pinia)
// 语言、密度、字体要在首屏渲染之前就位，不能等到哪个组件第一次用到设置 store
useSettingsStore(pinia)
app.mount('#app')
