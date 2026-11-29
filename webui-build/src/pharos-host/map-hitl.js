/**
 * Pharos HITL (approvals + questions) → dsh Host Remote Event payloads.
 *
 * The vendored dsh approval card and question composer are fed by *Remote
 * Events* waterfalls, not by the session journal: the Host pushes
 * `approval/request` / `user-questions/request` frames on the `$events` stream
 * and the browser answers with one `$events/result` HTTP call. This module maps
 * the durable Pharos records (REPORT §4.6 / R1.x) onto those payloads and back,
 * so Safe/YOLO, approval cards and question cards keep working unchanged.
 */

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** One-line reason text for the approval card from the real approval record. */
export function approvalReason(approval) {
  const kind = approval?.kind
  if (!isRecord(kind)) return undefined
  if (kind.type === 'toolPermission') {
    const explanation = typeof kind.explanation === 'string' ? kind.explanation.trim() : ''
    return explanation === '' ? undefined : explanation
  }
  return undefined
}

/** Tool-call identity correlated with an approval, when the provider supplied one. */
export function approvalCallId(approval) {
  const kind = approval?.kind
  if (isRecord(kind) && isRecord(kind.params)) {
    const callId = kind.params.callId ?? kind.params.call_id
    if (typeof callId === 'string' && callId !== '') return callId
  }
  const native = approval?.native
  if (isRecord(native) && typeof native.callId === 'string' && native.callId !== '') return native.callId
  return undefined
}

/** dsh `approval/request` presentation request for one Pharos approval record. */
export function approvalRequest(approval, { includeParams = false } = {}) {
  const kind = approval?.kind
  const toolName = isRecord(kind) && typeof kind.toolName === 'string' ? kind.toolName : 'tool'
  const callId = approvalCallId(approval)
  const explanation = approvalReason(approval)
  const params = includeParams && isRecord(kind) && isRecord(kind.params) ? JSON.stringify(kind.params, null, 2) : undefined
  const reason = [explanation, params].filter(Boolean).join('\n\n') || undefined
  return {
    toolName,
    ...(callId === undefined ? {} : { callId }),
    ...(reason === undefined ? {} : { reason }),
  }
}

/** dsh approval decision for one Pharos decision value. */
export function dshApprovalDecision(decision) {
  switch (decision) {
    case 'allowedOnce':
    case 'allowedSession':
    case 'allowedAlways':
      return 'allowed-once'
    case 'cancelled':
      return 'rejected'
    default:
      return 'rejected'
  }
}

/** Pharos approval decision for one dsh approval decision. */
export function pharosApprovalDecision(decision) {
  return decision === 'allowed-once' ? 'allowedOnce' : 'rejected'
}

/**
 * dsh `AskUserQuestionItem[]` for one Pharos question batch.
 * Field-for-field: id/prompt/header/detail/options/multiSelect, plus the
 * presentation intent only when the provider's intent and option labels make
 * it unambiguous (otherwise the generic flow renders the same data).
 */
export function questionItems(request) {
  const questions = Array.isArray(request?.questions) ? request.questions : []
  return questions.map((question) => {
    const options = Array.isArray(question.options)
      ? question.options.map((option) => ({
          label: typeof option.label === 'string' ? option.label : String(option.id ?? ''),
          ...(typeof option.description === 'string' && option.description !== ''
            ? { description: option.description }
            : {}),
        }))
      : []
    const item = {
      id: String(question.id ?? ''),
      question: String(question.prompt ?? ''),
      ...(typeof question.header === 'string' && question.header !== '' ? { header: question.header } : {}),
      ...(typeof question.detail === 'string' && question.detail !== '' ? { detail: question.detail } : {}),
      ...(options.length === 0 ? {} : { options }),
      ...(question.multi_select === true ? { multiSelect: true } : {}),
    }
    const intent = questionIntent(request, question, options)
    if (intent !== undefined) item.intent = intent
    return item
  })
}

function questionIntent(request, question, options) {
  if (request?.intent === 'plan-review' && options.length > 0 && typeof question.detail === 'string') {
    return { kind: 'plan-review', approve: options[0].label }
  }
  if (request?.intent === 'approval-like' && options.length >= 2) {
    return {
      kind: 'approval',
      approve: options[0].label,
      reject: options[1].label,
      ...(options.length >= 3 ? { always: options[2].label } : {}),
    }
  }
  return undefined
}

/** dsh `user-questions/request` payload for one Pharos question record. */
export function questionRequest(question) {
  const callId =
    typeof question?.native?.call_id === 'string'
      ? question.native.call_id
      : typeof question?.native?.callId === 'string'
        ? question.native.callId
        : typeof question?.native?.state === 'string' && question.native.state !== ''
          ? question.native.state
          : undefined
  const payload = { questions: questionItems(question) }
  if (callId !== undefined) {
    payload.wait = {
      callId,
      ...(typeof question.timeout_ms === 'number' ? { timed: true } : {}),
    }
  }
  return payload
}

/**
 * Pharos resolve body for one dsh question answer batch.
 * `selected` entries are option labels on the dsh wire and labels on the Pharos
 * wire (`QuestionnaireAnswer.selected`), so they pass through unchanged.
 */
export function pharosQuestionResolution(answer, outcome = 'answered') {
  const answers = Array.isArray(answer?.answers) ? answer.answers : []
  return {
    outcome,
    answers: answers
      .filter((item) => isRecord(item) && typeof item.id === 'string')
      .map((item) => ({
        questionId: item.id,
        selected: Array.isArray(item.selected) ? item.selected.filter((value) => typeof value === 'string') : [],
        ...(typeof item.custom === 'string' && item.custom !== '' ? { text: item.custom } : {}),
      })),
  }
}

/** Pending HITL interaction ids in one stable order (approvals then questions). */
export function pendingInteractions(interactions) {
  const approvals = Array.isArray(interactions?.approvals) ? interactions.approvals : []
  const questions = Array.isArray(interactions?.questions) ? interactions.questions : []
  return { approvals, questions }
}
