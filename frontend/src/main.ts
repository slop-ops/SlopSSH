import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'
import { startPlugins } from './lib/api/plugin-events'
import { getSettings } from './lib/api/invoke'
import { initTheme } from './lib/stores/theme.svelte'
import { loadLocale } from './lib/utils/i18n'

initTheme()
// Fails outside the desktop shell, where there are no plugins to hear from.
startPlugins().catch(() => {})

// The saved language has to be there before the first text is rendered.
getSettings()
  .then((settings) => loadLocale(settings.language || 'en'))
  .catch(() => {})
  .finally(() => mount(App, { target: document.getElementById('app')! }))
