import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'
import { startPlugins } from './lib/api/plugin-events'
import { initTheme } from './lib/stores/theme.svelte'

initTheme()
// Fails outside the desktop shell, where there are no plugins to hear from.
startPlugins().catch(() => {})

const app = mount(App, {
  target: document.getElementById('app')!,
})

export default app
