import { describe, expect, it } from 'vitest'
import { encodeColumns, parseColumns, parseMachinePageQuery, parseSort, DEFAULT_MACHINE_SESSION_COLUMNS } from './machine-page-query'

describe('machine-page-query', () => {
  it('parses shareable More-link fields', () => {
    expect(parseMachinePageQuery({
      mtab: 'sessions',
      magent: 'codex',
      mproject: 'pharos',
      mstatus: 'idle',
      mq: 'fix',
      msort: 'title',
      mdir: 'asc',
      mcols: 'provider,title,status',
    })).toEqual({
      mtab: 'sessions',
      magent: 'codex',
      mproject: 'pharos',
      mstatus: 'idle',
      mq: 'fix',
      msort: 'title',
      mdir: 'asc',
      mcols: 'provider,title,status',
      mfixture: undefined,
    })
  })

  it('rejects unknown tab/sort tokens', () => {
    expect(parseMachinePageQuery({ mtab: 'hack', msort: 'nope', mdir: 'sideways' })).toEqual({
      mtab: undefined,
      magent: undefined,
      mproject: undefined,
      mstatus: undefined,
      mq: undefined,
      msort: undefined,
      mdir: undefined,
      mcols: undefined,
      mfixture: undefined,
    })
  })

  it('accepts screenshot fixture flag', () => {
    expect(parseMachinePageQuery({ mfixture: '1' }).mfixture).toBe('1')
    expect(parseMachinePageQuery({ mfixture: 'yes' }).mfixture).toBeUndefined()
  })

  it('defaults sort and columns', () => {
    expect(parseSort(undefined, undefined)).toEqual({ key: 'updated', dir: 'desc' })
    expect(parseColumns(undefined)).toEqual(DEFAULT_MACHINE_SESSION_COLUMNS)
    expect(encodeColumns(DEFAULT_MACHINE_SESSION_COLUMNS)).toBeUndefined()
    expect(encodeColumns(['provider', 'title'])).toBe('provider,title')
  })
})
