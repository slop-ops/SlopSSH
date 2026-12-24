// Saved settings the file panes follow.

let showHidden = $state(false)

export const filePrefs = {
  get showHidden() {
    return showHidden
  },
  set showHidden(value: boolean) {
    showHidden = value
  },
}
