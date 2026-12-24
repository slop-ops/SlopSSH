<script lang="ts">
  import { tick } from 'svelte'
  import Icon from '../common/Icon.svelte'
  import SecretField from './SecretField.svelte'
  import { MAX_JUMP_HOSTS, newJump, sameAddress, type JumpForm } from '$lib/session/form'
  import { t } from '$lib/utils/i18n'

  let {
    jumps = $bindable(),
    original,
  }: {
    jumps: JumpForm[]
    /** The rows as they were loaded, to notice a saved password changing address. */
    original: JumpForm[]
  } = $props()

  let list = $state<HTMLElement>()
  let addButton = $state<HTMLButtonElement>()

  const moved = (jump: JumpForm) => {
    const before = original.find((item) => item.row === jump.row)
    return jump.saved && !!before && !sameAddress(before, jump)
  }

  async function focusRow(row: string, selector = 'input') {
    await tick()
    list?.querySelector<HTMLElement>(`[data-row="${row}"] ${selector}`)?.focus()
  }

  function add() {
    const jump = newJump()
    jumps.push(jump)
    void focusRow(jump.row)
  }

  function move(index: number, step: -1 | 1) {
    const [jump] = jumps.splice(index, 1)
    jumps.splice(index + step, 0, jump)
    // Keep the focus on the row that moved, also when a button became disabled.
    const end = step < 0 ? index + step === 0 : index + step === jumps.length - 1
    const direction = (step < 0) !== end ? 'up' : 'down'
    void focusRow(jump.row, `[data-move="${direction}"]`)
  }

  async function remove(index: number) {
    jumps.splice(index, 1)
    const next = jumps[Math.min(index, jumps.length - 1)]
    if (next) void focusRow(next.row)
    else {
      await tick()
      addButton?.focus()
    }
  }
</script>

<div class="jumps" bind:this={list}>
  <p class="note">{t('sessionForm.jumpHint')}</p>

  {#each jumps as jump, index (jump.row)}
    <fieldset data-row={jump.row}>
      <legend>{t('sessionForm.jumpNumber', { number: String(index + 1) })}</legend>
      <div class="tools">
        <button type="button" class="icon-button" data-move="up" disabled={index === 0} onclick={() => move(index, -1)} aria-label={t('sessionForm.moveUp', { number: String(index + 1) })} title={t('sessionForm.moveUp', { number: String(index + 1) })}>
          <Icon name="arrow-up" />
        </button>
        <button type="button" class="icon-button" data-move="down" disabled={index === jumps.length - 1} onclick={() => move(index, 1)} aria-label={t('sessionForm.moveDown', { number: String(index + 1) })} title={t('sessionForm.moveDown', { number: String(index + 1) })}>
          <Icon name="arrow-down" />
        </button>
        <button type="button" class="icon-button" onclick={() => remove(index)} aria-label={t('sessionForm.removeJump', { number: String(index + 1) })} title={t('sessionForm.removeJump', { number: String(index + 1) })}>
          <Icon name="trash" />
        </button>
      </div>

      <div class="row">
        <label>
          <span>{t('session.host')}</span>
          <input type="text" bind:value={jump.host} autocomplete="off" spellcheck="false" />
        </label>
        <label class="narrow">
          <span>{t('session.port')}</span>
          <input type="number" bind:value={jump.port} min="1" max="65535" />
        </label>
      </div>
      <label>
        <span>{t('session.username')}</span>
        <input type="text" bind:value={jump.username} autocomplete="off" spellcheck="false" />
      </label>
      <label>
        <span>{t('session.authType')}</span>
        <select bind:value={jump.auth_type}>
          <option value="password">{t('session.password')}</option>
          <option value="public_key">{t('session.publicKey')}</option>
          <option value="keyboard_interactive">{t('routes.keyboardInteractive')}</option>
          {#if jump.auth_type === 'none'}<option value="none">{t('routes.auth_none')}</option>{/if}
        </select>
      </label>

      {#if jump.auth_type === 'password'}
        <SecretField
          label={t('session.password')}
          removeLabel={t('sessionForm.removePassword')}
          saved={jump.saved}
          bind:value={jump.password}
          bind:remove={jump.removePassword}
        />
        {#if moved(jump)}
          <p class="note warning" role="status"><Icon name="alert" /><span>{t('sessionForm.jumpMoved')}</span></p>
        {/if}
      {:else if jump.auth_type === 'public_key'}
        <label>
          <span>{t('session.keyPath')}</span>
          <input type="text" bind:value={jump.private_key_path} placeholder="~/.ssh/id_ed25519" spellcheck="false" />
        </label>
      {/if}
    </fieldset>
  {/each}

  <button type="button" class="btn add" bind:this={addButton} onclick={add} disabled={jumps.length >= MAX_JUMP_HOSTS}>
    <Icon name="plus" />{t('sessionForm.addJump')}
  </button>
  {#if jumps.length >= MAX_JUMP_HOSTS}
    <p class="note">{t('sessionForm.tooManyJumps')}</p>
  {/if}
</div>

<style>
  .jumps {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  fieldset {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 0;
    margin: 0;
    padding: var(--space-4) var(--space-3) var(--space-3);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-m);
  }

  legend {
    padding: 0 var(--space-1);
    font-size: var(--font-size-s);
    font-weight: 600;
  }

  .tools {
    position: absolute;
    /* Level with the legend, on the frame. */
    top: -24px;
    right: var(--space-2);
    display: flex;
    gap: var(--space-1);
    padding: 0 var(--space-1);
    background: var(--bg-elevated);
  }

  .add {
    align-self: flex-start;
  }
</style>
