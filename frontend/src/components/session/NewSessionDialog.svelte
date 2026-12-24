<script lang="ts">
  import { untrack } from 'svelte'
  import Icon from '../common/Icon.svelte'
  import JumpHostList from './JumpHostList.svelte'
  import SecretField from './SecretField.svelte'
  import './fields.css'
  import * as api from '$lib/api/invoke'
  import { x11Available } from '$lib/api/routes'
  import { credentialExists } from '$lib/api/secrets'
  import { formFrom, plan, problem, sameAddress } from '$lib/session/form'
  import { t } from '$lib/utils/i18n'
  import type { SessionFolder, SessionInfo } from '$lib/types'

  /** Creates a saved host, or edits `session`. */
  let {
    onclose,
    initialFolderId,
    session,
  }: {
    onclose: () => void
    initialFolderId?: string | null
    session?: SessionInfo
  } = $props()

  /** What is being edited. A new host becomes this once it has been written. */
  let original = $state.raw<SessionInfo | null>(untrack(() => session ?? null))
  const loaded = untrack(() => formFrom(session ?? null, initialFolderId ?? ''))
  let form = $state(untrack(() => ({ ...loaded, jumps: loaded.jumps.map((jump) => ({ ...jump })) })))
  let passwordSaved = $state(false)
  let proxySaved = $state(false)
  let x11Offered = $state(false)
  let folders = $state<{ id: string; name: string }[]>([])
  let saving = $state(false)
  let error = $state('')
  const title = untrack(() => t(session ? 'sessionForm.editTitle' : 'session.newSession'))

  function flatten(folder: SessionFolder, prefix = ''): { id: string; name: string }[] {
    return (folder.folders ?? []).flatMap((sub) => {
      const name = prefix ? `${prefix} / ${sub.name}` : sub.name
      return [{ id: sub.id, name }, ...flatten(sub, name)]
    })
  }

  $effect(() => {
    api.listSessions().then((root) => { if (root) folders = flatten(root) }).catch(() => {})
    x11Available().then((available) => { x11Offered = available }).catch(() => {})
    untrack(() => void findSaved())
  })

  /** Which secrets the credential store already holds for this session. */
  async function findSaved() {
    if (!original) return
    const { id, proxy_password_key } = original
    const has = (key: string, field: 'password' | 'proxy_password') => credentialExists(key, field).catch(() => false)
    passwordSaved = await has(id, 'password')
    proxySaved = await has(proxy_password_key ?? id, 'proxy_password')
    for (const jump of form.jumps) {
      if (jump.password_key) jump.saved = await has(jump.password_key, 'password')
    }
  }

  // A saved password belongs to the address it was entered for.
  let addressChanged = $derived(!!original && !sameAddress(original, form))
  let proxyChanged = $derived(
    !!original &&
      original.proxy_type !== 'none' &&
      !sameAddress(
        { host: original.proxy_host ?? '', port: original.proxy_port, username: original.proxy_user ?? '' },
        { host: form.proxyHost, port: form.proxyPort, username: form.proxyUser },
      ),
  )
  let routeConflict = $derived(form.proxyType !== 'none' && form.jumps.length > 0)

  async function save(event: SubmitEvent) {
    event.preventDefault()
    const issue = problem(form)
    if (issue) {
      error = t(issue.key, issue.params)
      return
    }
    saving = true
    error = ''
    try {
      // What the form does not offer to keep stays as it was.
      const planned = plan({ ...form, x11Forwarding: x11Offered ? form.x11Forwarding : (original?.x11_forwarding ?? false) }, original)
      let id: string
      if (original) {
        id = original.id
        await api.updateSession(planned.session as SessionInfo)
      } else {
        id = await api.createSession(planned.session)
      }
      // From here on a retry edits this host rather than adding it again.
      original = { ...(planned.session as SessionInfo), id }
      for (const write of planned.secrets(id)) await api.credentialSave(write.id, write.field, write.value)
      onclose()
    } catch (reason) {
      error = String(reason)
    } finally {
      saving = false
    }
  }
</script>

