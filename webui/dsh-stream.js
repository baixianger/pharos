// Render Pharos canonical Session blocks in DeepSeek Harness transcript order.
(() => {
  const byId = id => document.getElementById(id);
  const stream = byId("stream-container").closest(".dsh-stream");
  const turnsList = byId("turns-list");
  const liveTurn = byId("live-turn");
  const liveReasoning = byId("live-reasoning");
  const liveAssistant = byId("live-assistant-text");
  const liveTools = byId("live-tools");
  const running = byId("dsh-running");
  const empty = byId("dsh-empty");
  const approvalSlot = byId("live-approval-slot");
  const serverQuestionSlot = byId("server-question-slot");
  const queueDock = byId("dsh-queue-dock");
  const composerDock = byId("dsh-composer-dock");
  const progress = byId("dsh-progress");
  const markdown = window.markdownit({ html: false });
  markdown.renderer.rules.image = (tokens, index, options, env, renderer) =>
    markdown.utils.escapeHtml(renderer.renderInlineAsText(tokens[index].children, options, env));
  markdown.renderer.rules.table_open = () => '<div class="dsh-table-scroll" role="region" aria-label="Table" tabindex="0"><table>';
  markdown.renderer.rules.table_close = () => '</table></div>';

  const shapes = {
    chevron: '<path d="m5.5 3.5 4 4-4 4"/>',
    think: '<path d="M7.5 2v2m0 7v2M2 7.5h2m7 0h2M3.6 3.6 5 5m5 5 1.4 1.4m0-7.8L10 5m-5 5-1.4 1.4"/><circle cx="7.5" cy="7.5" r="2.5"/>',
    terminal: '<rect x="1.5" y="2.5" width="12" height="10" rx="2"/><path d="m4 5 2 2.5L4 10m4 0h3"/>',
    tool: '<path d="m3 6 4.5-4.5L12 6l-4.5 4.5L3 6zm.5 3.5 4 4 4-4"/>',
    file: '<path d="M4 1.5h4l3 3v9H4zm4 0v3h3M6 8h3m-3 2.5h3"/>'
  };
  const statusLabel = { completed: "Completed", failed: "Failed", cancelled: "Stopped" };

  function node(tag, className, text) {
    const element = document.createElement(tag);
    element.className = className;
    if (text != null) element.textContent = text;
    return element;
  }

  function icon(name, className) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 15 15");
    svg.setAttribute("width", "14");
    svg.setAttribute("height", "14");
    svg.setAttribute("class", className);
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.15");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("fill", "none");
    svg.setAttribute("aria-hidden", "true");
    svg.innerHTML = shapes[name];
    return svg;
  }

  function atBottom() {
    return stream.scrollHeight - stream.scrollTop - stream.clientHeight < 70;
  }

  function refreshJump(pinned) {
    const jump = byId("dsh-jump-latest");
    if (!jump) return;
    const inSession = stream.id === "session-stream" || stream.closest?.("#session-stream") || stream.classList.contains("dsh-stream");
    const emptyView = turnsList.hidden && liveTurn.hidden;
    jump.hidden = !inSession || emptyView || pinned;
  }

  function update(change, reset = false) {
    const pinned = atBottom();
    change();
    liveTurn.hidden = liveReasoning.hidden && liveAssistant.hidden && liveTools.hidden && running.hidden;
    empty.hidden = !turnsList.hidden || !liveTurn.hidden || !approvalSlot.hidden;
    if (reset || pinned) stream.scrollTop = stream.scrollHeight;
    refreshJump(reset || pinned || atBottom());
  }

  function decorateCodeBlocks(element) {
    for (const pre of element.querySelectorAll("pre")) {
      if (pre.closest(".md-code-block") || pre.closest(".tool-section, .approval-command")) continue;
      const code = pre.querySelector("code");
      const langClass = [...(code?.classList ?? [])].find(name => name.startsWith("language-"));
      const lang = langClass ? langClass.slice("language-".length) : "";
      const wrap = node("div", "md-code-block");
      const banner = node("div", "md-code-banner");
      banner.append(node("span", "md-code-lang", lang || "code"));
      const copy = node("button", "md-code-copy", "Copy");
      copy.type = "button";
      copy.addEventListener("click", async event => {
        event.preventDefault();
        try {
          await navigator.clipboard.writeText(code?.textContent ?? pre.textContent ?? "");
          copy.textContent = "Copied";
          setTimeout(() => { copy.textContent = "Copy"; }, 1500);
        } catch (_) {
          copy.textContent = "Unable to copy";
          setTimeout(() => { copy.textContent = "Copy"; }, 1500);
        }
      });
      banner.append(copy);
      pre.replaceWith(wrap);
      wrap.append(banner, pre);
    }
    return element;
  }

  function formatted(element, text) {
    element.innerHTML = markdown.render(text ?? "");
    return decorateCodeBlocks(element);
  }

  function disclosure(className, id, glyph, label, preview, status, body) {
    const row = node("details", className);
    row.dataset.id = id;
    const header = node("summary", "disclosure-header");
    const leading = node("span", "disclosure-icon");
    leading.append(icon(glyph, "row-icon"), icon("chevron", "chevron"));
    header.append(leading, node("span", "disclosure-title", label));
    if (preview) header.append(node("span", "disclosure-separator"), node("span", "disclosure-preview", preview));
    if (status) header.append(node("span", "disclosure-status", status));
    row.append(header, body);
    return row;
  }

  function firstLine(text) {
    return text.trim().split("\n", 1)[0].replaceAll("**", "");
  }

  function reasoning(id, text, summary, duration) {
    const status = duration == null ? "" : (duration / 1000).toFixed(1) + "s";
    return disclosure("reasoning-row", id, "think", "Think", firstLine(summary || text), status,
      formatted(node("div", "reasoning-body dsh-markdown"), text || summary));
  }

  function toolRow({ id, label, glyph = "tool", preview, status, failed = false, sections }) {
    const body = node("div", "tool-body");
    for (const [name, text] of sections) {
      if (!text) continue;
      const section = node("div", "tool-section");
      section.append(node("span", "tool-label", name), node("pre", "", text));
      body.append(section);
    }
    const row = disclosure("tool-row", id, glyph, label, preview, status, body);
    if (failed) row.dataset.failed = "";
    return row;
  }

  function formatValue(value) {
    return typeof value === "string" ? value : JSON.stringify(value, null, 2);
  }

  function blockView({ blockId, kind, rawVendorPayload }, results = []) {
    switch (kind.type) {
      case "userText": {
        const row = node("div", "user-row");
        row.append(node("div", "user-bubble", kind.text));
        return row;
      }
      case "assistantText":
        return formatted(node("div", "assistant-row dsh-markdown"), kind.text);
      case "reasoning": {
        const value = kind.reasoning;
        return reasoning(blockId, value.thinking, value.summary, value.durationMs);
      }
      case "toolCall": {
        const tool = kind.toolCall;
        const input = tool.rawArguments ?? formatValue(tool.arguments);
        const preview = tool.arguments.command ?? tool.arguments.cmd ?? tool.arguments.path ?? tool.arguments.query ?? input;
        const failed = results.some(result => result.isError);
        return toolRow({
          id: blockId, label: tool.toolName, preview: formatValue(preview), failed,
          status: failed ? "Error" : "",
          sections: [["Input", input], ...results.map(result => ["Output", formatValue(result.result)])]
        });
      }
      case "toolResult": {
        const tool = kind.toolResult;
        const output = formatValue(tool.result);
        return toolRow({ id: blockId, label: tool.toolName, preview: firstLine(output), failed: tool.isError,
          status: tool.isError ? "Error" : "", sections: [["Output", output]] });
      }
      case "terminalCommand": {
        const tool = kind.terminalCommand;
        return toolRow({ id: blockId, label: "Run command", glyph: "terminal", preview: tool.command,
          status: tool.exitCode == null ? "" : "Exit " + tool.exitCode, failed: tool.exitCode != null && tool.exitCode !== 0,
          sections: [["Command", tool.command], ["Output", tool.stdout], ["Stderr", tool.stderr]] });
      }
      case "filePatch": {
        const patch = kind.filePatch;
        const vendorStatus = rawVendorPayload?.type === "fileChange" ? rawVendorPayload.status : null;
        const statuses = { completed: "Completed", declined: "Declined", failed: "Failed", inProgress: "In progress" };
        const status = typeof vendorStatus === "string" ? (statuses[vendorStatus] ?? vendorStatus) : "";
        return toolRow({ id: blockId, label: "Edit file", glyph: "file", preview: patch.path,
          status, failed: vendorStatus === "declined" || vendorStatus === "failed",
          sections: [["Diff", patch.diff]] });
      }
      case "attachment":
        return node("div", "dsh-hint", kind.attachment.filename);
    }
  }

  function turnView(turn) {
    const container = node("div", "turn-container");
    const blocks = turn.steps.flatMap(step => step.blocks);
    const calls = new Map();
    const merged = new Set();
    for (const block of blocks) {
      const { kind } = block;
      if (kind.type === "toolCall") calls.set(kind.toolCall.callId, []);
      if (kind.type === "toolResult" && calls.has(kind.toolResult.callId)) {
        calls.get(kind.toolResult.callId).push(kind.toolResult);
        merged.add(block);
      }
    }
    const entries = blocks.filter(block => !merged.has(block)).flatMap(block => {
      const view = blockView(block, calls.get(block.kind.toolCall?.callId));
      if (!view) return [];
      if (view instanceof HTMLDetailsElement) view.dataset.id = turn.turnId + ":" + view.dataset.id;
      return [{ block, view }];
    });
    const first = entries.findIndex(({ view }) => view instanceof HTMLDetailsElement);
    const last = entries.findLastIndex(({ view }) => view instanceof HTMLDetailsElement);
    const process = first < 0 ? [] : entries.slice(first, last + 1);
    if (turn.status === "unknown") {
      container.append(...entries.map(({ view }) => view));
      container.append(node("div", "dsh-queue-status", "Turn outcome unknown"));
      return container;
    }
    if (!statusLabel[turn.status] || !process.length || process.some(({ block }) => block.kind.type === "userText")) {
      container.append(...entries.map(({ view }) => view));
      return container;
    }

    const wrapper = node("details", "turn-process");
    wrapper.dataset.id = "turn:" + turn.turnId;
    const duration = Date.parse(turn.completedAt) - Date.parse(turn.createdAt);
    const label = turn.status === "completed" && duration >= 0
      ? "Completed in " + Math.max(1, Math.round(duration / 1000)) + "s" : statusLabel[turn.status];
    const header = node("summary", "process-header", label);
    header.append(icon("chevron", "chevron"));
    const body = node("div", "process-body");
    body.append(...process.map(({ view }) => view));
    wrapper.append(header, body);
    container.append(...entries.slice(0, first).map(({ view }) => view),
      wrapper, ...entries.slice(last + 1).map(({ view }) => view));
    return container;
  }

  function setTurns(turns, reset = false) {
    update(() => {
      const expanded = new Set(reset ? [] : [...turnsList.querySelectorAll("details[open]")].map(element => element.dataset.id));
      turnsList.replaceChildren(...turns.map(turnView).filter(element => element.childElementCount));
      for (const detail of turnsList.querySelectorAll("details")) detail.open = expanded.has(detail.dataset.id);
      turnsList.hidden = !turnsList.childElementCount;
    }, reset);
  }

  function setLiveText(text) {
    update(() => {
      formatted(liveAssistant, text);
      liveAssistant.hidden = !text;
    });
  }

  function setReasoning(text, reset = false) {
    update(() => {
      const wasOpen = !reset && liveReasoning.querySelector("details")?.open;
      const row = reasoning("live-reasoning-row", text);
      row.open = Boolean(wasOpen);
      liveReasoning.replaceChildren(row);
      liveReasoning.hidden = !text;
    });
  }

  function setTools(tools, reset = false) {
    update(() => {
      const open = new Set(reset ? [] : [...liveTools.querySelectorAll("details[open]")].map(detail => detail.dataset.id));
      liveTools.replaceChildren(...tools.map(tool => {
        const row = toolRow({ id: tool.name, label: tool.name, preview: firstLine(tool.text),
          status: "Running", sections: [["Output", tool.text]] });
        row.open = open.has(tool.name);
        return row;
      }));
      liveTools.hidden = !tools.length;
    });
  }

  function optionLabel(option) {
    if (option == null) return "";
    if (typeof option === "string") return option;
    return option.label ?? option.value ?? option.id ?? String(option);
  }

  function optionDescription(question, option) {
    const label = optionLabel(option);
    if (option && typeof option === "object" && option.description) return String(option.description).trim();
    const details = Array.isArray(question?.options) ? question.options : (question?.optionDetails ?? []);
    const detail = details.find(entry => entry && (entry.label === label || entry.id === label));
    return (detail?.description ?? "").trim();
  }

  function dispatchAnswers(approval, choice, answers) {
    window.pharosTransport.dispatch("resolveApproval", {
      choice, approvalId: approval.approvalId, sessionId: approval.sessionId, answers
    });
  }

  // Questions are a separate card family and hit their own endpoint/outcome
  // vocabulary; an answer never becomes an ApprovalDecision.
  function dispatchQuestionAnswers(request, choice, answers) {
    window.pharosTransport.dispatch("resolveQuestion", {
      choice, requestId: request.requestId, sessionId: request.sessionId, scope: request.scope, answers
    });
  }

  function submittedGuard(form) {
    // The answer card must accept exactly one submission; replays are dropped
    // here and the server is idempotent as the second line of defence.
    let submitted = false;
    return {
      lock(button) {
        if (submitted) return false;
        submitted = true;
        form.classList.add("is-submitted");
        form.setAttribute("aria-busy", "false");
        for (const control of form.querySelectorAll("button, input, textarea, select")) control.disabled = true;
        if (button) button.value = button.value || "";
        return true;
      }
    };
  }

  // Secret answers are never rendered, serialized back into the DOM, logged, or
  // copied into the "answered" summary. Only the fact that a secret was
  // provided is ever shown.
  function renderSecretField(question, onChange) {
    const input = node("input", "dsh-question-field dsh-question-secret");
    input.type = "password";
    input.autocomplete = "new-password";
    input.spellcheck = false;
    input.setAttribute("autocapitalize", "off");
    input.setAttribute("aria-label", question.prompt || question.question || "Secret answer");
    input.setAttribute("placeholder", "Enter a secret value");
    input.addEventListener("input", () => onChange(input.value));
    input.addEventListener("keydown", event => {
      if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
      event.preventDefault();
      onChange(input.value);
    });
    return input;
  }

  function capabilityChoices(capabilities) {
    const approvals = capabilities?.approvals;
    if (!approvals) return null;
    const choices = [];
    if (approvals.allowOnce) choices.push("allowed_once");
    if (approvals.allowSession) choices.push("allowed_session");
    if (approvals.allowAlways) choices.push("allowed_always");
    if (approvals.reject || approvals.deny) choices.push("rejected");
    if (approvals.cancel) choices.push("cancelled");
    return choices;
  }

  // The approval card renders only what real dsh shows: a modest tool label,
  // the localized one-line reason, and the command/target when one can be
  // extracted. Raw `kind.params` (agentId, callId, displayReason map, …) is
  // never rendered.
  function uiLanguage() {
    const declared = typeof document !== "undefined" ? document?.documentElement?.lang : "";
    const navigatorTag = typeof navigator !== "undefined" ? navigator?.language : "";
    const tag = (typeof declared === "string" && declared.trim()) ? declared.trim() : navigatorTag;
    return (typeof tag === "string" && tag.trim()) ? tag.trim() : "en";
  }

  function collapseLine(value) {
    return typeof value === "string" ? value.replace(/\s+/g, " ").trim() : "";
  }

  // A localized reason is a map like `{ en: "…", zh: "…" }`. Match the exact
  // UI tag, then its primary subtag (en-US → en), then English, then the first
  // string value. Plain strings are used as-is; other values are ignored.
  function localizedLine(value) {
    if (typeof value === "string") return collapseLine(value);
    if (!value || typeof value !== "object" || Array.isArray(value)) return "";
    const entries = Object.entries(value).filter(([, text]) => typeof text === "string" && text.trim());
    if (!entries.length) return "";
    const language = uiLanguage().toLowerCase();
    const find = key => entries.find(([entry]) => entry.toLowerCase() === key);
    const exact = find(language);
    if (exact) return collapseLine(exact[1]);
    const primary = find(language.split("-")[0]);
    if (primary) return collapseLine(primary[1]);
    const english = find("en");
    if (english) return collapseLine(english[1]);
    return collapseLine(entries[0][1]);
  }

  function firstTrimmed(values) {
    for (const value of values) {
      if (typeof value === "string" && value.trim()) return value.trim();
    }
    return "";
  }

  function firstCollapsed(values) {
    for (const value of values) {
      const text = collapseLine(value);
      if (text) return text;
    }
    return "";
  }

  // Pure extraction: { toolName, reason, command }. `command` is null when no
  // command/target string exists; it is never invented from the reason text.
  function approvalPresentation(approval) {
    const kind = approval?.kind && typeof approval.kind === "object" ? approval.kind : {};
    const params = kind.params && typeof kind.params === "object" ? kind.params : {};
    const args = params.arguments && typeof params.arguments === "object" && !Array.isArray(params.arguments)
      ? params.arguments : {};
    const reason = localizedLine(params.displayReason) || localizedLine(kind.displayReason)
      || firstCollapsed([params.reason, kind.reason, kind.explanation]);
    const command = firstTrimmed([
      params.command, params.cmd, params.shell_command,
      kind.command, kind.cmd,
      args.command, args.cmd,
      params.target, params.path, params.file, params.url,
      kind.target, kind.path
    ]) || null;
    return {
      toolName: firstCollapsed([kind.toolName, kind.intent]) || null,
      reason,
      command
    };
  }

  // Long commands stay one ellipsized line by default; <details> reveals the
  // full text (keyboard/assistive-tech accessible without extra JS state).
  function approvalCommandLine(command) {
    const details = node("details", "approval-command-details");
    const summary = node("summary", "approval-command-summary");
    const line = node("span", "approval-command", command);
    line.title = command;
    summary.append(line,
      node("span", "approval-command-toggle approval-command-show", "Show more"),
      node("span", "approval-command-toggle approval-command-hide", "Show less"));
    details.append(summary, node("pre", "approval-command-full", command));
    return details;
  }

  function renderPermissionCard(approval, capabilities) {
    const presentation = approvalPresentation(approval);
    const form = node("form", "dsh-approval-card");
    form.setAttribute("aria-label", "Permission required");
    const guard = submittedGuard(form);
    const body = node("div", "approval-body");
    form.append(node("div", "approval-strip", "Waiting for approval"), body);
    body.append(node("div", "approval-tool-name", presentation.toolName ?? "Permission required"));
    if (presentation.reason) body.append(node("div", "approval-title", presentation.reason));
    if (presentation.command) body.append(approvalCommandLine(presentation.command));
    if (!presentation.reason && !presentation.command) body.append(node("div", "approval-details-missing", "Details unavailable"));
    const controls = node("div", "approval-actions");
    // Per-request `availableChoices` is authoritative; provider capability
    // flags are the fallback when an older producer omits it. A provider never
    // receives a decision it cannot express.
    const available = Array.isArray(approval.availableChoices)
      ? approval.availableChoices
      : capabilityChoices(capabilities);
    const choices = [
      ["rejected", "Reject"],
      ["allowed_once", "Allow once"],
      ["allowed_session", "Allow for session"],
      ["cancelled", "Cancel turn"],
      ["allowed_always", "Always allow"]
    ];
    for (const [choice, label] of choices.filter(([choice]) => !Array.isArray(available) || available.includes(choice))) {
      const button = node("button", "dsh-button" + (choice === "allowed_once" ? " primary" : ""), label);
      button.type = "submit";
      button.value = choice;
      controls.append(button);
    }
    form.append(controls);
    form.addEventListener("submit", event => {
      event.preventDefault();
      const choice = event.submitter?.value;
      if (!choice || !guard.lock(event.submitter)) return;
      dispatchAnswers(approval, choice, {});
    });
    return form;
  }

  function questionHeading(request, index, total) {
    if (total > 1) return "Question " + (index + 1) + " of " + total;
    return request.title || request.intent || "Input requested";
  }

  function questionPrompt(question) {
    return question?.prompt ?? question?.question ?? "Question";
  }

  function questionOptions(question) {
    return Array.isArray(question?.options) ? question.options : [];
  }

  function questionIsMulti(question) {
    return !!(question?.multiSelect ?? question?.isMultiSelect);
  }

  function questionIsSecret(question) {
    return !!(question?.secret ?? question?.isSecret);
  }

  function questionAllowsFreeText(question) {
    return !!(question?.allowFreeText ?? question?.allowsFreeText ?? questionOptions(question).length === 0);
  }

  function renderQuestionCard(request, capabilities) {
    if (request?.answerable === false) {
      const card = node("div", "dsh-question-card");
      card.append(node("div", "dsh-answered-title", "Input request expired"));
      card.append(node("div", "dsh-answered-empty", "The Agent disconnected before this question could be answered."));
      const dismiss = node("button", "dsh-question-action", "Dismiss");
      dismiss.type = "button";
      dismiss.addEventListener("click", () => window.pharosTransport.dispatch("dismissStaleQuestion", { requestId: request.requestId, sessionId: request.sessionId, scope: request.scope }));
      card.append(dismiss);
      return card;
    }
    const questions = Array.isArray(request?.questions) ? request.questions : [];
    const drafts = questions.map(question => {
      const fallback = question?.valueSchema?.default;
      const choices = questionOptions(question);
      const defaults = Array.isArray(fallback) ? fallback : (typeof fallback === "boolean" || (typeof fallback === "string" && choices.length) ? [String(fallback)] : []);
      const selected = defaults.map(value => questionOptions(question).find(option => String(option.id) === String(value))?.label ?? String(value));
      const custom = (typeof fallback === "string" && !choices.length) || typeof fallback === "number" ? String(fallback) : "";
      return { id: question.id, selected, custom, skipped: false };
    });
    let index = 0;
    const card = node("div", "dsh-question-card");
    card.setAttribute("role", "form");
    card.setAttribute("aria-label", "Input requested");
    const guard = submittedGuard(card);

    function isFilled(item) {
      return item.selected.length > 0 || item.custom.trim() !== "";
    }

    // OpenCode's conditions refer to earlier fields and compare native values,
    // including membership in a multi-select. Hidden fields use their default.
    function formActivity() {
      const values = {};
      return questions.map((question, i) => {
        const schema = question.valueSchema ?? {};
        const active = !Array.isArray(schema['x-pharos-when']) || schema['x-pharos-when'].every(condition => {
          if (!(condition.key in values)) return false;
          const actual = values[condition.key];
          const equal = Array.isArray(actual) ? actual.includes(condition.value) : actual === condition.value;
          return condition.op === 'eq' ? equal : condition.op === 'neq' ? !equal : false;
        });
        if (!active) return false;
        const draft = drafts[i];
        let raw = draft.selected.map(label => questionOptions(question).find(option => option.label === label || option.id === label)?.id ?? label);
        if (draft.custom !== '') raw.push(draft.custom);
        let value = raw.length ? (questionIsMulti(question) ? raw : raw[0]) : undefined;
        if (schema['x-pharos-hidden'] === true && schema.default !== undefined) value = schema.default;
        if (value !== undefined && schema.type === 'boolean') value = value === 'true' || value === true;
        if (value !== undefined && (schema.type === 'integer' || schema.type === 'number')) value = Number(value);
        if (value !== undefined) values[question.id] = value;
        return true;
      });
    }

    // The wire shape is {questionId: [values]}; transport.js converts it to the
    // question family's [{questionId, selected, text?}] answer list.
    function collectAnswers() {
      const out = {};
      const active = formActivity();
      questions.forEach((question, i) => {
        if (!active[i] || question.valueSchema?.['x-pharos-hidden'] === true) return;
        const item = drafts[i];
        if (!question.required && !isFilled(item) && item.skipped === false && question.valueSchema?.default === undefined) return;
        const text = item.skipped ? "" : (question.valueSchema ? item.custom : item.custom.trim());
        if (item.skipped) out[question.id] = [];
        else if (text) out[question.id] = questionIsMulti(question) ? [...item.selected, text] : [text];
        else if (!item.selected.length && ["string", "array"].includes(question.valueSchema?.type)) out[question.id] = [""];
        else out[question.id] = [...item.selected];
      });
      return out;
    }

    // Drop every secret from the in-memory draft before dispatching. Nothing
    // below this point may serialize it back into the page.
    function clearSecrets() {
      questions.forEach((question, i) => {
        if (questionIsSecret(question)) {
          drafts[i].custom = "";
          drafts[i].selected = [];
        }
      });
    }

    function submitAll(submitter, choice = "allowed_once") {
      if (!guard.lock(submitter)) return;
      const answers = collectAnswers();
      clearSecrets();
      dispatchQuestionAnswers(request, choice, answers);
    }

    function skipAll(submitter) {
      // Skipping every question is not a denial: it is a dismissed question
      // batch, which maps onto the provider's skip/cancel vocabulary.
      const active = formActivity();
      if (drafts.every((draft, i) => !active[i] || questions[i].valueSchema?.['x-pharos-hidden'] === true || draft.skipped)) submitAll(submitter, "skipped");
      else submitAll(submitter, "allowed_once");
    }

    function advance(submitter) {
      const active = formActivity();
      const next = questions.findIndex((question, i) => i > index && active[i] && question.valueSchema?.['x-pharos-hidden'] !== true);
      if (next < 0) submitAll(submitter, drafts.every(draft => draft.skipped) ? 'skipped' : 'allowed_once');
      else { index = next; render(); }
    }

    function render() {
      const active = formActivity();
      const visible = questions.map((question, i) => active[i] && question.valueSchema?.['x-pharos-hidden'] !== true ? i : -1).filter(i => i >= 0);
      if (!visible.length) {
        card.replaceChildren(node('div', 'dsh-question-title', request.title || 'Input requested'));
        const submit = node('button', 'dsh-button primary', 'Continue');
        submit.type = 'button'; submit.addEventListener('click', () => submitAll(submit)); card.append(submit);
        return;
      }
      if (!visible.includes(index)) index = visible[0];
      const page = visible.indexOf(index);
      const question = questions[index] ?? { id: "q", prompt: request.title || request.intent || "Question", options: [] };
      const draft = drafts[index] ?? { id: question.id, selected: [], custom: "", skipped: false };
      const options = questionOptions(question);
      const hasOptions = options.length > 0;
      const allowsFree = questionAllowsFreeText(question);
      // Only providers that truly expose a secret question may get a masked
      // input; otherwise degrade to plain free text.
      const secretAllowed = !capabilities || capabilities.questions?.secret !== false;
      const last = page >= visible.length - 1;
      card.replaceChildren();

      const header = node("div", "dsh-question-header");
      const heading = node("div", "dsh-question-heading");
      const eyebrow = node("div", "dsh-question-eyebrow", questionHeading(request, page, visible.length));
      const title = node("h2", "dsh-question-title", questionPrompt(question));
      if (question.header) title.title = String(question.header);
      if (question.detail) {
        const detail = node("div", "dsh-question-detail");
        formatted(detail, String(question.detail));
        heading.append(eyebrow, title, detail);
      } else {
        heading.append(eyebrow, title);
      }
      header.append(heading);
      if (visible.length > 1) header.append(node("div", "dsh-question-pager", (page + 1) + " / " + visible.length));
      card.append(header);

      const body = node("div", "dsh-question-body");
      if (question.valueSchema?.['x-pharos-external'] === true) {
        const open = node('button', 'dsh-button', 'Open external step');
        open.type = 'button';
        open.addEventListener('click', () => window.pharosTransport.dispatch('openQuestionExternal', { sessionId:request.sessionId, requestId:request.requestId, fieldId:question.id, scope:request.scope }));
        body.append(open);
      }
      if (hasOptions) {
        const list = node("div", "dsh-question-options");
        list.setAttribute("role", questionIsMulti(question) ? "group" : "radiogroup");
        list.setAttribute("aria-label", questionPrompt(question));
        options.forEach((option, optionIndex) => {
          const labelText = optionLabel(option);
          const desc = optionDescription(question, option);
          const selected = draft.selected.includes(labelText);
          const row = node("div", "dsh-question-option-row" + (selected ? " is-selected" : ""));
          const btn = node("button", "dsh-question-option", null);
          btn.type = "button";
          btn.setAttribute("role", questionIsMulti(question) ? "checkbox" : "radio");
          btn.setAttribute("aria-checked", selected ? "true" : "false");
          const mark = node("span", questionIsMulti(question) ? "dsh-question-check" : "dsh-question-number");
          mark.textContent = questionIsMulti(question) ? (selected ? "✓" : "") : String(optionIndex + 1);
          mark.classList.toggle("is-on", selected);
          const copy = node("span", "dsh-question-option-copy");
          copy.append(node("span", "dsh-question-option-label", labelText));
          if (desc) copy.append(node("span", "dsh-question-option-desc", desc));
          btn.append(mark, copy);
          btn.addEventListener("click", () => {
            if (questionIsMulti(question)) {
              const set = new Set(draft.selected);
              if (set.has(labelText)) set.delete(labelText); else set.add(labelText);
              draft.selected = [...set];
            } else {
              draft.selected = [labelText];
              draft.custom = "";
            }
            draft.skipped = false;
            render();
          });
          btn.addEventListener("keydown", event => {
            if (event.key !== "Enter" || event.shiftKey) return;
            event.preventDefault();
            if (questionIsMulti(question)) {
              btn.click();
            } else {
              draft.selected = [labelText];
              draft.skipped = false;
            }
            advance(btn);
          });
          row.append(btn);
          list.append(row);
        });
        body.append(list);
      }
      if (allowsFree) {
        const wrap = node("div", hasOptions ? "dsh-question-custom-row" : "dsh-question-custom-block");
        const secret = questionIsSecret(question) && secretAllowed;
        const schema = question?.valueSchema ?? {};
        const inputType = schema.type === "integer" || schema.type === "number" ? "number"
          : schema.format === "date" ? "date" : schema.format === "date-time" ? "text"
          : schema.format === "email" ? "email" : schema.format === "uri" ? "url" : null;
        const field = secret ? renderSecretField(question, value => { draft.custom = value; draft.skipped = false; }) : node(inputType ? "input" : "textarea", "dsh-question-field");
        if (!secret) {
          if (inputType) {
            field.type = inputType;
            if (inputType === "number") {
              field.step = schema.type === "integer" ? "1" : "any";
              if (schema.minimum != null) field.min = String(schema.minimum);
              if (schema.maximum != null) field.max = String(schema.maximum);
            }
          } else field.rows = hasOptions ? 1 : 2;
          field.placeholder = hasOptions ? "Or type your own answer" : "Type an answer";
          field.setAttribute("aria-label", questionPrompt(question));
          field.value = draft.custom;
          field.addEventListener("input", () => {
            draft.custom = field.value;
            draft.skipped = false;
            field.style.height = "auto";
            field.style.height = Math.min(field.scrollHeight, 160) + "px";
          });
          field.addEventListener("keydown", event => {
            if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
            event.preventDefault();
            draft.custom = field.value;
            if (!questionIsMulti(question) && field.value.trim()) draft.selected = [];
            advance(field);
          });
        } else {
          draft.custom = "";
          if (field.value) field.value = "";
        }
        wrap.append(field);
        if (secret) wrap.append(node("div", "dsh-question-secret-note", "This value is submitted once and never displayed again."));
        body.append(wrap);
      }
      card.append(body);

      const footer = node("div", "dsh-question-footer");
      const nav = node("div", "dsh-question-nav");
      if (page > 0) {
        const back = node("button", "dsh-button", "Back");
        back.type = "button";
        back.addEventListener("click", () => { index = visible[page - 1]; render(); });
        nav.append(back);
      }
      const skip = node("button", "dsh-button dsh-question-skip", "Skip");
      skip.type = "button";
      skip.addEventListener("click", () => {
        draft.selected = [];
        draft.custom = "";
        draft.skipped = true;
        const nextVisible = formActivity().some((active, i) => i > index && active && questions[i].valueSchema?.['x-pharos-hidden'] !== true);
        if (!nextVisible) skipAll(skip);
        else advance(skip);
      });
      nav.append(skip);
      const next = node("button", "dsh-button primary", last ? "Submit" : "Next");
      next.type = "button";
      next.addEventListener("click", () => {
        if (!isFilled(draft) && !draft.skipped && !["string", "array"].includes(question.valueSchema?.type)) {
          let hint = footer.querySelector(".dsh-question-feedback");
          if (!hint) {
            hint = node("div", "dsh-question-feedback", "Select an option, type an answer, or skip.");
            footer.insertBefore(hint, nav);
          }
          return;
        }
        advance(next);
      });
      const actions = node("div", "dsh-question-actions");
      actions.append(next);
      footer.append(nav, actions);
      card.append(footer);
    }
    render();
    return card;
  }

  function answeredValue(question, answer) {
    if (question?.secret || question?.isSecret || answer?.secretProvided) return "•••• provided";
    const values = [];
    if (Array.isArray(answer?.selected)) {
      for (const value of answer.selected) if (typeof value === "string" && value) values.push(value);
    }
    if (typeof answer?.text === "string" && answer.text) values.push(answer.text);
    return values.length ? values.join(", ") : "Skipped";
  }

  function renderAnsweredCard(item) {
    const card = node("div", "dsh-question-card dsh-answered-card");
    card.setAttribute("aria-label", "Answered");
    const header = node("div", "dsh-answered-header");
    const glyph = node("span", "dsh-answered-glyph", "✓");
    glyph.setAttribute("aria-hidden", "true");
    const title = node("span", "dsh-answered-title", item.intent || "Input provided");
    const outcome = item.decision === "rejected" ? "Declined"
      : item.decision === "cancelled" ? "Cancelled"
      : "Answered";
    header.append(glyph, title, node("span", "dsh-answered-outcome", outcome));
    card.append(header);
    const list = node("div", "dsh-answered-list");
    if (item.kind?.type === "structuredQuestionnaire") {
      // v1 record read-only view (migrated; never answerable).
      const questions = Array.isArray(item.kind.questions) ? item.kind.questions : [];
      const answers = Array.isArray(item.answers) ? item.answers : [];
      if (!answers.length) list.append(node("div", "dsh-answered-empty", "No answer was recorded."));
      for (const question of questions) {
        const answer = answers.find(entry => entry.questionId === question.id) ?? null;
        const row = node("div", "dsh-answered-row");
        row.append(node("span", "dsh-answered-question", question.question || question.id));
        row.append(node("span", "dsh-answered-value", answeredValue(question, answer)));
        list.append(row);
      }
    } else {
      const row = node("div", "dsh-answered-row");
      row.append(node("span", "dsh-answered-question", item.kind?.toolName || item.intent || "Permission"));
      row.append(node("span", "dsh-answered-value", outcome === "Answered" ? "Allowed once" : outcome));
      list.append(row);
    }
    card.append(list);
    return card;
  }

  function renderAnsweredQuestionCard(item) {
    const card = node("div", "dsh-question-card dsh-answered-card");
    card.setAttribute("aria-label", "Answered");
    const header = node("div", "dsh-answered-header");
    const glyph = node("span", "dsh-answered-glyph", "✓");
    glyph.setAttribute("aria-hidden", "true");
    const title = node("span", "dsh-answered-title", item.title || item.intent || "Input provided");
    const outcome = item.outcome === "cancelled" ? "Cancelled"
      : item.outcome === "skipped" ? "Skipped"
      : item.outcome === "timedOut" ? "Timed out"
      : "Answered";
    header.append(glyph, title, node("span", "dsh-answered-outcome", outcome));
    card.append(header);
    const list = node("div", "dsh-answered-list");
    const questions = Array.isArray(item.questions) ? item.questions : [];
    const answers = Array.isArray(item.answers) ? item.answers : [];
    if (!answers.length) list.append(node("div", "dsh-answered-empty", "No answer was recorded."));
    for (const question of questions) {
      const answer = answers.find(entry => entry.questionId === question.id) ?? null;
      const row = node("div", "dsh-answered-row");
      row.append(node("span", "dsh-answered-question", questionPrompt(question)));
      row.append(node("span", "dsh-answered-value", answeredValue(question, answer)));
      list.append(row);
    }
    card.append(list);
    return card;
  }

  let currentApproval = null;
  let currentAnswered = [];
  let currentQuestion = null;
  let currentAnsweredQuestions = [];
  let currentCapabilities = null;
  const serverCards = new Map();
  function setServerQuestions(questions, failures = {}) {
    if (!serverQuestionSlot) return;
    const active = Array.isArray(questions) ? questions.filter(q => q?.requestId && q.scope?.kind === 'server') : [];
    const keep = new Set(active.map(q => q.requestId));
    for (const id of serverCards.keys()) if (!keep.has(id)) serverCards.delete(id);
    const cards = active.map(question => {
      const signature = JSON.stringify({scope: question.scope, questions: question.questions, title: question.title, answerable: question.answerable !== false, failure: failures[question.requestId] ?? 0});
      const cached = serverCards.get(question.requestId);
      if (cached?.signature === signature) return cached.element;
      const wrapper = node('section', 'dsh-server-question');
      wrapper.append(node('div', 'dsh-server-question-scope', `${question.scope.providerInstance} · ${question.scope.directory}`));
      wrapper.append(renderQuestionCard(question, null));
      serverCards.set(question.requestId, { signature, element: wrapper });
      return wrapper;
    });
    serverQuestionSlot.replaceChildren(...cards);
    serverQuestionSlot.hidden = cards.length === 0;
  }

  // Both interaction families render into the same inline slot, each card
  // anchored independently: a permission approval and a question can be pending
  // at the same time without hiding one another.
  function setApproval(approval, answered, capabilities, question, answeredQuestions) {
    currentApproval = approval ?? null;
    currentAnswered = Array.isArray(answered) ? answered.slice(-4) : [];
    currentQuestion = question ?? null;
    currentAnsweredQuestions = Array.isArray(answeredQuestions) ? answeredQuestions.slice(-4) : [];
    currentCapabilities = capabilities ?? null;
    update(() => {
      const cards = [];
      if (currentQuestion) cards.push(renderQuestionCard(currentQuestion, currentCapabilities));
      if (currentApproval) {
        const questionnaire = currentApproval.kind?.type === "structuredQuestionnaire";
        cards.push(questionnaire
          ? renderQuestionCard(currentApproval, currentCapabilities)
          : renderPermissionCard(currentApproval, currentCapabilities));
      }
      for (const item of currentAnswered) {
        if (!item?.approvalId || item.approvalId === currentApproval?.approvalId) continue;
        cards.push(renderAnsweredCard(item));
      }
      for (const item of currentAnsweredQuestions) {
        if (!item?.requestId || item.requestId === currentQuestion?.requestId) continue;
        cards.push(renderAnsweredQuestionCard(item));
      }
      approvalSlot.replaceChildren(...cards);
      approvalSlot.hidden = cards.length === 0;
    });
  }

  function svgIcon(path, viewBox="0 0 24 24") {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", viewBox);
    svg.setAttribute("aria-hidden", "true");
    const el = document.createElementNS(ns, "path");
    el.setAttribute("d", path);
    svg.append(el);
    return svg;
  }

  function setProgress(goal, todos, reset) {
    if (!progress) return;
    const wasCollapsed = !reset && progress.querySelector(".dsh-todo-panel")?.classList.contains("is-collapsed");
    progress.replaceChildren();
    if (goal) {
      const bar = node("div", "dsh-goal-bar");
      bar.setAttribute("role", "status");
      const glyph = node("span", "dsh-goal-glyph");
      glyph.setAttribute("aria-hidden", "true");
      glyph.append(svgIcon("M12 3v3M12 18v3M3 12h3M18 12h3M6.3 6.3l2.1 2.1M15.6 15.6l2.1 2.1M17.7 6.3l-2.1 2.1M8.4 15.6l-2.1 2.1M12 8a4 4 0 1 1 0 8 4 4 0 0 1 0-8z"));
      const label = node("span", "dsh-goal-label", "Goal");
      const objective = node("span", "dsh-goal-objective", goal.objective ?? "");
      if (goal.status) objective.title = goal.status;
      bar.append(glyph, label, objective);
      progress.append(bar);
    }
    if (todos.length) {
      const panel = node("section", "dsh-todo-panel");
      const body = node("div", "dsh-todo-body");
      const completed = todos.filter(todo => todo.status === "completed").length;
      const header = node("button", "dsh-todo-header");
      header.type = "button";
      header.setAttribute("aria-expanded", String(!wasCollapsed));
      const lead = node("span", "dsh-todo-lead");
      lead.setAttribute("aria-hidden", "true");
      lead.append(svgIcon("M9 11l3 3L22 4M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"));
      const chevron = node("span", "dsh-todo-chevron");
      chevron.setAttribute("aria-hidden", "true");
      chevron.append(svgIcon(wasCollapsed ? "M6 15l6-6 6 6" : "M6 9l6 6 6-6"));
      header.append(lead, node("span", "dsh-todo-title", "Todo"),
        node("span", "dsh-todo-progress", completed + "/" + todos.length), chevron);
      const list = node("ul", "dsh-todo-list");
      const statusLabel = { completed: "Completed", inProgress: "In progress", pending: "Pending" };
      for (const todo of todos) {
        const item = node("li", "dsh-todo-item");
        item.dataset.status = todo.status || "pending";
        const glyph = node("span", "dsh-todo-glyph");
        const dot = node("span", "dsh-todo-dot");
        const label = statusLabel[todo.status] ?? "Unknown";
        glyph.setAttribute("role", "img");
        glyph.setAttribute("aria-label", label);
        glyph.append(dot);
        const content = node("span", "dsh-todo-content", todo.text);
        item.append(glyph, content);
        if (typeof todo.priority === "string" && todo.priority.length) {
          const priority = node("span", "dsh-todo-priority", todo.priority);
          priority.setAttribute("aria-label", "Priority: " + todo.priority);
          item.append(priority);
        }
        list.append(item);
      }
      if (wasCollapsed) panel.classList.add("is-collapsed");
      header.addEventListener("click", () => {
        const collapsed = panel.classList.toggle("is-collapsed");
        header.setAttribute("aria-expanded", String(!collapsed));
        chevron.replaceChildren(svgIcon(collapsed ? "M6 15l6-6 6 6" : "M6 9l6 6 6-6"));
      });
      body.append(header, list);
      panel.append(body);
      progress.append(panel);
    }
    progress.hidden = !progress.childElementCount;
  }


  function queueIcon(kind) {
    const paths = {
      queue: "M4 6h16M4 12h16M4 18h10",
      chevronUp: "m5 14 7-7 7 7",
      chevronDown: "m5 10 7 7 7-7",
      edit: "M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4Z",
      close: "M6 6l12 12M18 6 6 18",
      check: "M5 13l4 4L19 7",
      trash: "M4 7h16M9 7V5h6v2m-8 0v12h10V7",
      send: "M5 12h14M13 6l6 6-6 6",
    };
    return svgIcon(paths[kind] || paths.queue, "0 0 24 24");
  }

  let queueCollapsed = true;
  let queueEditing = null;

  function emitQueue(action, id, text) {
    window.dispatchEvent(new CustomEvent("pharos-queue", { detail: { action, id, text } }));
  }

  function setQueue(items, opts = {}) {
    update(() => {
      if (!queueDock) return;
      const rows = Array.isArray(items) ? items : [];
      const running = !!opts.running;
      const count = rows.length;
      queueDock.hidden = count === 0;
      queueDock.replaceChildren();
      if (count === 0) {
        queueCollapsed = true;
        queueEditing = null;
        return;
      }
      if (opts.reset) queueCollapsed = true;
      if (queueEditing && !rows.some(row => row.id === queueEditing.id)) queueEditing = null;
      const interaction = queueEditing !== null;
      const expanded = !queueCollapsed || interaction || count === 1;
      const listVisible = count === 1 || expanded;
      const panel = node("div", "dsh-queue-panel");
      if (count > 1) {
        const header = node("button", "dsh-queue-header");
        header.type = "button";
        header.disabled = interaction;
        header.setAttribute("aria-expanded", String(expanded));
        const lead = node("span", "dsh-queue-lead");
        lead.append(queueIcon("queue"));
        const title = node("span", "dsh-queue-count", count + " queued messages");
        const chevron = node("span", "dsh-queue-chevron");
        chevron.append(queueIcon(expanded ? "chevronDown" : "chevronUp"));
        header.append(lead, title, chevron);
        header.addEventListener("click", () => {
          queueCollapsed = !queueCollapsed;
          setQueue(rows, { running });
        });
        panel.append(header);
      }
      const list = node("ul", "dsh-queue-list");
      list.hidden = !listVisible;
      if (listVisible) {
        for (const [index, row] of rows.entries()) {
          const item = node("li", "dsh-queue-row");
          item.dataset.queueId = row.id;
          if (count === 1) {
            const lead = node("span", "dsh-queue-lead");
            lead.append(queueIcon("queue"));
            item.append(lead);
          }
          const editing = queueEditing && queueEditing.id === row.id;
          if (editing) {
            const input = node("input", "dsh-queue-editor");
            input.type = "text";
            input.value = queueEditing.text;
            input.setAttribute("aria-label", "Edit queued message");
            input.addEventListener("input", () => { queueEditing = { id: row.id, text: input.value }; });
            input.addEventListener("keydown", event => {
              if (event.key === "Enter") { event.preventDefault(); emitQueue("edit", row.id, input.value); queueEditing = null; }
              if (event.key === "Escape") { queueEditing = null; setQueue(rows, { running }); }
            });
            item.append(input);
            const actions = node("div", "dsh-queue-actions");
            const save = node("button", "dsh-queue-action");
            save.type = "button"; save.title = "Save queued message"; save.setAttribute("aria-label", "Save queued message");
            save.append(queueIcon("check"));
            save.addEventListener("click", () => { emitQueue("edit", row.id, input.value); queueEditing = null; });
            const cancel = node("button", "dsh-queue-action");
            cancel.type = "button"; cancel.title = "Cancel editing"; cancel.setAttribute("aria-label", "Cancel editing");
            cancel.append(queueIcon("close"));
            cancel.addEventListener("click", () => { queueEditing = null; setQueue(rows, { running }); });
            actions.append(save, cancel);
            item.append(actions);
          } else {
            item.append(node("span", "dsh-queue-preview", row.text ?? ""));
            const editable = !row.state || row.state === "pending";
            if (!editable) item.append(node("span", "dsh-queue-status", row.state === "uncertain" ? "Delivery unknown" : "Sending"));
            const actions = node("div", "dsh-queue-actions");
            if (row.state === "uncertain") {
              const retry = node("button", "dsh-queue-action", "Retry (may duplicate)");
              retry.type = "button"; retry.addEventListener("click", () => emitQueue("retry", row.id));
              const discard = node("button", "dsh-queue-action", "Remove");
              discard.type = "button"; discard.addEventListener("click", () => emitQueue("discard", row.id));
              actions.append(retry, discard);
              item.append(actions);
              list.append(item);
              continue;
            }
            const up = node("button", "dsh-queue-action");
            up.type = "button"; up.title = "Move queued message up"; up.setAttribute("aria-label", "Move queued message up");
            up.dataset.queueAction = "moveUp";
            up.disabled = !editable || index === 0 || (!!rows[index - 1]?.state && rows[index - 1].state !== "pending");
            up.append(queueIcon("chevronUp"));
            up.addEventListener("click", () => { if (index > 0) emitQueue("moveUp", row.id); });
            const down = node("button", "dsh-queue-action");
            down.type = "button"; down.title = "Move queued message down"; down.setAttribute("aria-label", "Move queued message down");
            down.dataset.queueAction = "moveDown";
            down.disabled = !editable || index === rows.length - 1 || (!!rows[index + 1]?.state && rows[index + 1].state !== "pending");
            down.append(queueIcon("chevronDown"));
            down.addEventListener("click", () => { if (index < rows.length - 1) emitQueue("moveDown", row.id); });
            const edit = node("button", "dsh-queue-action");
            edit.type = "button"; edit.title = "Edit queued message"; edit.setAttribute("aria-label", "Edit queued message");
            edit.disabled = !editable;
            edit.append(queueIcon("edit"));
            edit.addEventListener("click", () => { queueEditing = { id: row.id, text: row.text ?? "" }; setQueue(rows, { running }); });
            const remove = node("button", "dsh-queue-action");
            remove.type = "button"; remove.title = "Remove queued message"; remove.setAttribute("aria-label", "Remove queued message");
            remove.disabled = !editable;
            remove.append(queueIcon("trash"));
            remove.addEventListener("click", () => emitQueue("remove", row.id));
            actions.append(up, down, edit, remove);
            item.append(actions);
          }
          list.append(item);
        }
      }
      panel.append(list);
      queueDock.append(panel);
      if (queueEditing) queueDock.querySelector(".dsh-queue-editor")?.focus();
    });
  }

  stream.addEventListener("scroll", () => refreshJump(atBottom()), { passive: true });
  byId("dsh-jump-latest")?.addEventListener("click", () => {
    stream.scrollTo({ top: stream.scrollHeight, behavior: "smooth" });
    refreshJump(true);
  });

  const composerSeat = byId("dsh-composer-seat");
  const chatPane = stream?.closest(".gb-chat");
  function publishSeatHeight() {
    if (!composerSeat || !chatPane) return;
    const height = composerSeat.offsetHeight || 152;
    chatPane.style.setProperty("--dsh-composer-seat-height", height + "px");
  }
  if (composerSeat && typeof ResizeObserver === "function") {
    new ResizeObserver(publishSeatHeight).observe(composerSeat);
  }
  publishSeatHeight();

  window.pharosAPI = {
    setTurns, setLiveText, setReasoning, setApproval, setServerQuestions, setTools, setProgress, setQueue,
    approvalPresentation,
    setTheme(isDark) {
      stream.classList.toggle("theme-light", !isDark);
      composerDock?.classList.toggle("theme-light", !isDark);
    },
    setRunning(active) { update(() => { running.hidden = !active; }); },
    setEmptyLabel(hasSelection) { update(() => { empty.textContent = hasSelection ? "No messages yet" : "Choose a session"; }); },
    setCommandResult(message) {
      const result = byId("dsh-command-result");
      update(() => { result.hidden = !message; result.textContent = message ?? ""; });
    },
    setError(message) {
      const error = byId("dsh-error");
      update(() => {
        error.hidden = !message;
        error.querySelector("span").textContent = message ?? "";
      });
    }
  };
})();
