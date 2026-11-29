import { describe, expect, it } from 'vitest'
import { HOSTED_FIXTURE_OPTIONS, matchHostedFixture } from './hosted-fixture-data'

describe('hosted fixture data', () => {
  it('exposes empty and populated options', () => {
    expect(HOSTED_FIXTURE_OPTIONS.map(item => item.id)).toEqual(['empty', 'populated'])
  })

  it('empty keeps identity but has no channels', () => {
    const session = matchHostedFixture('empty', 'GET', '/auth/get-session')
    expect(session?.status).toBe(200)
    expect((session?.body as { user: { id: string } }).user.id).toBe('user-ada')
    const channels = matchHostedFixture('empty', 'GET', '/api/v1/tenants/tenant-personal/channels')
    expect(channels).toEqual({ status: 200, body: { channels: [] } })
  })

  it('populated includes engineering channel and messages', () => {
    const channels = matchHostedFixture('populated', 'GET', '/api/v1/tenants/tenant-personal/channels')
    expect((channels?.body as { channels: { id: string }[] }).channels[0]?.id).toBe('ch-engineering')
    const messages = matchHostedFixture(
      'populated',
      'GET',
      '/api/v1/tenants/tenant-personal/channels/ch-engineering/messages?window=latest',
    )
    expect(((messages?.body as { messages: unknown[] }).messages ?? []).length).toBeGreaterThan(0)
  })
})
