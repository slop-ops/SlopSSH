import { describe, expect, it } from 'vitest'
import { formFrom, newJump, plan, problem, sameAddress } from '../../src/lib/session/form'
import type { SessionInfo } from '../../src/lib/types'

const valid = () => ({ ...formFrom(null, ''), host: 'db', username: 'admin' })

describe('session form', () => {
  it('reports the first thing that would not connect', () => {
    expect(problem(valid())).toBeNull()
    expect(problem({ ...valid(), host: 'two words' })?.key).toBe('sessionForm.badHost')
    expect(problem({ ...valid(), port: 70000 })?.key).toBe('sessionForm.badPort')
    expect(problem({ ...valid(), proxyType: 'http', proxyHost: 'p', proxyPort: 1, jumps: [newJump()] })?.key)
      .toBe('sessionForm.proxyAndJumps')
    expect(problem({ ...valid(), jumps: [newJump()] })).toEqual({ key: 'sessionForm.jumpIncomplete', params: { number: '1' } })
  })

  it('never puts a secret into the session', () => {
    const jump = { ...newJump(), host: 'bastion', username: 'ops', password: 'jump-secret' }
    const planned = plan({ ...valid(), password: 'host-secret', jumps: [jump] }, null)
    expect(JSON.stringify(planned.session)).not.toContain('secret')
    const key = JSON.parse(planned.session.jump_hosts![0]).password_key
    expect(key).toMatch(/^jump-/)
    expect(planned.secrets('new-id')).toEqual([
      { id: key, field: 'password', value: 'jump-secret' },
      { id: 'new-id', field: 'password', value: 'host-secret' },
    ])
  })

  it('writes nothing for blank secrets and removes only on request', () => {
    const stored = JSON.stringify({ host: 'b', port: 22, username: 'o', auth_type: 'password', password_key: 'jump-1' })
    const original = { id: 's', host: 'db', port: 22, username: 'admin', jump_hosts: [stored] } as unknown as SessionInfo
    const form = formFrom(original, '')
    expect(plan(form, original).secrets('s')).toEqual([])

    form.jumps[0].removePassword = true
    form.removePassword = true
    const planned = plan(form, original)
    expect(JSON.parse(planned.session.jump_hosts![0]).password_key).toBeNull()
    expect(planned.secrets('s')).toEqual([
      { id: 'jump-1', field: 'password', value: '' },
      { id: 's', field: 'password', value: '' },
    ])
  })

  it('compares addresses the way the backend does', () => {
    const address = { host: 'DB', port: 22, username: 'admin' }
    expect(sameAddress(address, { ...address, host: ' db ' })).toBe(true)
    expect(sameAddress(address, { ...address, username: 'Admin' })).toBe(false)
    expect(sameAddress(address, { ...address, port: 2222 })).toBe(false)
  })
})