<div class="overlay" role="presentation">
  <div
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="session-dialog-title"
    tabindex={-1}
    onkeydown={(event) => {
      if (event.key !== 'Escape') return
      event.stopPropagation()
      onclose()
    }}
  >
    <div class="dialog-header">
      <h2 id="session-dialog-title">{title}</h2>
      <button type="button" class="icon-button" onclick={onclose} aria-label={t('common.close')}>
        <Icon name="close" />
      </button>
    </div>

    <form class="session-fields" onsubmit={save} novalidate>
      <div class="body">
        <!-- svelte-ignore a11y_autofocus -->
        <label>
          <span>{t('session.name')}</span>
          <input type="text" bind:value={form.name} data-autofocus autofocus />
        </label>

        {#if folders.length}
          <label>
            <span>{t('session.folder')}</span>
            <select bind:value={form.folderId}>
              <option value="">{t('session.noFolder')}</option>
              {#each folders as folder (folder.id)}
                <option value={folder.id}>{folder.name}</option>
              {/each}
            </select>
          </label>
        {/if}

        <div class="row">
          <label>
            <span>{t('session.host')}</span>
            <input type="text" bind:value={form.host} placeholder="192.168.1.1" spellcheck="false" />
          </label>
          <label class="narrow">
            <span>{t('session.port')}</span>
            <input type="number" bind:value={form.port} min="1" max="65535" />
          </label>
        </div>

        <label>
          <span>{t('session.username')}</span>
          <input type="text" bind:value={form.username} spellcheck="false" />
        </label>

        <label>
          <span>{t('session.authType')}</span>
          <select bind:value={form.authType}>
            <option value="password">{t('session.password')}</option>
            <option value="public_key">{t('session.publicKey')}</option>
            <option value="keyboard_interactive">{t('routes.keyboardInteractive')}</option>
            {#if form.authType === 'none'}<option value="none">{t('routes.auth_none')}</option>{/if}
          </select>
        </label>

        {#if form.authType === 'password'}
          <SecretField
            label={t('session.password')}
            removeLabel={t('sessionForm.removePassword')}
            saved={passwordSaved}
            bind:value={form.password}
            bind:remove={form.removePassword}
          />
          {#if passwordSaved && addressChanged && original}
            <p class="note warning" role="status">
              <Icon name="alert" />
              <span>{t('sessionForm.addressChanged', { address: `${original.username}@${original.host}:${original.port}` })}</span>
            </p>
          {/if}
        {:else if form.authType === 'public_key'}
          <label>
            <span>{t('session.keyPath')}</span>
            <input type="text" bind:value={form.keyPath} placeholder="~/.ssh/id_ed25519" spellcheck="false" />
          </label>
        {:else if form.authType === 'keyboard_interactive'}
          <p class="note">{t('routes.keyboardInteractiveHint')}</p>
        {/if}

        {#if x11Offered}
          <label class="check">
            <input type="checkbox" bind:checked={form.x11Forwarding} />
            <span>{t('routes.x11Forwarding')}</span>
          </label>
        {/if}

        <h3>{t('sessionForm.proxy')}</h3>
        <label>
          <span>{t('sessionForm.proxyType')}</span>
          <select bind:value={form.proxyType}>
            <option value="none">{t('sessionForm.proxyNone')}</option>
            <option value="http">{t('sessionForm.proxyHttp')}</option>
            <option value="socks5">{t('sessionForm.proxySocks5')}</option>
          </select>
        </label>
        {#if form.proxyType !== 'none'}
          <div class="row">
            <label>
              <span>{t('sessionForm.proxyHost')}</span>
              <input type="text" bind:value={form.proxyHost} spellcheck="false" />
            </label>
            <label class="narrow">
              <span>{t('sessionForm.proxyPort')}</span>
              <input type="number" bind:value={form.proxyPort} min="1" max="65535" />
            </label>
          </div>
          <label>
            <span>{t('sessionForm.proxyUser')}</span>
            <input type="text" bind:value={form.proxyUser} autocomplete="off" spellcheck="false" />
          </label>
          {#if form.proxyUser.trim()}
            <SecretField
              label={t('sessionForm.proxyPassword')}
              removeLabel={t('sessionForm.removeProxyPassword')}
              saved={proxySaved}
              bind:value={form.proxyPassword}
              bind:remove={form.removeProxyPassword}
            />
            {#if proxySaved && proxyChanged}
              <p class="note warning" role="status"><Icon name="alert" /><span>{t('sessionForm.proxyChanged')}</span></p>
            {/if}
          {/if}
        {/if}

        <h3>{t('sessionForm.jumps')}</h3>
        <JumpHostList bind:jumps={form.jumps} original={loaded.jumps} />
      </div>

      {#if routeConflict}
        <p class="alert" role="alert">{t('sessionForm.proxyAndJumps')}</p>
      {:else if error}
        <p class="alert" role="alert">{error}</p>
      {/if}

      <div class="dialog-footer">
        {#if session}<p class="note">{t('sessionForm.nextConnect')}</p>{/if}
        <button type="button" class="btn" onclick={onclose}>{t('session.cancel')}</button>
        <button type="submit" class="btn primary" disabled={saving || routeConflict}>
          {saving ? t('session.saving') : t(session ? 'sessionForm.save' : 'session.create')}
        </button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 55%);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-4);
    z-index: 1000;
  }

  .dialog {
    display: flex;
    flex-direction: column;
    width: 480px;
    max-width: 100%;
    max-height: 100%;
    background: var(--bg-elevated);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-m);
    box-shadow: var(--shadow-lg);
  }

  .dialog-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--border-primary);
  }

  h2,
  h3 {
    margin: 0;
    font-size: var(--font-size-l);
  }

  h3 {
    margin-top: var(--space-2);
    padding-top: var(--space-3);
    border-top: 1px solid var(--border-primary);
    font-size: var(--font-size-m);
  }

  form {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    min-height: 0;
    overflow-y: auto;
    padding: var(--space-4);
  }

  .body > :global(*) {
    flex: none;
  }

  .alert {
    margin: 0;
    padding: var(--space-2) var(--space-4);
    background: var(--error-bg);
    color: var(--error);
    font-size: var(--font-size-s);
    overflow-wrap: anywhere;
  }

  .dialog-footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border-top: 1px solid var(--border-primary);
  }

  .dialog-footer .note {
    flex: 1;
  }
</style>
