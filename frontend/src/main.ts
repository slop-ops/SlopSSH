import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'
import { getSettings } from './lib/api/invoke'
import { initTheme } from './lib/stores/theme.svelte'
import { loadLocale } from './lib/utils/i18n'

initTheme()

// The saved language has to be there before the first text is rendered.
getSettings()
  .then((settings) => loadLocale(settings.language || 'en'))
  .catch(() => {})
  .finally(() => mount(App, { target: document.getElementById('app')! }))
