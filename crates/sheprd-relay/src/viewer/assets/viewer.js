(() => {
  let fragment = location.hash.slice(1);
  // The link Sheprd opens to continue the conversation. Kept only while it
  // can still work: the worker takes `fragment` once joined, and this copy
  // is dropped as soon as the link is revoked, expires, or the page goes.
  let continueLink = "";
  // A link with a card names it after /share/; the viewer lives beside it.
  const landing = location.origin + location.pathname.replace(/[^/]*$/, "");
  history.replaceState(null, "", location.pathname);

  const SVG_NS = "http://www.w3.org/2000/svg";

  const STATES = {
    join: ["Invitation", "Join this session?", "Follow the conversation live as it happens. The agent and files stay on the owner's machine, and the owner sees how many people are watching, never who."],
    connecting: ["Connecting", "Connecting to the host", "Opening an end-to-end encrypted WebSocket tunnel."],
    reconnecting: ["Reconnecting", "Reconnecting to the host", "Waiting for the shared session to resume."],
    live: ["Live", "", ""],
    snapshot: ["Snapshot", "", ""],
    offline: ["Unavailable", "Host offline or link revoked", "Ask the owner to check the host and invitation."],
    snapshot_gone: ["Unavailable", "Snapshot unavailable", "This snapshot has expired or was removed by the owner."],
    withdrawn: ["Unavailable", "Access ended", "The owner may have revoked the link or gone offline."],
    expired: ["Expired", "This invitation has expired", "Ask the owner for a new link."],
    ended: ["Ended", "Session ended", "The shared conversation has finished."],
    invalid: ["Unavailable", "Invitation unavailable", "Open the complete invitation link from the owner."],
    version: ["Unsupported", "Unsupported version", "This relay needs a viewer compatible with the invitation."]
  };

  function looksStatic(text) {
    return typeof text === "string" && text.startsWith("s.") && text.length === 45;
  }

  const TOOL_LABELS = {
    read: "Read",
    edit: "Edit",
    delete: "Delete",
    move: "Move",
    search: "Search",
    execute: "Run",
    think: "Think",
    fetch: "Fetch",
    switch_mode: "Mode",
    subagent: "Subagent",
    other: "Tool"
  };

  function svgEl(paths, className = "w-3.5 h-3.5", viewBox = "0 0 16 16") {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", viewBox);
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.6");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("class", className);
    for (const def of paths) {
      const node = document.createElementNS(SVG_NS, def[0]);
      for (const [k, v] of Object.entries(def[1])) node.setAttribute(k, v);
      svg.appendChild(node);
    }
    return svg;
  }

  function userIcon(cls = "w-3 h-3") {
    return svgEl([
      ["circle", { cx: "8", cy: "5.25", r: "2.5" }],
      ["path", { d: "M3 13.25c.7-2.2 2.6-3.25 5-3.25s4.3 1.05 5 3.25" }]
    ], cls);
  }

  function agentIcon(agentName, cls = "w-3 h-3") {
    const lower = (agentName || "").toLowerCase();
    if (lower.includes("claude")) {
      return svgEl([
        ["path", { d: "M8 2v12M2.8 5l10.4 6M13.2 5 2.8 11" }]
      ], cls);
    }
    if (lower.includes("codex") || lower.includes("openai")) {
      return svgEl([
        ["circle", { cx: "8", cy: "8", r: "5.25" }],
        ["circle", { cx: "8", cy: "8", r: "2" }]
      ], cls);
    }
    if (lower.includes("gemini")) {
      return svgEl([
        ["path", { d: "M8 2c.7 3.3 2.7 5.3 6 6-3.3.7-5.3 2.7-6 6-.7-3.3-2.7-5.3-6-6 3.3-.7 5.3-2.7 6-6Z" }]
      ], cls);
    }
    if (lower.includes("pi")) {
      return svgEl([
        ["path", { d: "M3 4.5h10M5.75 4.5v7M10.25 4.5v5.5c0 .9.5 1.5 1.25 1.5" }]
      ], cls);
    }
    return svgEl([
      ["rect", { x: "3", y: "3.5", width: "10", height: "9", rx: "2.2" }],
      ["path", { d: "M6 7.5h.01M10 7.5h.01M6.25 10h3.5" }]
    ], cls);
  }

  function toolKindIcon(kind) {
    const cls = "w-3.5 h-3.5 shrink-0";
    switch (kind) {
      case "execute":
        return svgEl([
          ["path", { d: "M3 4.5 6.5 8 3 11.5M8 11.5h5" }]
        ], cls);
      case "read":
        return svgEl([
          ["path", { d: "M4 2.5h5.5L12.5 5.5v8a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1Z" }],
          ["path", { d: "M9 2.5v3.5h3.5" }]
        ], cls);
      case "edit":
      case "delete":
      case "move":
        return svgEl([
          ["path", { d: "M10.8 2.8a1.5 1.5 0 0 1 2.1 2.1L6 11.8l-3 .7.7-3 7.1-6.7Z" }]
        ], cls);
      case "search":
        return svgEl([
          ["circle", { cx: "7.25", cy: "7.25", r: "4.25" }],
          ["path", { d: "m10.5 10.5 3 3" }]
        ], cls);
      case "fetch":
        return svgEl([
          ["circle", { cx: "8", cy: "8", r: "5.5" }],
          ["path", { d: "M2.75 8h10.5M8 2.5a8 8 0 0 1 0 11M8 2.5a8 8 0 0 0 0 11" }]
        ], cls);
      default:
        return svgEl([
          ["path", { d: "M9.8 3.2a3.2 3.2 0 0 0-3.7 4.4L3 10.7a1.3 1.3 0 0 0 1.8 1.8l3.1-3.1a3.2 3.2 0 0 0 4.4-3.7L10.6 7.4 8.6 5.4l1.2-2.2Z" }]
        ], cls);
    }
  }

  function noticeIconFor(name) {
    const cls = "w-5 h-5";
    if (name === "connecting" || name === "reconnecting") {
      return svgEl([
        ["path", { d: "M8 2.25a5.75 5.75 0 1 1-4.95 2.82" }]
      ], `${cls} spin-slow`);
    }
    if (name === "join") {
      return svgEl([
        ["rect", { x: "3.25", y: "7", width: "9.5", height: "6.75", rx: "1.75" }],
        ["path", { d: "M5.5 7V5a2.5 2.5 0 0 1 5 0v2" }]
      ], cls);
    }
    if (name === "ended") {
      return svgEl([
        ["circle", { cx: "8", cy: "8", r: "5.75" }],
        ["path", { d: "m5.5 8.2 1.7 1.7 3.4-3.6" }]
      ], cls);
    }
    if (name === "expired") {
      return svgEl([
        ["circle", { cx: "8", cy: "8", r: "5.75" }],
        ["path", { d: "M8 4.75V8l2.25 1.5" }]
      ], cls);
    }
    return svgEl([
      ["circle", { cx: "8", cy: "8", r: "5.75" }],
      ["path", { d: "M8 5.25v3.25M8 10.75h.01" }]
    ], cls);
  }

  function copyButton(getText, label = "Copy", compact = false) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = compact
      ? "inline-flex items-center gap-1 text-[11.5px] text-muted hover:text-ink px-1.5 py-0.5 rounded hover:bg-elevated transition-colors cursor-pointer"
      : "inline-flex items-center gap-1 text-[11.5px] text-muted hover:text-ink px-2 py-0.5 rounded-md hover:bg-elevated transition-colors cursor-pointer";
    btn.textContent = label;
    let resetTimer = null;
    btn.addEventListener("click", () => {
      const value = getText();
      if (!navigator.clipboard?.writeText) return;
      navigator.clipboard.writeText(value).then(() => {
        btn.textContent = "Copied";
        clearTimeout(resetTimer);
        resetTimer = setTimeout(() => { btn.textContent = label; }, 1500);
      }).catch(() => {});
    });
    return btn;
  }

  // Linear-time O(N) safe inline Markdown renderer with monotonic lookahead
  // cursors so crafted delimiter runs (e.g. 250k `[` chars) never backtrack.
  // Never creates <a>, <img>, or raw HTML nodes.
  // `depth` counts the inline wrappers open around `text`, eight at most;
  // `scale` is the size `text` reads at, as a multiple of the prose's.
  function renderInline(parent, text, depth = 0, scale = 1) {
    const len = text.length;
    const MAX_LINK_LABEL = 512;
    const MAX_LINK_URL = 1024;
    let i = 0;
    let plainStart = 0;
    let nextNewline = -2;
    let nextTick = -2;
    let nextBold = -2;
    let nextStrike = -2;
    let nextStar = -2;
    let nextRBracket = -2;
    let nextRParen = -2;

    // Bold, italic, and struck text read size marks inside them; inline
    // code stays literal.
    function wrapped(el, inner) {
      if (depth < 8 && inner.includes(":")) renderInline(el, inner, depth + 1, scale);
      else el.textContent = inner;
    }

    function flush(end) {
      if (end > plainStart) {
        parent.append(document.createTextNode(text.slice(plainStart, end)));
      }
    }

    function lineLimit(from) {
      if (nextNewline !== -1 && nextNewline < from) {
        nextNewline = text.indexOf("\n", from);
      }
      return nextNewline === -1 ? len : nextNewline;
    }

    function findOnLine(token, from, cached) {
      let pos = cached;
      if (pos !== -1 && pos < from) {
        pos = text.indexOf(token, from);
      }
      return pos;
    }

    while (i < len) {
      const ch = text[i];
      // `:big[text]` and the other steps (docs/rich-chat.md, Text size and
      // effects): nested up to eight deep, ending with the text it is in.
      const size = ch === ":" && depth < 8 && (i === 0 || !/[\p{L}\p{N}/]/u.test(text[i - 1]))
        ? text.slice(i + 1, i + 8).match(/^(small|big|huge|giant)\[/)
        : null;
      if (size) {
        const open = i + 1 + size[0].length;
        let level = 1;
        let end = open;
        for (; end < len; end++) {
          if (text[end] === "[") level += 1;
          else if (text[end] === "]" && --level === 0) break;
        }
        flush(i);
        const span = document.createElement("span");
        span.className = `text-size text-size-${size[1]}`;
        // Each step is a multiple of the prose's size, never of an
        // enclosing span's, as the desktop draws it.
        const factor = { small: 0.85, big: 1.35, huge: 2, giant: 3 }[size[1]];
        span.style.fontSize = `${+(factor / scale).toFixed(4)}em`;
        renderInline(span, text.slice(open, end), depth + 1, factor);
        parent.appendChild(span);
        i = Math.min(end + 1, len);
        plainStart = i;
        continue;
      }
      if (ch === "`") {
        nextTick = findOnLine("`", i + 1, nextTick);
        const lim = lineLimit(i + 1);
        if (nextTick !== -1 && nextTick < lim && nextTick > i + 1) {
          flush(i);
          const code = document.createElement("code");
          code.className = "inline-code";
          code.textContent = text.slice(i + 1, nextTick);
          parent.appendChild(code);
          i = nextTick + 1;
          plainStart = i;
          continue;
        }
      } else if (ch === "*" && text[i + 1] === "*") {
        nextBold = findOnLine("**", i + 2, nextBold);
        const lim = lineLimit(i + 2);
        if (nextBold !== -1 && nextBold < lim && nextBold > i + 2) {
          flush(i);
          const strong = document.createElement("strong");
          strong.className = "font-semibold text-ink";
          wrapped(strong, text.slice(i + 2, nextBold));
          parent.appendChild(strong);
          i = nextBold + 2;
          plainStart = i;
          continue;
        }
      } else if (ch === "~" && text[i + 1] === "~") {
        nextStrike = findOnLine("~~", i + 2, nextStrike);
        const lim = lineLimit(i + 2);
        if (nextStrike !== -1 && nextStrike < lim && nextStrike > i + 2) {
          flush(i);
          const del = document.createElement("del");
          wrapped(del, text.slice(i + 2, nextStrike));
          parent.appendChild(del);
          i = nextStrike + 2;
          plainStart = i;
          continue;
        }
      } else if (ch === "*") {
        nextStar = findOnLine("*", i + 1, nextStar);
        const lim = lineLimit(i + 1);
        if (nextStar !== -1 && nextStar < lim && nextStar > i + 1) {
          flush(i);
          const em = document.createElement("em");
          wrapped(em, text.slice(i + 1, nextStar));
          parent.appendChild(em);
          i = nextStar + 1;
          plainStart = i;
          continue;
        }
      } else if (ch === "[" || (ch === "!" && text[i + 1] === "[")) {
        const isImage = ch === "!";
        const labelStart = isImage ? i + 2 : i + 1;
        nextRBracket = findOnLine("]", labelStart, nextRBracket);
        const lim = lineLimit(labelStart);
        if (
          nextRBracket !== -1 &&
          nextRBracket < lim &&
          nextRBracket - labelStart <= MAX_LINK_LABEL &&
          (isImage || nextRBracket > labelStart) &&
          text[nextRBracket + 1] === "("
        ) {
          const urlStart = nextRBracket + 2;
          nextRParen = findOnLine(")", urlStart, nextRParen);
          if (
            nextRParen !== -1 &&
            nextRParen < lim &&
            nextRParen > urlStart &&
            nextRParen - urlStart <= MAX_LINK_URL
          ) {
            const label = text.slice(labelStart, nextRBracket);
            flush(i);
            const span = document.createElement("span");
            if (isImage) {
              span.className = "text-muted text-[12.5px]";
              span.textContent = label ? `[image: ${label}]` : "[image]";
            } else {
              span.className = "underline decoration-dotted underline-offset-2 text-accent-ink";
              span.textContent = label;
            }
            parent.appendChild(span);
            i = nextRParen + 1;
            plainStart = i;
            continue;
          }
        }
      }
      i += 1;
    }
    flush(len);
  }

  function isMarkdownFence(lang) {
    const token = (lang || "").trim().split(/\s+/)[0].toLowerCase();
    return token === "markdown" || token === "md";
  }

  function renderCodeBlock(container, lang, codeText, opts = null) {
    const cleanLang = (lang || "").trim().slice(0, 32);
    const langToken = cleanLang.split(/\s+/)[0].toLowerCase();
    const isDiff = langToken === "diff" || langToken === "patch";
    const depth = opts?.depth || 0;
    const isMarkdown = depth === 0 && isMarkdownFence(cleanLang);

    const card = document.createElement("div");
    card.className = "my-2.5 rounded-xl bg-code border border-hairline overflow-hidden";

    const head = document.createElement("div");
    head.className =
      "flex items-center justify-between gap-2 flex-wrap px-3 py-1.5 bg-code-head border-b border-hairline text-[11.5px] text-muted";
    const langEl = document.createElement("span");
    langEl.className = "font-mono uppercase tracking-wider text-[10.5px]";
    langEl.textContent = cleanLang || "code";
    head.appendChild(langEl);

    if (isMarkdown) {
      const blockIndex = opts?.blockCounter ? opts.blockCounter.count++ : 0;
      const blockKey =
        opts && opts.entryId !== undefined
          ? `${opts.epoch ?? ""}:${opts.entryId}:${blockIndex}`
          : null;
      const sourceBlocks = opts?.markdownSourceBlocks || null;
      let showingSource = Boolean(blockKey && sourceBlocks && sourceBlocks.has(blockKey));

      card.dataset.markdownCard = "true";

      const controls = document.createElement("div");
      controls.className = "flex items-center gap-2 shrink-0";

      const segment = document.createElement("div");
      segment.className = "md-segment";
      segment.setAttribute("role", "group");
      segment.setAttribute("aria-label", "Markdown view");

      const previewBtn = document.createElement("button");
      previewBtn.type = "button";
      previewBtn.className = "md-segment-btn";
      previewBtn.textContent = "Preview";

      const sourceBtn = document.createElement("button");
      sourceBtn.type = "button";
      sourceBtn.className = "md-segment-btn";
      sourceBtn.textContent = "Source";

      segment.appendChild(previewBtn);
      segment.appendChild(sourceBtn);
      controls.appendChild(segment);
      controls.appendChild(copyButton(() => codeText, "Copy source", true));
      head.appendChild(controls);
      card.appendChild(head);

      const previewPane = document.createElement("div");
      previewPane.className = "prose-entry md-preview p-3.5 sm:p-4 bg-canvas text-[14px] leading-[1.6] text-ink";

      const pre = document.createElement("pre");
      pre.className = "m-0 p-3 overflow-x-auto thin-scroll text-[12.5px] leading-[1.55] text-ink";
      const code = document.createElement("code");
      pre.appendChild(code);

      card.appendChild(previewPane);
      card.appendChild(pre);

      let previewBuilt = false;
      let sourceBuilt = false;

      function applyMode(showSource) {
        showingSource = showSource;
        card.dataset.view = showSource ? "source" : "preview";
        previewBtn.setAttribute("aria-pressed", showSource ? "false" : "true");
        sourceBtn.setAttribute("aria-pressed", showSource ? "true" : "false");
        if (showSource) {
          if (!sourceBuilt) {
            code.textContent = codeText;
            sourceBuilt = true;
          }
          previewPane.hidden = true;
          pre.hidden = false;
        } else {
          if (!previewBuilt) {
            renderMarkdown(previewPane, codeText, { depth: depth + 1 });
            previewBuilt = true;
          }
          pre.hidden = true;
          previewPane.hidden = false;
        }
        if (blockKey && sourceBlocks) {
          if (showSource) sourceBlocks.add(blockKey);
          else sourceBlocks.delete(blockKey);
        }
      }

      previewBtn.addEventListener("click", () => {
        if (showingSource) applyMode(false);
      });
      sourceBtn.addEventListener("click", () => {
        if (!showingSource) applyMode(true);
      });

      applyMode(showingSource);
      container.appendChild(card);
      return;
    }

    head.appendChild(copyButton(() => codeText, "Copy code", true));
    card.appendChild(head);

    const pre = document.createElement("pre");
    pre.className = "m-0 p-3 overflow-x-auto thin-scroll text-[12.5px] leading-[1.55] text-ink";
    const code = document.createElement("code");
    if (isDiff) {
      const lines = codeText.split("\n");
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        const span = document.createElement("span");
        let cls = "diff-line";
        if (line.startsWith("+") && !line.startsWith("+++")) cls += " diff-add";
        else if (line.startsWith("-") && !line.startsWith("---")) cls += " diff-del";
        else if (line.startsWith("@@")) cls += " diff-hunk";
        span.className = cls;
        span.textContent = line || " ";
        code.appendChild(span);
      }
    } else {
      code.textContent = codeText;
    }
    pre.appendChild(code);
    card.appendChild(pre);
    container.appendChild(card);
  }

  function splitTableRow(line) {
    const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
    return trimmed.split("|").map(cell => cell.trim());
  }

  function isTableSeparator(line) {
    return /^\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?$/.test(line.trim());
  }

  // A fence opens with three or more backticks or tildes, indented by three
  // spaces at most, as every other reader of a reply sees one; a backtick
  // run with another backtick after it is inline code.
  function matchFenceOpen(line) {
    const match = line.match(/^ {0,3}(`{3,}|~{3,})(.*)$/);
    if (!match || (match[1][0] === "`" && match[2].includes("`"))) return null;
    return { count: match[1].length, marker: match[1][0], lang: match[2] };
  }

  // A fence closes as the desktop reads it: at most three spaces, then at
  // least as many of its marker, then only spaces or tabs.
  function isFenceClose(line, count, marker = "`") {
    const close = line.replace(/[ \t\r\n]+$/, "");
    const run = close.replace(/^ +/, "");
    if (close.length - run.length > 3 || run.length < count) return false;
    for (let k = 0; k < run.length; k++) {
      if (run[k] !== marker) return false;
    }
    return true;
  }

  function matchListItem(line) {
    const match = line.match(/^([ \t]*)(?:([-*+])|(\d+)\.)[ \t]+(.*)$/);
    if (!match) return null;
    let indent = 0;
    for (let k = 0; k < match[1].length; k++) {
      indent += match[1][k] === "\t" ? 2 : 1;
    }
    const ordered = match[3] !== undefined;
    return {
      indent,
      type: ordered ? "ol" : "ul",
      start: ordered ? Number.parseInt(match[3], 10) : 1,
      text: match[4]
    };
  }

  function isSpecialBlock(lines, idx, opts = null) {
    const line = lines[idx];
    return (
      matchFenceOpen(line) !== null ||
      (opts?.directives === true && isDirectiveLine(line, opts.nested === true)) ||
      /^(\*{3,}|-{3,}|_{3,})\s*$/.test(line.trim()) ||
      /^(#{1,6})\s+(.+)$/.test(line) ||
      /^>\s?/.test(line) ||
      matchListItem(line) !== null ||
      (line.includes("|") && idx + 1 < lines.length && isTableSeparator(lines[idx + 1]))
    );
  }

  // Chat directives (docs/rich-chat.md, Text size and effects, Suggested next
  // message, Action buttons), read line by line as every other client does:
  // these mirror sheprd_chat_protocol::{directive, next_step, action_button}.
  function directiveStart(line) {
    const start = line.replace(/^ +/, "");
    return line.length - start.length > 3 || start.startsWith("\t") ? null : start;
  }

  function directiveWord(text) {
    const trimmed = text.replace(/^\s+/, "");
    const at = trimmed.search(/[ \t]/);
    return at < 0 ? [trimmed, ""] : [trimmed.slice(0, at), trimmed.slice(at + 1).trim()];
  }

  function directiveEnds(text) {
    if (text === ":::") return "";
    if (!text.endsWith(":::")) return null;
    const before = text.slice(0, -3);
    return /[ \t]$/.test(before) ? before.trimEnd() : null;
  }

  function bubbleEnd(line) {
    return line.trim() === ":::" ? "" : directiveEnds(line.trimEnd());
  }

  function matchDirective(line) {
    const bubbles = ["gentle", "ink", "loud", "slam"];
    const screens = ["balloons", "celebration", "confetti", "echo", "fireworks", "lasers", "love", "spotlight", "wizz", "zap"];
    const interactions = ["countdown", "diff", "drop", "modal", "oauth", "otp", "progress", "runbook", "secret", "spotlight", "urgent"];
    const start = directiveStart(line);
    if (start === null) return null;
    const trimmed = start.trim();
    if (trimmed.startsWith(":::")) {
      const block = trimmed.slice(3);
      if (!block) return { kind: "close" };
      const [name, rest] = directiveWord(block);
      if (interactions.includes(name)) return { kind: "interaction", name, title: rest };
      if (!bubbles.includes(name)) return null;
      let effect = name;
      let text = rest;
      const [second, after] = directiveWord(text);
      if (bubbles.includes(second)) {
        effect = second;
        text = after;
      }
      const before = directiveEnds(text);
      return { kind: "bubble", name: effect, text: before ?? text, closed: before !== null };
    }
    if (!trimmed.startsWith("::")) return null;
    const name = trimmed.slice(2);
    if (screens.includes(name)) return { kind: "screen", name };
    const cue = name.startsWith("cue") ? name.slice(3) : "";
    return /^[ \t]/.test(cue) && cue.trim() ? { kind: "cue", name: cue.trim() } : null;
  }

  function matchNextLine(line) {
    const start = directiveStart(line);
    if (start === null) return null;
    const rest = start.trimEnd();
    if (!rest.startsWith("::next")) return null;
    const after = rest.slice(6);
    return after === "" || /^[ \t]/.test(after) ? after.trim() : null;
  }

  function matchButton(line) {
    const start = directiveStart(line);
    if (start === null) return null;
    let rest = start.trimEnd();
    if (!rest.startsWith("::button[")) return null;
    rest = rest.slice(9);
    const split = rest.indexOf("](");
    if (split < 0) return null;
    const label = rest.slice(0, split).trim();
    rest = rest.slice(split + 2);
    let expires = null;
    if (rest.endsWith("}")) {
      const at = rest.lastIndexOf("){expires=");
      const stamp = at < 0 ? "" : rest.slice(at + 10, -1);
      if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/.test(stamp)) return null;
      expires = Date.parse(stamp);
      if (Number.isNaN(expires)) return null;
      rest = rest.slice(0, at);
    } else if (rest.endsWith(")")) {
      rest = rest.slice(0, -1);
    } else {
      return null;
    }
    const url = rest.trim();
    let bytes = 0;
    for (const ch of url) {
      const code = ch.codePointAt(0);
      bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    }
    const labelChars = [...label].length;
    const labelOk = labelChars >= 1 && labelChars <= 40 && !/[\u0000-\u001f\u007f-\u009f[\]]/.test(label);
    const urlOk = bytes >= 1 && bytes <= 2048 && !/[\s\u0000-\u001f\u007f-\u009f()]/.test(url);
    return labelOk && urlOk ? { label, url, expires } : null;
  }

  // Whether `line` starts a directive block in a reply that reads them;
  // `nested` is inside a bubble or interaction block, which do not nest.
  function isDirectiveLine(line, nested) {
    if (matchNextLine(line) !== null || matchButton(line)) return true;
    const directive = matchDirective(line);
    if (!directive) return false;
    return !nested || directive.kind === "screen" || directive.kind === "cue";
  }

  // An interaction block's settings and body, as the desktop's
  // agent_interactions::parse reads them. Guests only read it: no answer,
  // and never a sign-in URL or code, a secret's name, or where it goes.
  function parseInteraction(name, title, inner) {
    const titles = {
      modal: "Agent needs your attention",
      urgent: "Action required",
      countdown: "Confirm scheduled action",
      otp: "Enter 2FA code",
      oauth: "Complete sign-in",
      secret: "Provide secret securely",
      progress: "Working…",
      runbook: "Shared checklist",
      drop: "Drop a file for the agent",
      diff: "Approve change?",
      spotlight: "Agent highlight"
    };
    const keys = ["scope", "spaces", "cue", "auto_clear", "preset", "choices", "reply", "quick_reply", "seconds", "url", "code", "key", "dest", "save_keychain", "percent", "step", "done", "accept", "file", "target"];
    const block = { name, title: title.trim().slice(0, 160) || titles[name], choices: [], percent: null, step: "", done: false, file: "", steps: [], body: "" };
    const body = [];
    let headers = true;
    for (const raw of inner) {
      const trimmed = raw.trim();
      const runbook = name === "runbook" && trimmed.match(/^[-*] \[([ xX])\] (?:(you|human|agent):)?\s*(.*)$/);
      if (runbook && runbook[3].trim()) {
        if (block.steps.length < 32) {
          block.steps.push({ done: runbook[1] !== " ", agent: runbook[2] === "agent", label: runbook[3].trim() });
        }
        headers = false;
        continue;
      }
      // The host leaves these out of what it shares (sharing/redact.rs);
      // an older host may not, so never show them anywhere in the block.
      if (["oauth", "otp", "secret"].includes(name) && /^\s*(url|code|key|dest)\s*:/.test(raw)) continue;
      const header = headers && trimmed.match(/^([a-z_]+)\s*:(.*)$/);
      if (header && keys.includes(header[1])) {
        const value = header[2].trim();
        if (header[1] === "choices") {
          block.choices = value.split("|").map(c => c.trim()).filter(Boolean).slice(0, 8).map(c => c.slice(0, 80));
        } else if (header[1] === "percent") {
          const percent = Number.parseInt(value.replace(/%+$/, ""), 10);
          if (/^\d+%*$/.test(value) && percent <= 255) block.percent = Math.min(percent, 100);
        } else if (header[1] === "step" && name !== "spotlight") {
          block.step = value.slice(0, 160);
        } else if (header[1] === "done") {
          block.done = ["true", "1", "yes"].includes(value);
        } else if (header[1] === "file") {
          block.file = value.slice(0, 256);
        }
        continue;
      }
      if (trimmed) headers = false;
      body.push(raw);
    }
    block.body = body.join("\n").trim();
    return block;
  }

  function renderInteraction(container, block, opts) {
    const labels = {
      modal: "Question",
      urgent: "Action required",
      countdown: "Countdown",
      otp: "Code requested",
      oauth: "Sign-in",
      secret: "Secret requested",
      progress: "Progress",
      runbook: "Checklist",
      drop: "File requested",
      diff: "Change to approve",
      spotlight: "Highlight"
    };
    const card = document.createElement("div");
    card.className = "interaction";
    card.dataset.interaction = block.name;
    const kind = document.createElement("div");
    kind.className = "interaction-kind";
    kind.textContent = labels[block.name];
    const title = document.createElement("div");
    title.className = "interaction-title";
    renderInline(title, block.title);
    card.append(kind, title);
    if (block.name === "progress") {
      const percent = block.done ? 100 : block.percent;
      if (percent !== null) {
        const bar = document.createElement("div");
        bar.className = "interaction-bar";
        const fill = document.createElement("div");
        fill.className = "interaction-bar-fill";
        fill.style.width = `${percent}%`;
        bar.appendChild(fill);
        card.appendChild(bar);
      }
      if (block.step || block.done) {
        const step = document.createElement("div");
        step.className = "interaction-note";
        step.textContent = block.done ? "Done" : block.step;
        card.appendChild(step);
      }
    }
    if (block.steps.length) {
      const list = document.createElement("ul");
      list.className = "interaction-steps";
      for (const step of block.steps) {
        const li = document.createElement("li");
        li.dataset.done = step.done ? "true" : "false";
        const mark = document.createElement("span");
        mark.className = "interaction-check";
        mark.textContent = step.done ? "✓" : "";
        const who = document.createElement("span");
        who.className = "interaction-who";
        who.textContent = step.agent ? "Agent" : "Owner";
        const label = document.createElement("span");
        renderInline(label, step.label);
        li.append(mark, label, who);
        list.appendChild(li);
      }
      card.appendChild(list);
    }
    if (block.name === "diff" && block.body) {
      renderCodeBlock(card, "diff", block.body, opts);
    } else if (block.body) {
      const body = document.createElement("div");
      body.className = "interaction-body";
      renderMarkdown(body, block.body, { ...opts, nested: true });
      card.appendChild(body);
    }
    if (block.choices.length) {
      const row = document.createElement("div");
      row.className = "interaction-choices";
      for (const choice of block.choices) {
        const chip = document.createElement("span");
        chip.className = "interaction-choice";
        chip.textContent = choice;
        row.appendChild(chip);
      }
      card.appendChild(row);
    }
    container.appendChild(card);
  }

  // Renders the directive block that starts at `lines[i]` in an agent's
  // reply, and returns the index after it; `i` when the line is prose.
  function renderDirective(container, lines, i, opts) {
    const line = lines[i];
    if (matchNextLine(line) !== null) return i + 1;
    if (matchButton(line)) {
      const row = document.createElement("div");
      row.className = "action-buttons";
      let j = i;
      let last = i;
      let placed = false;
      while (j < lines.length) {
        if (!lines[j].trim()) {
          j += 1;
          continue;
        }
        const button = matchButton(lines[j]);
        if (!button) break;
        if (opts.buttons.count < 8) {
          opts.buttons.count += 1;
          const pill = document.createElement("span");
          pill.className = "action-button";
          if (!row.children.length) pill.dataset.primary = "true";
          if (button.expires !== null && Date.now() >= button.expires) pill.dataset.expired = "true";
          pill.textContent = button.label;
          row.appendChild(pill);
        } else {
          // Later buttons show as links, after the row, in written order.
          if (row.children.length && !placed) {
            container.appendChild(row);
            placed = true;
          }
          const p = document.createElement("p");
          renderInline(p, `[${button.label}](${button.url})`);
          container.appendChild(p);
        }
        j += 1;
        last = j;
      }
      if (row.children.length && !placed) container.appendChild(row);
      return last;
    }
    const directive = matchDirective(line);
    if (!directive) return i;
    if (directive.kind === "screen" || directive.kind === "cue") return i + 1;
    if (opts.nested) return i;
    if (directive.kind === "close") return i + 1;
    if (directive.kind === "interaction") {
      const inner = [];
      let fence = null;
      let j = i + 1;
      for (; j < lines.length; j++) {
        const current = lines[j];
        if (fence) {
          if (isFenceClose(current, fence.count, fence.marker)) fence = null;
        } else if (current.trim() === ":::") {
          j += 1;
          break;
        } else if (matchNextLine(current) !== null) {
          continue;
        } else {
          fence = matchFenceOpen(current);
        }
        inner.push(current);
      }
      renderInteraction(container, parseInteraction(directive.name, directive.title, inner), opts);
      return j;
    }
    const inner = directive.text ? [directive.text] : [];
    let j = i + 1;
    if (!directive.closed) {
      let fence = null;
      for (; j < lines.length; j++) {
        const current = lines[j];
        if (fence) {
          if (isFenceClose(current, fence.count, fence.marker)) fence = null;
        } else {
          const end = bubbleEnd(current);
          if (end !== null) {
            if (end) inner.push(end);
            j += 1;
            break;
          }
          fence = matchFenceOpen(current);
        }
        inner.push(current);
      }
    }
    const nested = { ...opts, nested: true };
    if (opts.bubbles.count >= 8) {
      renderMarkdown(container, inner.join("\n"), nested);
      return j;
    }
    opts.bubbles.count += 1;
    const bubble = document.createElement("div");
    bubble.className = `bubble bubble-${directive.name}`;
    bubble.dataset.bubble = directive.name;
    if (directive.name === "ink") {
      bubble.tabIndex = 0;
      bubble.title = "Hover or tap to read";
    }
    renderMarkdown(bubble, inner.join("\n"), nested);
    container.appendChild(bubble);
    return j;
  }

  // Safe block + inline Markdown renderer matching Sheprd's rich chat typography.
  function renderMarkdown(container, rawText, opts = null) {
    const text = (rawText || "").replace(/\r\n/g, "\n");
    const lines = text.split("\n");
    let i = 0;
    if (opts?.directives === true) {
      opts = { ...opts, buttons: opts.buttons || { count: 0 }, bubbles: opts.bubbles || { count: 0 } };
    }

    while (i < lines.length) {
      const line = lines[i];

      // Fenced code block (3+ backticks, including still-streaming unclosed fences).
      const fence = matchFenceOpen(line);
      if (fence) {
        const codeLines = [];
        i += 1;
        while (i < lines.length && !isFenceClose(lines[i], fence.count, fence.marker)) {
          codeLines.push(lines[i]);
          i += 1;
        }
        if (i < lines.length) i += 1;
        renderCodeBlock(container, fence.lang, codeLines.join("\n"), opts);
        continue;
      }

      if (opts?.directives === true) {
        const after = renderDirective(container, lines, i, opts);
        if (after > i) {
          i = after;
          continue;
        }
      }

      if (!line.trim()) {
        i += 1;
        continue;
      }

      // Horizontal rule
      if (/^(\*{3,}|-{3,}|_{3,})\s*$/.test(line.trim())) {
        container.appendChild(document.createElement("hr"));
        i += 1;
        continue;
      }

      // Headings
      const heading = line.match(/^(#{1,6})\s+(.+)$/);
      if (heading) {
        const level = Math.min(heading[1].length + 2, 5);
        const h = document.createElement(`h${level}`);
        renderInline(h, heading[2].trim());
        container.appendChild(h);
        i += 1;
        continue;
      }

      // Markdown table
      if (line.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
        const headers = splitTableRow(line);
        const rows = [];
        i += 2;
        while (i < lines.length && lines[i].includes("|") && lines[i].trim()) {
          rows.push(splitTableRow(lines[i]));
          i += 1;
        }
        const wrap = document.createElement("div");
        wrap.className = "my-2.5 overflow-x-auto thin-scroll rounded-xl border border-hairline";
        const table = document.createElement("table");
        table.className = "w-full border-collapse text-[13px]";
        const thead = document.createElement("thead");
        thead.className = "bg-surface";
        const hr = document.createElement("tr");
        for (const cell of headers) {
          const th = document.createElement("th");
          th.className = "text-left font-semibold text-ink px-3 py-1.5 border-b border-hairline";
          renderInline(th, cell);
          hr.appendChild(th);
        }
        thead.appendChild(hr);
        table.appendChild(thead);
        const tbody = document.createElement("tbody");
        for (const row of rows) {
          const tr = document.createElement("tr");
          tr.className = "border-b border-hairline last:border-b-0";
          for (let c = 0; c < headers.length; c++) {
            const td = document.createElement("td");
            td.className = "px-3 py-1.5 text-soft align-top";
            renderInline(td, row[c] || "");
            tr.appendChild(td);
          }
          tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        wrap.appendChild(table);
        container.appendChild(wrap);
        continue;
      }

      // Blockquote
      if (/^>\s?/.test(line)) {
        const quoteLines = [];
        while (i < lines.length && /^>\s?/.test(lines[i])) {
          quoteLines.push(lines[i].replace(/^>\s?/, ""));
          i += 1;
        }
        const bq = document.createElement("blockquote");
        const p = document.createElement("p");
        renderInline(p, quoteLines.join("\n"));
        bq.appendChild(p);
        container.appendChild(bq);
        continue;
      }

      // Lists (unordered & ordered, with bounded nesting and indented continuation lines)
      const firstItem = matchListItem(line);
      if (firstItem) {
        const MAX_LIST_DEPTH = 6;
        const makeList = item => {
          const el = document.createElement(item.type);
          if (item.type === "ol" && item.start !== 1 && item.start >= 0 && item.start <= 999999) {
            el.start = item.start;
          }
          return el;
        };
        const root = makeList(firstItem);
        const stack = [{ indent: firstItem.indent, type: firstItem.type, el: root, lastLi: null }];
        while (i < lines.length) {
          const item = matchListItem(lines[i]);
          if (item) {
            while (stack.length > 1 && item.indent < stack[stack.length - 1].indent) {
              stack.pop();
            }
            const top = stack[stack.length - 1];
            if (item.indent > top.indent && top.lastLi && stack.length < MAX_LIST_DEPTH) {
              const nested = makeList(item);
              top.lastLi.appendChild(nested);
              stack.push({ indent: item.indent, type: item.type, el: nested, lastLi: null });
            } else if (item.type !== top.type) {
              if (stack.length === 1) break;
              stack.pop();
              const parent = stack[stack.length - 1];
              if (parent.lastLi) {
                const sibling = makeList(item);
                parent.lastLi.appendChild(sibling);
                stack.push({ indent: item.indent, type: item.type, el: sibling, lastLi: null });
              } else {
                break;
              }
            }
            const li = document.createElement("li");
            renderInline(li, item.text);
            const cur = stack[stack.length - 1];
            cur.el.appendChild(li);
            cur.lastLi = li;
            i += 1;
            continue;
          }
          const curLine = lines[i];
          if (
            curLine.trim() &&
            /^[ \t]+/.test(curLine) &&
            !isSpecialBlock(lines, i, opts)
          ) {
            const lead = curLine.match(/^[ \t]+/)[0];
            let ind = 0;
            for (let k = 0; k < lead.length; k++) ind += lead[k] === "\t" ? 2 : 1;
            if (ind > stack[0].indent) {
              while (stack.length > 1 && ind <= stack[stack.length - 1].indent) {
                stack.pop();
              }
              const target = stack[stack.length - 1];
              if (target.lastLi) {
                const lastNode = target.lastLi.lastChild;
                if (lastNode && (lastNode.tagName === "UL" || lastNode.tagName === "OL")) {
                  const cont = document.createElement("p");
                  renderInline(cont, curLine.trim());
                  target.lastLi.appendChild(cont);
                } else if (lastNode && lastNode.tagName === "P") {
                  lastNode.append(document.createTextNode("\n"));
                  renderInline(lastNode, curLine.trim());
                } else {
                  target.lastLi.append(document.createTextNode("\n"));
                  renderInline(target.lastLi, curLine.trim());
                }
                i += 1;
                continue;
              }
            }
          }
          break;
        }
        container.appendChild(root);
        continue;
      }

      // Paragraph: always consume the unmatched current line so progress is guaranteed.
      const para = [lines[i]];
      i += 1;
      while (i < lines.length && lines[i].trim() && !isSpecialBlock(lines, i, opts)) {
        para.push(lines[i]);
        i += 1;
      }
      const p = document.createElement("p");
      renderInline(p, para.join("\n"));
      container.appendChild(p);
    }
  }

  function formatRemaining(ms) {
    const sec = Math.max(0, Math.floor(ms / 1000));
    if (sec < 60) return `In ${sec}s`;
    const min = Math.floor(sec / 60);
    if (min < 60) {
      const rem = sec % 60;
      return min < 5 && rem ? `In ${min}m ${rem}s` : `In ${min} min`;
    }
    const hrs = Math.floor(min / 60);
    if (hrs >= 24) {
      const days = Math.floor(hrs / 24);
      const remHrs = hrs % 24;
      return remHrs ? `In ${days}d ${remHrs}h` : `In ${days}d`;
    }
    const remMin = min % 60;
    return remMin ? `In ${hrs}h ${remMin}m` : `In ${hrs}h`;
  }

  function sideOf(kind) {
    return kind.type === "user" ? "user" : "agent";
  }

  addEventListener("DOMContentLoaded", () => {
    const byId = id => document.getElementById(id);
    let worker = null;
    let expiryTimer = null;
    let countdownTimer = null;
    let expiryMs = null;
    let createdMs = null;
    let isStatic = false;
    let currentState = "join";
    let pinnedToBottom = true;
    let lastAgent = "";
    const rendered = new Map();
    const expandedTools = new Set();
    const markdownSourceBlocks = new Set();

    // Entries before the live window: ones that slid out of it and older
    // pages, oldest first. IDs only compare within one epoch.
    const MAX_OLDER = 4000;
    const SHOWN = ["user", "agent", "tool"];
    let older = [];
    let olderFull = false;
    let epochShown = null;
    let liveShown = [];
    let lastTranscript = null;
    let pages = false;
    let historyMore = null;
    let historyLoading = false;
    let historyFailed = false;
    const entryJson = new WeakMap();

    // The host only updates the live window: a tool outside it that has not
    // finished would show "Running" forever, so it says it is not followed.
    function unfollowed(entry) {
      const kind = entry.kind;
      if (kind.type !== "tool" || kind.status === "completed" || kind.status === "failed") {
        return entry;
      }
      return { ...entry, kind: { ...kind, status: "unfollowed" } };
    }

    function resetHistory() {
      older = [];
      olderFull = false;
      epochShown = null;
      liveShown = [];
      historyMore = null;
      historyLoading = false;
      historyFailed = false;
    }

    const scroller = byId("scroller");
    const conversationEl = byId("conversation");
    const jumpBtn = byId("jump-latest");
    const jumpDot = byId("jump-dot");
    const jumpText = byId("jump-text");
    const inspector = byId("inspector");
    const sidebarToggle = byId("sidebar-toggle");
    const themeToggle = byId("theme-toggle");

    // Theme toggle (follows OS by default, toggles cleanly between dark and light)
    function effectiveDark() {
      const explicit = document.documentElement.dataset.theme;
      if (explicit === "dark") return true;
      if (explicit === "light") return false;
      return matchMedia("(prefers-color-scheme: dark)").matches;
    }
    themeToggle.addEventListener("click", () => {
      document.documentElement.dataset.theme = effectiveDark() ? "light" : "dark";
    });

    // Inspector sidebar toggle (desktop collapse + mobile open/close)
    sidebarToggle.addEventListener("click", () => {
      if (innerWidth >= 1024) {
        const collapsed = inspector.dataset.desktopCollapsed === "true";
        inspector.dataset.desktopCollapsed = collapsed ? "false" : "true";
        sidebarToggle.setAttribute("aria-expanded", collapsed ? "true" : "false");
      } else {
        const open = inspector.dataset.open === "true";
        inspector.dataset.open = open ? "false" : "true";
        sidebarToggle.setAttribute("aria-expanded", open ? "false" : "true");
      }
    });

    // Smart auto-follow + Jump-to-latest pill
    function nearBottom() {
      return scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 72;
    }
    function scrollToBottom(smooth = false) {
      scroller.scrollTo({
        top: scroller.scrollHeight,
        behavior: smooth ? "smooth" : "instant"
      });
      pinnedToBottom = true;
      jumpBtn.hidden = true;
      jumpDot.hidden = true;
      jumpText.textContent = "Jump to latest";
    }
    scroller.addEventListener("scroll", () => {
      if (
        currentState !== "live" &&
        currentState !== "snapshot" &&
        currentState !== "ended" &&
        currentState !== "reconnecting"
      ) {
        jumpBtn.hidden = true;
        return;
      }
      const atBottom = nearBottom();
      pinnedToBottom = atBottom;
      if (atBottom) {
        jumpBtn.hidden = true;
        jumpDot.hidden = true;
        jumpText.textContent = "Jump to latest";
      } else if (rendered.size > 0) {
        jumpBtn.hidden = false;
      }
    }, { passive: true });
    jumpBtn.addEventListener("click", () => scrollToBottom(true));

    function stopWorker() {
      if (worker) {
        worker.onmessage = worker.onerror = null;
        worker.terminate();
        worker = null;
      }
    }

    function clearTimers() {
      clearTimeout(expiryTimer);
      clearInterval(countdownTimer);
      expiryTimer = null;
      countdownTimer = null;
    }

    function updateCountdown() {
      if (!expiryMs) return;
      const remaining = expiryMs - Date.now();
      if (remaining <= 0) {
        byId("expiry").textContent = "Expired";
        return;
      }
      byId("expiry").textContent = formatRemaining(remaining);
    }

    function setExpiry(ms) {
      expiryMs = ms;
      const exact = byId("expiry-exact");
      exact.textContent = new Date(ms).toLocaleString();
      exact.hidden = false;
      updateCountdown();
      clearTimers();
      expiryTimer = setTimeout(
        () => state("expired"),
        Math.min(2147483647, Math.max(0, ms - Date.now()))
      );
      countdownTimer = setInterval(updateCountdown, 1000);
    }

    function clearConversation() {
      conversationEl.replaceChildren();
      rendered.clear();
      expandedTools.clear();
      markdownSourceBlocks.clear();
      byId("working-row").hidden = true;
      byId("history-wrap").hidden = true;
      byId("msg-count").textContent = "0 messages";
      jumpBtn.hidden = true;
      resetHistory();
      lastTranscript = null;
    }

    function updateWsChrome(name) {
      const wsPing = byId("ws-ping");
      const wsDot = byId("ws-dot");
      const wsLabel = byId("ws-label");
      const streamStatus = byId("stream-status");
      if (name === "live") {
        wsPing.hidden = false;
        wsPing.className = "live-ping absolute inline-flex h-full w-full rounded-full bg-green opacity-75";
        wsDot.className = "relative inline-flex rounded-full h-2 w-2 bg-green";
        wsLabel.textContent = "Live updates";
        streamStatus.textContent = "WebSocket · Live";
      } else if (name === "snapshot") {
        wsPing.hidden = true;
        wsDot.className = "relative inline-flex rounded-full h-2 w-2 bg-accent";
        wsLabel.textContent = "Static snapshot";
        streamStatus.textContent = "Static copy · Offline capable";
      } else if (name === "reconnecting") {
        wsPing.hidden = false;
        wsPing.className = "live-ping absolute inline-flex h-full w-full rounded-full bg-yellow opacity-75";
        wsDot.className = "relative inline-flex rounded-full h-2 w-2 bg-yellow";
        wsLabel.textContent = "Reconnecting…";
        streamStatus.textContent = "WebSocket · Reconnecting";
      } else if (name === "ended") {
        wsPing.hidden = true;
        wsDot.className = "relative inline-flex rounded-full h-2 w-2 bg-muted";
        wsLabel.textContent = "Session ended";
        streamStatus.textContent = "WebSocket · Session ended";
      } else if (name === "connecting") {
        streamStatus.textContent = isStatic ? "Static copy · Loading" : "WebSocket · Connecting";
      } else if (name === "join") {
        streamStatus.textContent = isStatic ? "Static copy · Ready" : "WebSocket · Standby";
      } else {
        streamStatus.textContent = "Disconnected";
      }
    }

    function updateAgentChrome(agentName, agentState) {
      const titleEl = byId("header-title");
      const iconHost = byId("header-agent-icon");
      const statusWrap = byId("header-status");
      const statusDot = byId("header-status-dot");
      const statusText = byId("header-status-text");
      const metaAgent = byId("meta-agent");

      if (!agentName) {
        titleEl.textContent = "Shared conversation";
        iconHost.replaceChildren();
        iconHost.classList.add("hidden");
        iconHost.classList.remove("flex");
        statusWrap.hidden = true;
        metaAgent.textContent = "Available after joining";
        return;
      }

      if (agentName !== lastAgent) {
        lastAgent = agentName;
        iconHost.replaceChildren(agentIcon(agentName, "w-4 h-4"));
        iconHost.classList.remove("hidden");
        iconHost.classList.add("flex");
      }
      titleEl.textContent = `${agentName} · Shared conversation`;
      metaAgent.textContent = agentName;

      statusWrap.hidden = false;
      if (agentState === "working" || agentState === "starting") {
        statusDot.className = "w-1.5 h-1.5 rounded-full bg-blue";
        statusText.textContent = agentState === "starting" ? "Starting" : "Working";
      } else if (agentState === "exited" || agentState === "failed") {
        statusDot.className = "w-1.5 h-1.5 rounded-full bg-muted";
        statusText.textContent = "Ended";
      } else {
        statusDot.className = "w-1.5 h-1.5 rounded-full bg-green";
        statusText.textContent = "Idle";
      }
    }

    function state(name) {
      currentState = name;
      document.body.dataset.state = name;
      let [badgeLabel, titleText, detailText] = STATES[name];
      if (isStatic && name === "join") {
        badgeLabel = "Snapshot";
        titleText = "Open this snapshot?";
        detailText = "A saved, read-only copy of an agent conversation. Encrypted end-to-end; the owner's computer does not need to be online.";
      } else if (isStatic && name === "connecting") {
        badgeLabel = "Opening";
        titleText = "Opening snapshot";
        detailText = "Fetching and decrypting the saved conversation.";
      }
      byId("badge").textContent = badgeLabel;
      byId("title").textContent = titleText;
      byId("detail").textContent = detailText;
      byId("notice-icon").replaceChildren(noticeIconFor(name));
      byId("join").hidden = name !== "join";
      byId("join").textContent = isStatic ? "Open snapshot" : "Join session";
      byId("join-chips").hidden = name !== "join";
      byId("join-mode-chip").textContent = isStatic ? "Static snapshot" : "Live updates";
      if (!["join", "connecting", "live", "snapshot", "reconnecting", "ended"].includes(name)) {
        continueLink = "";
      }
      byId("continue").hidden = !continueLink;
      if (!continueLink) byId("continue-note").hidden = true;

      const hasTranscript = rendered.size > 0;
      const showTranscript =
        name === "live" ||
        name === "snapshot" ||
        ((name === "reconnecting" || name === "ended") && hasTranscript);

      byId("notice").hidden = showTranscript;
      byId("conversation-wrap").hidden = !showTranscript;
      byId("scope").hidden = !showTranscript;
      byId("readonly-footer").hidden = !showTranscript;

      byId("scope-text").textContent =
        name === "snapshot"
          ? "Static snapshot · Saved copy of this conversation · No live updates"
          : name === "reconnecting"
            ? "Reconnecting to host… Existing messages stay visible while re-establishing encryption."
            : name === "ended"
              ? "Session ended · The shared conversation has finished."
              : "Private link · Only this conversation is shared";

      byId("footer-note").textContent =
        name === "snapshot"
          ? createdMs
            ? `View-only snapshot · Captured ${new Date(createdMs).toLocaleString()}`
            : "View-only snapshot · Saved conversation"
          : name === "ended"
            ? "This shared session has ended · Read-only snapshot"
            : "View-only access · Agent stays on the owner's machine";

      byId("about-text").textContent = isStatic
        ? "A saved, read-only snapshot of an agent conversation. It stays available until it expires without needing the owner's machine online."
        : "Follow the conversation live as it happens. The agent, files, and terminals remain on the owner's machine.";

      byId("connection").textContent =
        name === "snapshot"
          ? "Encrypted snapshot"
          : name === "live"
            ? "Encrypted"
            : name === "join"
              ? isStatic
                ? "Ready to open"
                : "Waiting to join"
              : badgeLabel;

      updateWsChrome(name);

      // Immediately purge any transcript data on terminal revocation/expiry/error states.
      if (!["live", "snapshot", "reconnecting", "ended"].includes(name)) {
        clearConversation();
        lastAgent = "";
        updateAgentChrome("", "");
      }
      if (["withdrawn", "offline", "snapshot_gone", "invalid", "version"].includes(name)) {
        byId("expiry").textContent = name === "withdrawn" ? "Revoked" : "Unavailable";
        byId("expiry-exact").hidden = true;
      } else if (name === "expired") {
        byId("expiry").textContent = "Expired";
      }
      if (name !== "live") {
        byId("working-row").hidden = true;
      }
      // Keep the expiry timer active while ended or static messages remain
      // visible so link expiry still purges them immediately.
      if (!["join", "connecting", "live", "snapshot", "reconnecting", "ended"].includes(name)) {
        stopWorker();
        clearTimers();
      } else if (name === "snapshot") {
        stopWorker();
      }
    }

    function buildToolCard(entryId, kind) {
      const card = document.createElement("div");
      card.className = "rounded-xl bg-surface border border-hairline overflow-hidden my-0.5";

      const head = document.createElement("div");
      head.className = "px-3 py-2 flex items-center gap-2 text-[13px] min-w-0";

      const iconWrap = document.createElement("span");
      iconWrap.className = "w-5 h-5 rounded-md bg-elevated text-soft flex items-center justify-center shrink-0";
      iconWrap.appendChild(toolKindIcon(kind.kind));
      head.appendChild(iconWrap);

      const kindLabel = TOOL_LABELS[kind.kind] || "Tool";
      const rawTitle = kind.title || "Tool call";
      if (!rawTitle.toLowerCase().startsWith(kindLabel.toLowerCase())) {
        const label = document.createElement("span");
        label.className = "text-[11.5px] font-medium text-muted shrink-0";
        label.textContent = kindLabel;
        head.appendChild(label);
      }

      const title = document.createElement("span");
      title.className = "font-mono text-[12.5px] text-ink truncate flex-1 min-w-0";
      title.textContent = rawTitle;
      head.appendChild(title);

      const status = document.createElement("span");
      status.className = "shrink-0 inline-flex items-center gap-1 text-[11.5px] font-medium";
      if (kind.status === "completed") {
        status.classList.add("text-green");
        status.textContent = "✓";
        status.title = "Completed";
      } else if (kind.status === "failed") {
        status.classList.add("text-red");
        status.textContent = "✕";
        status.title = "Failed";
      } else if (kind.status === "in_progress") {
        status.classList.add("text-yellow");
        status.textContent = "Running";
      } else if (kind.status === "unfollowed") {
        status.classList.add("text-muted");
        status.textContent = "No longer followed";
        status.title = "Left the live view before it finished; follow the latest messages for its result";
      } else {
        status.classList.add("text-muted");
        status.textContent = "Pending";
      }
      head.appendChild(status);
      card.appendChild(head);

      const textParts = (kind.content || [])
        .filter(item => item && item.type === "text" && item.text)
        .map(item => item.text);
      const output = textParts.join("\n").trim();

      if (output) {
        const lines = output.split("\n");
        const isLong = lines.length > 4 || output.length > 320;
        const expanded = expandedTools.has(entryId);
        const body = document.createElement("div");
        body.className = isLong
          ? "border-t border-hairline bg-code px-3 py-2"
          : "border-t border-hairline bg-code px-3 py-2 flex items-start justify-between gap-2";

        const pre = document.createElement("pre");
        pre.className = "m-0 flex-1 min-w-0 text-[12px] leading-[1.5] text-soft whitespace-pre-wrap break-words overflow-x-auto thin-scroll max-h-80";
        const previewText = isLong && !expanded
          ? lines.slice(0, 4).join("\n").slice(0, 320) + "…"
          : output;
        pre.textContent = previewText;
        body.appendChild(pre);

        if (isLong) {
          const actions = document.createElement("div");
          actions.className = "mt-1.5 flex items-center justify-between gap-2";
          const toggle = document.createElement("button");
          toggle.type = "button";
          toggle.className = "text-[11.5px] font-medium text-accent-ink hover:underline cursor-pointer";
          toggle.textContent = expanded ? "Show less" : `Show full output (${lines.length} lines)`;
          toggle.addEventListener("click", () => {
            if (expandedTools.has(entryId)) {
              expandedTools.delete(entryId);
              pre.textContent = lines.slice(0, 4).join("\n").slice(0, 320) + "…";
              toggle.textContent = `Show full output (${lines.length} lines)`;
            } else {
              expandedTools.add(entryId);
              pre.textContent = output;
              toggle.textContent = "Show less";
            }
          });
          actions.appendChild(toggle);
          actions.appendChild(copyButton(() => output, "Copy", true));
          body.appendChild(actions);
        } else {
          const copyBtn = copyButton(() => output, "Copy", true);
          copyBtn.classList.add("shrink-0");
          body.appendChild(copyBtn);
        }
        card.appendChild(body);
      }

      return card;
    }

    function buildEntryElement(entry, ctx) {
      const { kind } = entry;
      const article = document.createElement("article");
      article.dataset.role = kind.type;
      article.dataset.id = String(entry.id);
      article.className = "flex min-w-0 group";

      // Left Timeline Gutter (matches crates/sheprd-gpui/src/chat/view/layout/timeline.rs)
      const gutter = document.createElement("div");
      gutter.className = "w-[22px] flex-none flex flex-col items-center select-none";

      const topLine = document.createElement("div");
      topLine.className = ctx.hasPrev ? "w-px h-2 bg-rail" : "w-px h-2";
      gutter.appendChild(topLine);

      if (ctx.speaker) {
        const avatar = document.createElement("div");
        const isUser = ctx.side === "user";
        avatar.className = isUser
          ? "w-[22px] h-[22px] rounded-full border border-strong bg-elevated text-ink flex items-center justify-center shrink-0"
          : "w-[22px] h-[22px] rounded-full border border-strong bg-surface text-ink flex items-center justify-center shrink-0";
        avatar.appendChild(isUser ? userIcon("w-3 h-3") : agentIcon(ctx.agent, "w-3 h-3"));
        gutter.appendChild(avatar);
      } else {
        const dotWrap = document.createElement("div");
        dotWrap.className = "h-[23px] flex items-center justify-center shrink-0";
        const dot = document.createElement("span");
        dot.className = "tl-dot";
        if (kind.type === "tool") dot.dataset.status = kind.status || "pending";
        dotWrap.appendChild(dot);
        gutter.appendChild(dotWrap);
      }

      const bottomLine = document.createElement("div");
      bottomLine.className = ctx.hasNext ? "w-px flex-1 min-h-3 bg-rail" : "w-px flex-1 min-h-3";
      gutter.appendChild(bottomLine);
      article.appendChild(gutter);

      // Right Content Column
      const body = document.createElement("div");
      body.className = "flex-1 min-w-0 pl-2.5 pt-2 pb-2 flex flex-col gap-1";

      if (ctx.speaker) {
        const labelRow = document.createElement("div");
        labelRow.className = "flex items-center gap-2 leading-[22px]";
        const h2 = document.createElement("h2");
        h2.className = "text-[13.5px] font-semibold text-ink m-0";
        h2.textContent = ctx.side === "user" ? "Owner" : ctx.agent || "Agent";
        labelRow.appendChild(h2);
        body.appendChild(labelRow);
      }

      if (kind.type === "tool") {
        body.appendChild(buildToolCard(entry.id, kind));
      } else {
        const prose = document.createElement("div");
        prose.className = "prose-entry text-[14.5px] leading-[1.6] text-ink";
        renderMarkdown(prose, kind.text || "", {
          epoch: ctx.epoch,
          entryId: entry.id,
          blockCounter: { count: 0 },
          markdownSourceBlocks,
          depth: 0,
          // Only an agent's reply plays directives; a person's message
          // shows them as written, though its size spans still apply.
          directives: kind.type === "agent"
        });
        body.appendChild(prose);

        if (kind.type === "agent" && (kind.text || "").trim()) {
          const foot = document.createElement("div");
          foot.className = "flex items-center gap-2 -ml-1.5 opacity-70 hover:opacity-100 transition-opacity";
          foot.appendChild(copyButton(() => kind.text || "", "Copy", true));
          body.appendChild(foot);
        }
      }

      article.appendChild(body);
      return article;
    }

    function updateHistory(truncated, count) {
      const wrap = byId("history-wrap");
      const label = byId("history");
      const more = byId("history-more");
      if (currentState === "snapshot") {
        const text = !count
          ? "No shared messages in this snapshot"
          : truncated
            ? "Showing the newest shared messages that fit this snapshot"
            : "";
        wrap.hidden = text === "";
        label.hidden = text === "";
        label.textContent = text;
        more.hidden = true;
        return;
      }
      const canPage =
        pages && !olderFull && historyMore !== false && (truncated || older.length > 0);
      let text = "";
      if (!count) text = "Waiting for shared messages…";
      else if (canPage) text = null;
      else if (olderFull) text = "Showing as many earlier messages as this page keeps";
      else if (pages && historyMore === false) text = "No earlier shared messages";
      else if (truncated) text = "Showing recent shared messages";
      wrap.hidden = text === "";
      label.hidden = text === null;
      label.textContent = text || "";
      more.hidden = text !== null;
      more.disabled = historyLoading;
      more.textContent = historyLoading
        ? "Loading earlier messages…"
        : historyFailed
          ? "Couldn't load earlier messages · Try again"
          : "Load earlier messages";
    }

    byId("history-more").addEventListener("click", () => {
      if (!worker || historyLoading) return;
      historyLoading = true;
      historyFailed = false;
      updateHistory(lastTranscript?.truncated, rendered.size);
      worker.postMessage("older");
    });

    function receivePage(page, epoch) {
      historyLoading = false;
      if (!page) {
        historyFailed = true;
      } else if (!epoch || epoch === epochShown) {
        historyFailed = false;
        historyMore = page.more === true;
        const first = older[0] || liveShown[0];
        const added = (page.entries || [])
          .filter(
            entry => entry && entry.kind && SHOWN.includes(entry.kind.type) && (!first || entry.id < first.id)
          )
          .map(unfollowed);
        if (added.length) {
          older = added.concat(older);
          if (older.length >= MAX_OLDER) olderFull = true;
        }
        if (added.length && lastTranscript) {
          render(lastTranscript, epochShown, true);
          return;
        }
      }
      updateHistory(lastTranscript?.truncated, rendered.size);
    }

    function render(transcript, epoch, prepended = false) {
      lastTranscript = transcript;
      const wasAtBottom = pinnedToBottom;
      const prevCount = rendered.size;
      // Keep the reader's place when earlier messages are added above.
      const fromBottom = scroller.scrollHeight - scroller.scrollTop;
      const agentName = transcript.agent || "Agent";
      const agentState = transcript.status?.state || "idle";
      const isWorking =
        currentState === "live" && (agentState === "working" || agentState === "starting");

      updateAgentChrome(agentName, agentState);

      const live = (transcript.entries || []).filter(
        entry => entry && entry.kind && SHOWN.includes(entry.kind.type)
      );
      if (epoch !== epochShown) {
        // A new connection or reset numbers entries afresh.
        resetHistory();
        markdownSourceBlocks.clear();
        epochShown = epoch;
      }
      // Entries that slide out of the live window stay shown above it.
      const firstLive = live.length ? live[0].id : Infinity;
      older = older
        .concat(liveShown.filter(entry => entry.id < firstLive).map(unfollowed))
        .filter(entry => entry.id < firstLive);
      if (older.length > MAX_OLDER) {
        older = older.slice(older.length - MAX_OLDER);
        olderFull = true;
      }
      liveShown = live;
      const visible = older.concat(live);
      updateHistory(transcript.truncated, visible.length);

      byId("msg-count").textContent =
        visible.length === 1 ? "1 message" : `${visible.length} messages`;

      // Reconcile DOM incrementally by entry.id so live WS updates never flicker or wipe selection.
      const keepIds = new Set(visible.map(entry => entry.id));
      for (const [id, item] of rendered.entries()) {
        if (!keepIds.has(id)) {
          item.el.remove();
          rendered.delete(id);
          if (markdownSourceBlocks.size) {
            const prefix = `${epochShown ?? ""}:${id}:`;
            for (const key of markdownSourceBlocks) {
              if (key.startsWith(prefix)) markdownSourceBlocks.delete(key);
            }
          }
        }
      }

      let prevSide = null;
      let mutated = false;
      for (let idx = 0; idx < visible.length; idx++) {
        const entry = visible[idx];
        const thisSide = sideOf(entry.kind);
        const speaker = prevSide !== thisSide;
        const hasPrev = idx > 0;
        const hasNext = idx < visible.length - 1 || isWorking;
        prevSide = thisSide;

        let json = entryJson.get(entry);
        if (json === undefined) {
          json = JSON.stringify(entry);
          entryJson.set(entry, json);
        }
        const signature = JSON.stringify({
          epoch: epochShown,
          entry: json,
          agent: agentName,
          speaker,
          hasPrev,
          hasNext
        });

        const existing = rendered.get(entry.id);
        if (existing && existing.signature === signature) {
          const desired = conversationEl.children[idx];
          if (desired !== existing.el) {
            conversationEl.insertBefore(existing.el, desired || null);
          }
          continue;
        }

        mutated = true;
        const nextEl = buildEntryElement(entry, {
          epoch: epochShown,
          agent: agentName,
          side: thisSide,
          speaker,
          hasPrev,
          hasNext
        });
        if (existing) {
          existing.el.replaceWith(nextEl);
        } else {
          const refNode = conversationEl.children[idx] || null;
          conversationEl.insertBefore(nextEl, refNode);
        }
        rendered.set(entry.id, { signature, el: nextEl });
      }

      const workingRow = byId("working-row");
      if (isWorking) {
        byId("working-label").textContent =
          agentState === "starting" ? `${agentName} is starting` : `${agentName} is working`;
        workingRow.hidden = false;
      } else {
        workingRow.hidden = true;
      }

      if (mutated && prepended) {
        if (prevCount === 0) scrollToBottom(false);
        else scroller.scrollTop = scroller.scrollHeight - fromBottom;
      } else if (mutated) {
        if (wasAtBottom || prevCount === 0) {
          scrollToBottom(false);
        } else {
          jumpBtn.hidden = false;
          jumpDot.hidden = false;
          jumpText.textContent = "New messages";
        }
      }
    }

    function join() {
      state("connecting");
      worker = new Worker("worker.js", { type: "module" });
      worker.onerror = () => state("invalid");
      worker.onmessage = ({ data }) => {
        if (data.created) createdMs = data.created;
        if (data.staticSnapshot) isStatic = true;
        if (data.expiry) setExpiry(data.expiry);
        if (data.pages !== undefined) {
          pages = data.pages === true;
          historyLoading = false;
          if (lastTranscript) updateHistory(lastTranscript.truncated, rendered.size);
        }
        if (data.page !== undefined) receivePage(data.page, data.epoch);
        if (data.transcript) {
          if (data.state === "snapshot") {
            state("snapshot");
            render(data.transcript, data.epoch);
            scroller.scrollTop = 0;
            return;
          }
          if (data.state === "live" && currentState !== "live") {
            state("live");
          }
          render(data.transcript, data.epoch);
          if (data.state === "ended") {
            state("ended");
          }
          worker.postMessage("rendered");
        } else if (data.state) {
          state(data.state);
        }
        if (data.heartbeat && currentState === "live") {
          byId("stream-status").textContent = "WebSocket · Live";
        }
      };
      worker.postMessage({ landing, fragment });
      fragment = "";
    }
    byId("join").onclick = join;

    // Opens Sheprd with this link. A browser without Sheprd stays on the
    // page, so after a moment it says where to get it; leaving the page
    // (Sheprd or the browser's prompt taking focus) cancels that.
    let continueTimer = null;
    function continueInSheprd() {
      if (!continueLink) return;
      byId("continue-note").hidden = true;
      clearTimeout(continueTimer);
      const left = () => clearTimeout(continueTimer);
      addEventListener("blur", left, { once: true });
      continueTimer = setTimeout(() => {
        removeEventListener("blur", left);
        if (continueLink && document.visibilityState === "visible" && document.hasFocus()) {
          byId("continue-note").hidden = false;
        }
      }, 1500);
      location.href = `sheprd://share?link=${encodeURIComponent(continueLink)}`;
    }
    byId("continue").onclick = continueInSheprd;
    byId("continue-note-close").onclick = () => {
      byId("continue-note").hidden = true;
    };

    function invitation() {
      stopWorker();
      clearTimers();
      expiryMs = null;
      createdMs = null;
      isStatic = looksStatic(fragment);
      continueLink = fragment && fragment.length + landing.length < 8192 ? `${landing}#${fragment}` : "";
      byId("expiry").textContent = isStatic ? "Available after opening" : "Available after joining";
      byId("expiry-exact").hidden = true;
      // Opening the link is the guest's choice to watch, so it joins at
      // once rather than asking again.
      if (fragment && fragment.length + landing.length < 8192) join();
      else state("invalid");
    }

    invitation();
    addEventListener("hashchange", () => {
      fragment = location.hash.slice(1);
      history.replaceState(null, "", location.pathname);
      invitation();
    });
    document.body.hidden = false;
    addEventListener("pagehide", () => {
      fragment = "";
      state("invalid");
    });
  });
})();
