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
  const approvalTakeover = byId("dsh-approval-takeover");
  const composerFallback = byId("dsh-composer-fallback");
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

  function setTakeover(active) {
    if (approvalTakeover) approvalTakeover.hidden = !active;
    composerFallback?.classList.toggle("is-hidden-by-takeover", !!active);
  }

  function setApproval(approval) {
    update(() => {
      approvalSlot.replaceChildren();
      approvalSlot.hidden = !approval;
      setTakeover(!!approval);
      if (!approval) return;
      const form = node("form", "dsh-approval-card");
      const { kind } = approval;
      const questionnaire = kind.type === "structuredQuestionnaire";
      const body = node("div", "approval-body");
      const fields = [];
      form.append(node("div", "approval-strip", questionnaire ? "Input requested" : "Permission required"), body);
      body.append(node("div", "approval-title", kind.toolName ?? kind.intent ?? "Permission required"));
      if (questionnaire) {
        for (const question of kind.questions) {
          const field = node("fieldset", "approval-command");
          field.append(node("legend", "", question.question));
          for (const option of question.options) {
            const label = node("label", "approval-option");
            const input = node("input", "");
            input.type = question.isMultiSelect ? "checkbox" : "radio";
            input.name = question.id;
            input.value = option;
            label.append(input, document.createTextNode(option));
            field.append(label);
          }
          let custom;
          if (question.allowsFreeText || !question.options.length) {
            custom = node("input", "approval-free-text");
            custom.type = question.isSecret ? "password" : "text";
            custom.placeholder = question.options.length ? "Other answer" : "Type an answer";
            custom.setAttribute("aria-label", question.question);
            custom.autocomplete = "off";
            field.append(custom);
          }
          fields.push({ question, field, custom });
          body.append(field);
        }
      } else {
        if (kind.explanation) body.append(node("pre", "approval-command", kind.explanation));
        if (kind.params && Object.keys(kind.params).length) body.append(node("pre", "approval-command", formatValue(kind.params)));
        if (!kind.explanation && (!kind.params || !Object.keys(kind.params).length)) body.append(node("pre", "approval-command", "Details unavailable"));
      }
      const controls = node("div", "approval-actions");
      const choices = [["rejected", "Reject"], ["allowed_once", questionnaire ? "Submit" : "Allow once"]];
      if (!questionnaire && approval.availableChoices?.includes("cancelled")) choices.push(["cancelled", "Cancel turn"]);
      if (!questionnaire) choices.push(["allowed_always", "Always allow"]);
      const available = approval.availableChoices;
      for (const [choice, label] of choices.filter(([choice]) => !Array.isArray(available) || available.includes(choice))) {
        const button = node("button", "dsh-button" + (choice === "allowed_once" ? " primary" : ""), label);
        button.value = choice;
        controls.append(button);
      }
      form.append(controls);
      form.addEventListener("submit", event => {
        event.preventDefault();
        const choice = event.submitter?.value;
        if (!choice) return;
        const answers = Object.fromEntries(fields.map(({ question, field, custom }) => {
          const selected = [...field.querySelectorAll("input:checked")].map(input => input.value);
          const text = custom?.value.trim();
          return [question.id, text ? (question.isMultiSelect ? [...selected, text] : [text]) : selected];
        }));
        window.pharosTransport.dispatch("resolveApproval", { choice, approvalId: approval.approvalId, sessionId: approval.sessionId, answers });
      });
      approvalSlot.append(form);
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
        for (const row of rows) {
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
            const actions = node("div", "dsh-queue-actions");
            const edit = node("button", "dsh-queue-action");
            edit.type = "button"; edit.title = "Edit queued message"; edit.setAttribute("aria-label", "Edit queued message");
            edit.append(queueIcon("edit"));
            edit.addEventListener("click", () => { queueEditing = { id: row.id, text: row.text ?? "" }; setQueue(rows, { running }); });
            const remove = node("button", "dsh-queue-action");
            remove.type = "button"; remove.title = "Remove queued message"; remove.setAttribute("aria-label", "Remove queued message");
            remove.append(queueIcon("trash"));
            remove.addEventListener("click", () => emitQueue("remove", row.id));
            const steer = node("button", "dsh-queue-action");
            steer.type = "button";
            steer.title = running ? "Steer queued message" : "Steering is available only while the agent is running";
            steer.setAttribute("aria-label", "Steer queued message");
            steer.disabled = !running;
            steer.append(queueIcon("send"));
            steer.addEventListener("click", () => { if (running) emitQueue("steer", row.id); });
            actions.append(edit, remove, steer);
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
    setTurns, setLiveText, setReasoning, setApproval, setTools, setProgress, setQueue,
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
