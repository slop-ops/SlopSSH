/** Whether the application window itself is hidden. */
export const appWindow = $state({
  hidden: typeof document !== 'undefined' && document.hidden,
})

if (typeof document !== 'undefined') {
  document.addEventListener('visibilitychange', () => {
    appWindow.hidden = document.hidden
  })
}
