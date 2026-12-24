// Palette visibility, the pending-chord hint and binding changes.

let paletteOpen = $state(false)
let chord = $state<string | null>(null)
// Bindings live outside Svelte; this tells hints to read them again.
let bindingsVersion = $state(0)

export const commandUi = {
  get paletteOpen() {
    return paletteOpen
  },
  set paletteOpen(open: boolean) {
    paletteOpen = open
  },
  get chord() {
    return chord
  },
  set chord(prefix: string | null) {
    chord = prefix
  },
  get bindingsVersion() {
    return bindingsVersion
  },
  bindingsChanged() {
    bindingsVersion++
  },
}
