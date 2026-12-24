<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { localShellChoices } from '$lib/api/invoke'
  import type { ShellChoice, ShellProfile } from '$lib/types'

  let { profile = $bindable(), error = $bindable('') }: {
    profile: ShellProfile
    error?: string
  } = $props()

  const labels: Record<ShellChoice, string> = {
    system: 'System shell',
    custom: 'Custom executable',
    wsl: 'WSL',
    git_bash: 'Git Bash',
  }
  let choices: ShellChoice[] = $state(['system', 'custom'])
  let args = $state(untrack(() => JSON.stringify(profile.args)))
  let environment = $state(untrack(() => JSON.stringify(profile.environment)))

  onMount(async () => {
    try {
      choices = await localShellChoices()
    } catch (reason) {
      console.warn('Could not detect additional local shells', reason)
    }
  })

  function updateOptions() {
    try {
      const parsedArgs: unknown = JSON.parse(args)
      if (!Array.isArray(parsedArgs) || parsedArgs.some((value) => typeof value !== 'string')) {
        throw new Error('Arguments must be a JSON array of strings.')
      }
      const parsedEnvironment: unknown = JSON.parse(environment)
      if (!parsedEnvironment || typeof parsedEnvironment !== 'object' ||
          Array.isArray(parsedEnvironment) ||
          Object.values(parsedEnvironment).some((value) => typeof value !== 'string')) {
        throw new Error('Environment must be a JSON object with string values.')
      }
      profile.args = parsedArgs
      profile.environment = parsedEnvironment as Record<string, string>
      error = ''
    } catch (reason) {
      error = reason instanceof SyntaxError ? 'Check the JSON syntax of the arguments and environment.' : String(reason)
    }
  }
</script>

<fieldset>
  <legend>Local shell</legend>
  <label for="local-shell-choice">Profile</label>
  <select id="local-shell-choice" bind:value={profile.choice}>
    {#if !choices.includes(profile.choice)}
      <option value={profile.choice}>{labels[profile.choice]} (unavailable)</option>
    {/if}
    {#each choices as choice (choice)}
      <option value={choice}>{labels[choice]}</option>
    {/each}
  </select>
  {#if profile.choice === 'custom'}
    <label for="local-shell-executable">Executable path</label>
    <input id="local-shell-executable" bind:value={profile.executable} />
  {/if}
  <label for="local-shell-directory">Working directory (optional)</label>
  <input id="local-shell-directory" bind:value={profile.directory} />
  <label for="local-shell-args">Arguments (JSON array)</label>
  <textarea id="local-shell-args" rows="2" value={args} oninput={(event) => { args = event.currentTarget.value; updateOptions() }}></textarea>
  <label for="local-shell-environment">Environment overrides (JSON object)</label>
  <textarea id="local-shell-environment" rows="2" value={environment} oninput={(event) => { environment = event.currentTarget.value; updateOptions() }}></textarea>
  {#if error}<p role="alert">{error}</p>{/if}
</fieldset>

<style>
  fieldset {
    display: grid;
    gap: 0.4rem;
    margin: 0 0 1rem;
    border: 1px solid var(--border-primary);
    border-radius: 0.4rem;
  }
  textarea, input, select {
    background: var(--bg-primary);
    color: var(--text-primary);
    border: 1px solid var(--border-primary);
    border-radius: 0.25rem;
    padding: 0.4rem;
  }
</style>
