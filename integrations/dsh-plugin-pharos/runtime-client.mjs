import net from 'node:net'
import os from 'node:os'
import path from 'node:path'

const defaultSocketPath = path.join(
  os.homedir(),
  'Library',
  'Application Support',
  'Pharos',
  'Runtime',
  'agent-runtime.sock',
)

export class PharosRuntimeClient {
  constructor({
    socketPath = process.env.PHAROS_RUNTIME_SOCKET || process.env.PHAROS_AGENT_RUNTIME_SOCKET || defaultSocketPath,
    timeoutMS = 5_000,
  } = {}) {
    this.socketPath = socketPath
    this.timeoutMS = timeoutMS
    this.nextRequestId = 1
  }

  call(method, params = {}) {
    const request = {
      jsonrpc: '2.0',
      id: this.nextRequestId++,
      method,
      params,
    }

    return new Promise((resolve, reject) => {
      const socket = net.createConnection(this.socketPath)
      let response = ''

      socket.setEncoding('utf8')
      socket.setTimeout(this.timeoutMS, () => {
        socket.destroy(new Error(`Pharos Runtime RPC timed out: ${method}`))
      })
      socket.on('connect', () => socket.end(`${JSON.stringify(request)}\n`))
      socket.on('data', (chunk) => { response += chunk })
      socket.on('error', reject)
      socket.on('end', () => {
        try {
          const message = JSON.parse(response.trim())
          if (message.error) reject(new Error(message.error.message || JSON.stringify(message.error)))
          else resolve(message.result)
        } catch (error) {
          reject(error)
        }
      })
    })
  }

  registerDriver(params) { return this.call('driver.register', params) }
  heartbeat(driverID) { return this.call('driver.heartbeat', { driverID }) }
  registerConversation(params) { return this.call('conversation.register', params) }
  updateConversationState(params) { return this.call('conversation.state', params) }
  poll(conversationID) { return this.call('delivery.poll', { conversationID }) }
  acknowledge(deliveryID, state, detail) {
    return this.call('delivery.ack', { deliveryID, state, detail })
  }
  launchOptions({ driverID, kind, options }) {
    return this.call('launch.options', { driverID, kind, options })
  }
  launchOptionsList(kind) {
    return this.call('launch.options.list', kind === undefined ? {} : { kind })
  }
  launchSubmit({ kind, presetID, projectPath, title, idempotencyKey }) {
    return this.call('launch.submit', { kind, presetID, projectPath, title, idempotencyKey })
  }
  launchPoll(kind) { return this.call('launch.poll', { kind }) }
  launchAck({ launchID, state, detail, sessionID }) {
    return this.call('launch.ack', { launchID, state, detail, sessionID })
  }
  // Explicit caller-selected publication. Never infer scope, author, original
  // message, or authority from a native Session's final text.
  chatReply(input = {}) {
    const invalid = () => { throw new TypeError('explicit chat reply requires exact scope, Agent capability and retry identity') }
    if (!input || typeof input !== 'object' || Array.isArray(input)) invalid()
    const allowed = ['conversation', 'asMember', 'text', 'memberToken', 'messageId', 'idempotencyKey', 'targetMemberIds']
    if (Object.keys(input).some(key => !allowed.includes(key))) invalid()
    const { conversation, asMember, text, memberToken, messageId, idempotencyKey, targetMemberIds } = input
    const nonempty = value => typeof value === 'string' && value.trim().length > 0
    if (!conversation || typeof conversation !== 'object' || Array.isArray(conversation)) invalid()
    const keys = conversation.kind === 'channel' ? ['kind', 'channelId']
      : conversation.kind === 'thread' ? ['kind', 'channelId', 'threadId'] : []
    if (!keys.length || Object.keys(conversation).length !== keys.length || keys.some(key => !nonempty(conversation[key]))) invalid()
    if (!nonempty(asMember) || asMember === 'human' || !nonempty(text) || !nonempty(memberToken) || /[\x00-\x1f\x7f]/.test(memberToken)) invalid()
    if (!nonempty(messageId) && !nonempty(idempotencyKey)) invalid()
    if (messageId !== undefined && !nonempty(messageId) || idempotencyKey !== undefined && !nonempty(idempotencyKey)) invalid()
    if (targetMemberIds !== undefined && (!Array.isArray(targetMemberIds) || !targetMemberIds.every(nonempty))) invalid()
    const params = { conversation: { ...conversation }, asMember, text, memberToken }
    if (messageId !== undefined) params.messageId = messageId
    if (idempotencyKey !== undefined) params.idempotencyKey = idempotencyKey
    if (targetMemberIds !== undefined) params.targetMemberIds = [...targetMemberIds]
    return this.call('chat.reply', params)
  }
}
