// Renders `@sheprd/ui` component trees (`design/components/kit.luau`) as safe,
// theme-aware HTML inside the share viewer.
//
// Security invariant: everything here comes from an untrusted agent's Luau
// component, so it creates DOM nodes with `textContent` and static SVG paths
// only—never `innerHTML`, `<a>`, or `<img>`. Links copy their URL on click
// instead of navigating, matching `rich.js`.
(() => {
  const SVG_NS = "http://www.w3.org/2000/svg";
  const MAX_CHART_LABELS = 8;
  // Matches `design/components/kit.luau` (`input.value` limit).
  const MAX_INPUT_BYTES = 2048;
  const NESTED_INTERACTIVE_SELECTOR =
    "button, input, select, textarea, [role='button'], [role='tab'], [role='switch'], [role='checkbox']";

  const ICONS = {
    "arrow-left": "M12.5 8h-9M7 4.5 3.5 8 7 11.5",
    "arrow-right": "M3.5 8h9M9 4.5 12.5 8 9 11.5",
    "arrow-up": "M8 12.5v-9M4.5 7 8 3.5 11.5 7",
    automations: "M9 2 4.5 9H8l-1 5 4.5-7H8l1-5Z",
    bell: "M5 6.5a3 3 0 0 1 6 0c0 2.5 1 3.7 1.5 4.2H3.5C4 10.2 5 9 5 6.5ZM6.5 12.5a1.5 1.5 0 0 0 3 0",
    brain: "M6.5 3.5a2.5 2.5 0 0 0-2.5 2.5c0 .7.3 1.4.8 1.8a2.2 2.2 0 0 0 .2 4c.4.8 1.2 1.2 2 1.2V3.5h-.5Zm3 0a2.5 2.5 0 0 1 2.5 2.5c0 .7-.3 1.4-.8 1.8a2.2 2.2 0 0 1-.2 4c-.4.8-1.2 1.2-2 1.2V3.5h.5Z",
    chart: "M3 13h10M4.5 13V8.5M8 13V4.5M11.5 13V6.5",
    chat: "M3 4.5A1.5 1.5 0 0 1 4.5 3h7A1.5 1.5 0 0 1 13 4.5v5A1.5 1.5 0 0 1 11.5 11H7l-3 2.5V11h-.5A1.5 1.5 0 0 1 2 9.5v-5Z",
    check: "M3.5 8.5 6.5 11.5 12.5 4.5",
    "chevron-down": "M4.5 6.5 8 10l3.5-3.5",
    "chevron-left": "M9.5 4.5 6 8l3.5 3.5",
    "chevron-right": "M6.5 4.5 10 8l-3.5 3.5",
    "chevron-up": "M4.5 9.5 8 6l3.5 3.5",
    close: "M4 4l8 8M12 4l-8 8",
    code: "M5.5 5 2.5 8l3 3M10.5 5l3 3-3 3M9 3.5l-2 9",
    computer: "M2.5 3.5h11v7.5h-11V3.5ZM6 13h4M8 11v2",
    copy: "M5.5 5.5h7v7h-7v-7ZM3.5 10.5v-7h7",
    cpu: "M5 5h6v6H5V5ZM6.5 2.5V5M9.5 2.5V5M6.5 11v2.5M9.5 11v2.5M2.5 6.5H5M2.5 9.5H5M11 6.5h2.5M11 9.5h2.5",
    download: "M8 3v7M5 7.5 8 10.5l3-3M3.5 12.5h9",
    error: "M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11ZM8 5.2v3.3M8 10.8h.01",
    external: "M6.5 3.5H3.5v9h9v-3M9 3.5h3.5V7M12.5 3.5 7 9",
    file: "M4 2.5h5.5L12.5 5.5v8H4v-11ZM9.5 2.5v3h3",
    "git-branch": "M5 3.5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3ZM5 10a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3ZM11 4.5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3ZM5 6.5V10M11 7.5c0 2-1.5 2.5-6 2.5",
    globe: "M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11ZM2.8 8h10.4M8 2.5c1.7 1.5 2.5 3.4 2.5 5.5S9.7 12 8 13.5C6.3 12 5.5 10.1 5.5 8S6.3 4 8 2.5Z",
    issue: "M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11ZM8 8h.01",
    link: "M6.5 9.5 9.5 6.5M5.5 7.5l-1.5 1.5a2.1 2.1 0 1 0 3 3l1.5-1.5M10.5 8.5l1.5-1.5a2.1 2.1 0 0 0-3-3L7.5 5.5",
    lock: "M4 7.5h8v5.5H4V7.5ZM5.5 7.5V5.5a2.5 2.5 0 0 1 5 0v2",
    more: "M4 8h.01M8 8h.01M12 8h.01",
    note: "M3.5 3h9v7.5L10 13H3.5V3ZM10 10.5V13",
    pass: "M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11ZM5.5 8.2 7.2 10 10.7 6.3",
    pause: "M5.5 4v8M10.5 4v8",
    pencil: "M10.5 3 13 5.5 6 12.5H3.5V10l7-7Z",
    phone: "M5 2.5h6v11H5v-11ZM7.5 11.5h1",
    play: "M5 3.5 12.5 8 5 12.5v-9Z",
    plus: "M8 3.5v9M3.5 8h9",
    "pull-request": "M5 3.5a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3ZM5 10a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3ZM11 10a1.5 1.5 0 1 0 0 3 1.5 1.5 0 0 0 0-3ZM5 6.5V10M8.5 5H11v5M9.5 3.8 8.3 5l1.2 1.2",
    pulse: "M2 8h2.5l1.5-3.5 2.5 7L10.5 6 12 8h2",
    refresh: "M12.5 8a4.5 4.5 0 1 1-1.3-3.2M12.5 3.5v2.3h-2.3",
    search: "M7.2 2.8a4.4 4.4 0 1 0 0 8.8 4.4 4.4 0 0 0 0-8.8ZM10.5 10.5 13.5 13.5",
    sessions: "M3 5.5 8 3l5 2.5L8 8 3 5.5ZM3 8.5 8 11l5-2.5M3 11.2 8 13.5l5-2.3",
    settings: "M8 5.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5ZM8 2.5v1.3M8 12.2v1.3M2.5 8h1.3M12.2 8h1.3M4.1 4.1l.9.9M11 11l.9.9M11.9 4.1l-.9.9M5 11l-.9.9",
    shield: "M8 2.5 3.5 4.3v3.5c0 2.9 1.9 5 4.5 5.7 2.6-.7 4.5-2.8 4.5-5.7V4.3L8 2.5Z",
    sparkles: "M8 2.5 9.2 6.3 13 7.5 9.2 8.7 8 12.5 6.8 8.7 3 7.5 6.8 6.3 8 2.5Z",
    star: "M8 2.5 9.6 6l3.9.4-2.9 2.5.9 3.8L8 10.7 4.5 12.7l.9-3.8-2.9-2.5 3.9-.4L8 2.5Z",
    stop: "M4.5 4.5h7v7h-7v-7Z",
    terminal: "M2.5 3.5h11v9h-11v-9ZM5 6.5 7 8 5 9.5M8 9.5h3",
    trash: "M3.5 4.5h9M6 4.5V3h4v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5",
    user: "M8 3.2a2.4 2.4 0 1 0 0 4.8 2.4 2.4 0 0 0 0-4.8ZM3.5 13a4.5 4.5 0 0 1 9 0"
  };

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function svgIcon(name, className) {
    const d = ICONS[name];
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.5");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    if (className) svg.setAttribute("class", className);
    if (d) {
      const path = document.createElementNS(SVG_NS, "path");
      path.setAttribute("d", d);
      svg.appendChild(path);
    } else {
      const circle = document.createElementNS(SVG_NS, "circle");
      circle.setAttribute("cx", "8");
      circle.setAttribute("cy", "8");
      circle.setAttribute("r", "2.2");
      svg.appendChild(circle);
    }
    return svg;
  }

  function formatNumber(n) {
    if (!Number.isFinite(n)) return "0";
    if (Math.abs(n - Math.round(n)) < 1e-9) return String(Math.round(n));
    return String(Math.round(n * 100) / 100);
  }

  function formatChartValue(chart, point) {
    const base = formatNumber(point.value);
    return chart.unit ? `${base} ${chart.unit}` : base;
  }

  function hostOf(url) {
    try {
      return new URL(url).host || "";
    } catch {
      return "";
    }
  }

  function copyUrl(url, button, feedbackEl) {
    if (!navigator.clipboard?.writeText) return;
    navigator.clipboard.writeText(url).then(() => {
      button.dataset.copied = "true";
      const prev = feedbackEl ? feedbackEl.textContent : null;
      if (feedbackEl) feedbackEl.textContent = "Copied";
      setTimeout(() => {
        delete button.dataset.copied;
        if (feedbackEl && prev !== null) feedbackEl.textContent = prev;
      }, 1500);
    }).catch(() => {});
  }

  function toneAttr(tone) {
    switch (tone) {
      case "muted":
      case "accent":
      case "success":
      case "warning":
      case "danger":
      case "attention":
        return tone;
      default:
        return "normal";
    }
  }

  function tiledItself(node) {
    if (!node || typeof node !== "object") return false;
    if (node.type === "metric") return true;
    if (node.type === "row" && Array.isArray(node.children) && node.children.length > 0) {
      return node.children.every(child => child && child.type === "metric");
    }
    return false;
  }

  function growsInFooter(node) {
    return Boolean(node && typeof node === "object" && (node.type === "input" || node.type === "spacer"));
  }

  function makeLabelled(label, control) {
    if (!label) return control;
    const wrap = el("div", "luau-field");
    wrap.appendChild(el("span", "luau-field-label", label));
    wrap.appendChild(control);
    return wrap;
  }

  function truncateUtf8Bytes(text, maxBytes) {
    const str = String(text ?? "");
    let bytes = 0;
    let end = 0;
    for (const ch of str) {
      const cp = ch.codePointAt(0);
      const size = cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
      if (bytes + size > maxBytes) return str.slice(0, end);
      bytes += size;
      end += ch.length;
    }
    return str;
  }

  function isNestedInteractive(event, container) {
    const target = event?.target;
    if (!target || target === container) return false;
    const interactive = target.closest?.(NESTED_INTERACTIVE_SELECTOR);
    return Boolean(interactive && interactive !== container && container.contains(interactive));
  }

  function attachClickable(nodeEl, spec, ctx) {
    if (spec.disabled) {
      nodeEl.setAttribute("aria-disabled", "true");
      return;
    }
    if (spec.msg !== undefined) {
      nodeEl.classList.add("luau-clickable");
      nodeEl.setAttribute("role", "button");
      nodeEl.tabIndex = 0;
      if (spec.label) nodeEl.setAttribute("aria-label", spec.label);
      if (spec.expanded !== undefined) nodeEl.setAttribute("aria-expanded", String(Boolean(spec.expanded)));
      const trigger = event => {
        if (isNestedInteractive(event, nodeEl)) return;
        event.stopPropagation();
        ctx.send(spec.msg);
      };
      nodeEl.addEventListener("click", trigger);
      nodeEl.addEventListener("keydown", event => {
        if (event.key !== "Enter" && event.key !== " ") return;
        if (isNestedInteractive(event, nodeEl)) return;
        event.preventDefault();
        trigger(event);
      });
    } else if (spec.url) {
      nodeEl.classList.add("luau-clickable");
      nodeEl.setAttribute("role", "button");
      nodeEl.tabIndex = 0;
      nodeEl.title = `${spec.url}\nShared pages don't open links. Click to copy it.`;
      nodeEl.addEventListener("click", event => {
        if (isNestedInteractive(event, nodeEl)) return;
        event.stopPropagation();
        copyUrl(spec.url, nodeEl, null);
      });
    }
  }

  function renderNode(spec, ctx) {
    if (!spec || typeof spec !== "object") return null;
    switch (spec.type) {
      case "card":
        return renderCard(spec, ctx);
      case "row":
        return renderContainer(spec, "row", ctx);
      case "column":
        return renderContainer(spec, "column", ctx);
      case "list":
        return renderList(spec, ctx);
      case "spacer":
        return el("div", "luau-spacer");
      case "divider":
        return el("hr", "luau-divider");
      case "text":
        return renderText(spec);
      case "icon":
        return renderIcon(spec);
      case "badge":
        return renderBadge(spec);
      case "metric":
        return renderMetric(spec);
      case "table":
        return renderTable(spec, ctx);
      case "chart":
        return renderChart(spec);
      case "diagram":
        return renderCodeBox(spec.source || "", spec.language || "mermaid", true);
      case "code":
        return renderCodeBox(spec.text || "", spec.language || "code", false);
      case "progress":
        return renderProgress(spec);
      case "meter":
        return renderMeter(spec);
      case "button":
        return renderButton(spec, ctx);
      case "toggle":
        return renderToggle(spec, ctx);
      case "link":
        return renderLink(spec);
      case "tooltip":
        return renderTooltip(spec, ctx);
      case "input":
        return renderInput(spec, ctx);
      case "select":
        return renderSelect(spec, ctx);
      case "tabs":
        return renderTabs(spec, ctx);
      case "slider":
        return renderSlider(spec, ctx);
      default:
        return null;
    }
  }

  function renderCard(spec, ctx) {
    const look = spec.look || "card";
    const childCtx = { ...ctx, look };
    const card = el("section", "luau-card");
    card.dataset.look = look;

    if (spec.title || spec.icon) {
      const head = el("header", "luau-card-head");
      if (spec.icon) {
        const iconWrap = el("span", "luau-card-icon");
        iconWrap.appendChild(svgIcon(spec.icon, "luau-svg"));
        head.appendChild(iconWrap);
      }
      if (spec.title) {
        head.appendChild(el("h3", "luau-card-title", spec.title));
      }
      card.appendChild(head);
    }

    const body = el("div", "luau-card-body");
    const items = Array.isArray(spec.children) ? spec.children : [];
    for (let i = 0; i < items.length; i++) {
      const childSpec = items[i];
      const drawn = renderNode(childSpec, childCtx);
      if (!drawn) continue;
      const slot = el("div", "luau-card-item");
      if (childSpec && childSpec.type === "table") slot.dataset.kind = "table";
      else if (look === "tiles" && tiledItself(childSpec)) slot.dataset.tiled = "self";
      else if (look === "tiles") slot.dataset.tiled = "wrap";
      slot.appendChild(drawn);
      body.appendChild(slot);
    }
    card.appendChild(body);

    const footerItems = Array.isArray(spec.footer) ? spec.footer : [];
    if (footerItems.length) {
      const foot = el("footer", "luau-card-footer");
      const hasGrow = footerItems.some(growsInFooter);
      if (!hasGrow) foot.dataset.align = "end";
      for (let i = 0; i < footerItems.length; i++) {
        const childSpec = footerItems[i];
        const drawn = renderNode(childSpec, childCtx);
        if (!drawn) continue;
        const wrap = el("div", growsInFooter(childSpec) ? "luau-footer-grow" : "luau-footer-item");
        wrap.appendChild(drawn);
        foot.appendChild(wrap);
      }
      card.appendChild(foot);
    }

    return card;
  }

  function renderContainer(spec, axis, ctx) {
    const box = el("div", axis === "row" ? "luau-row" : "luau-column");
    box.dataset.gap = spec.gap || "normal";
    box.dataset.align = spec.align || "stretch";
    const items = Array.isArray(spec.children) ? spec.children : [];
    for (let i = 0; i < items.length; i++) {
      const drawn = renderNode(items[i], ctx);
      if (drawn) box.appendChild(drawn);
    }
    attachClickable(box, spec, ctx);
    return box;
  }

  function renderList(spec, ctx) {
    const ul = el("ul", "luau-list");
    const items = Array.isArray(spec.children) ? spec.children : [];
    for (let i = 0; i < items.length; i++) {
      const drawn = renderNode(items[i], ctx);
      if (!drawn) continue;
      const li = el("li", "luau-list-item");
      li.appendChild(drawn);
      ul.appendChild(li);
    }
    return ul;
  }

  function renderText(spec) {
    const span = el("span", "luau-text", spec.text ?? "");
    span.dataset.tone = toneAttr(spec.tone);
    span.dataset.size = spec.size || "normal";
    if (spec.weight === "bold") span.dataset.weight = "bold";
    if (spec.truncate) span.dataset.truncate = "true";
    if (spec.strike) span.dataset.strike = "true";
    return span;
  }

  function renderIcon(spec) {
    const wrap = el("span", "luau-icon");
    wrap.dataset.tone = toneAttr(spec.tone);
    wrap.appendChild(svgIcon(spec.name || "", "luau-svg"));
    return wrap;
  }

  function renderBadge(spec) {
    const badge = el("span", "luau-badge", spec.text ?? "");
    badge.dataset.tone = toneAttr(spec.tone);
    return badge;
  }

  function renderMetric(spec) {
    const wrap = el("div", "luau-metric");
    const value = el("span", "luau-metric-value", spec.value ?? "");
    value.dataset.tone = toneAttr(spec.tone);
    wrap.appendChild(value);
    wrap.appendChild(el("span", "luau-metric-label", spec.label ?? ""));
    return wrap;
  }

  function renderCheckbox(selected) {
    const box = el("span", "luau-check");
    box.setAttribute("aria-hidden", "true");
    if (selected === true) {
      box.dataset.checked = "true";
      box.appendChild(svgIcon("check", "luau-check-svg"));
    } else if (selected === false) {
      box.dataset.checked = "false";
    } else {
      box.dataset.checked = "none";
    }
    return box;
  }

  function renderTable(spec, ctx) {
    const columns = Array.isArray(spec.columns) ? spec.columns : [];
    const rows = Array.isArray(spec.rows) ? spec.rows : [];
    const hasChecks = rows.some(row => row && typeof row.selected === "boolean");
    const hasTitles = columns.some(col => col && col.title);
    const totalWeight = columns.reduce((sum, col) => sum + (Number(col?.width) || 1), 0) || 1;

    const scroller = el("div", "luau-table-wrap thin-scroll");
    const table = el("table", "luau-table");

    const colgroup = document.createElement("colgroup");
    if (hasChecks) {
      const checkCol = document.createElement("col");
      checkCol.className = "luau-col-check";
      colgroup.appendChild(checkCol);
    }
    for (let c = 0; c < columns.length; c++) {
      const col = document.createElement("col");
      const share = ((Number(columns[c]?.width) || 1) / totalWeight) * 100;
      col.style.width = `${share.toFixed(2)}%`;
      colgroup.appendChild(col);
    }
    table.appendChild(colgroup);

    if (hasTitles) {
      const thead = document.createElement("thead");
      const tr = document.createElement("tr");
      if (hasChecks) {
        const th = el("th", "luau-th luau-th-check");
        th.setAttribute("aria-label", "Select");
        tr.appendChild(th);
      }
      for (let c = 0; c < columns.length; c++) {
        const colSpec = columns[c] || {};
        const th = el("th", "luau-th", colSpec.title || "");
        th.dataset.align = colSpec.align || "start";
        tr.appendChild(th);
      }
      thead.appendChild(tr);
      table.appendChild(thead);
    }

    const tbody = document.createElement("tbody");
    for (let r = 0; r < rows.length; r++) {
      const rowSpec = rows[r];
      if (!rowSpec) continue;
      const tr = el("tr", "luau-tr");
      if (rowSpec.selected === true) tr.dataset.selected = "true";
      if (rowSpec.msg !== undefined) {
        tr.classList.add("luau-tr-clickable");
        tr.tabIndex = 0;
        if (typeof rowSpec.selected === "boolean") {
          tr.setAttribute("role", "checkbox");
          tr.setAttribute("aria-checked", String(rowSpec.selected));
        }
        const activate = event => {
          if (isNestedInteractive(event, tr)) return;
          event.stopPropagation();
          ctx.send(rowSpec.msg);
        };
        tr.addEventListener("click", activate);
        tr.addEventListener("keydown", event => {
          if (event.key !== "Enter" && event.key !== " ") return;
          if (isNestedInteractive(event, tr)) return;
          event.preventDefault();
          activate(event);
        });
      }
      if (hasChecks) {
        const td = el("td", "luau-td luau-td-check");
        td.appendChild(renderCheckbox(rowSpec.selected));
        tr.appendChild(td);
      }
      const cells = Array.isArray(rowSpec.cells) ? rowSpec.cells : [];
      for (let c = 0; c < columns.length; c++) {
        const td = el("td", "luau-td");
        td.dataset.align = columns[c]?.align || "start";
        const cellInner = el("div", "luau-td-inner");
        cellInner.dataset.align = columns[c]?.align || "start";
        const drawn = renderNode(cells[c], ctx);
        if (drawn) cellInner.appendChild(drawn);
        td.appendChild(cellInner);
        tr.appendChild(td);
      }
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    scroller.appendChild(table);
    return scroller;
  }

  function renderChartNames(points, showAll) {
    const names = el("div", "luau-chart-names");
    if (showAll) {
      for (let i = 0; i < points.length; i++) {
        names.appendChild(el("span", "luau-chart-name", points[i].label || ""));
      }
    } else if (points.length) {
      names.dataset.sparse = "true";
      names.appendChild(el("span", "luau-chart-name", points[0].label || ""));
      if (points.length > 1) {
        names.appendChild(el("span", "luau-chart-name", points[points.length - 1].label || ""));
      }
    }
    return names;
  }

  function renderChart(spec) {
    const points = Array.isArray(spec.points) ? spec.points : [];
    const peak = Math.max(0, ...points.map(p => Number(p?.value) || 0)) || 1;
    const baseTone = toneAttr(spec.tone || "accent");
    const kind = spec.kind || "bar";

    const wrap = el("div", "luau-chart");
    wrap.dataset.kind = kind;
    if (spec.label) {
      wrap.appendChild(el("div", "luau-chart-label", spec.label));
    }

    if (kind === "bar") {
      const list = el("div", "luau-bars");
      for (let i = 0; i < points.length; i++) {
        const pt = points[i];
        const row = el("div", "luau-bar-row");
        row.appendChild(el("span", "luau-bar-name", pt.label || ""));
        const track = el("div", "luau-bar-track");
        const fill = el("div", "luau-bar-fill");
        fill.dataset.tone = toneAttr(pt.tone || baseTone);
        fill.style.width = `${Math.max(0, Math.min(100, ((Number(pt.value) || 0) / peak) * 100)).toFixed(2)}%`;
        track.appendChild(fill);
        row.appendChild(track);
        row.appendChild(el("span", "luau-bar-value", formatChartValue(spec, pt)));
        list.appendChild(row);
      }
      wrap.appendChild(list);
      return wrap;
    }

    const few = points.length <= MAX_CHART_LABELS;
    if (kind === "column") {
      const cols = el("div", "luau-columns");
      if (!few) cols.dataset.dense = "true";
      for (let i = 0; i < points.length; i++) {
        const pt = points[i];
        const col = el("div", "luau-col-item");
        if (few) {
          col.appendChild(el("span", "luau-col-value", formatChartValue(spec, pt)));
        }
        const bar = el("div", "luau-col-bar");
        bar.dataset.tone = toneAttr(pt.tone || baseTone);
        const pct = Math.max(0, Math.min(82, ((Number(pt.value) || 0) / peak) * 82));
        bar.style.height = `${pct.toFixed(2)}%`;
        bar.title = `${pt.label}: ${formatChartValue(spec, pt)}`;
        col.appendChild(bar);
        cols.appendChild(col);
      }
      wrap.appendChild(cols);
      wrap.appendChild(renderChartNames(points, few));
      return wrap;
    }

    // Line chart using inline SVG.
    if (points.length) {
      let highest = points[0];
      for (let i = 1; i < points.length; i++) {
        if ((Number(points[i].value) || 0) > (Number(highest.value) || 0)) highest = points[i];
      }
      wrap.appendChild(el("div", "luau-line-peak", formatChartValue(spec, highest)));
    }
    const width = 320;
    const height = 110;
    const padY = 8;
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", "luau-line-svg");
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
    svg.setAttribute("preserveAspectRatio", "none");
    svg.dataset.tone = baseTone;

    const slot = width / Math.max(points.length, 1);
    const coords = points.map((pt, idx) => {
      const share = Math.max(0, Math.min(1, (Number(pt.value) || 0) / peak));
      return [slot * (idx + 0.5), height - padY - (height - padY * 2) * share, share];
    });
    if (coords.length >= 2) {
      const polyline = document.createElementNS(SVG_NS, "polyline");
      polyline.setAttribute("fill", "none");
      polyline.setAttribute("stroke", "currentColor");
      polyline.setAttribute("stroke-width", "2");
      polyline.setAttribute("vector-effect", "non-scaling-stroke");
      polyline.setAttribute("stroke-linecap", "round");
      polyline.setAttribute("stroke-linejoin", "round");
      polyline.setAttribute(
        "points",
        coords.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" ")
      );
      svg.appendChild(polyline);
    }
    const plotWrap = el("div", "luau-line-wrap");
    plotWrap.appendChild(svg);
    for (let i = 0; i < coords.length; i++) {
      const dot = el("span", "luau-line-dot");
      dot.dataset.tone = toneAttr(points[i]?.tone || baseTone);
      dot.style.left = `${(((i + 0.5) / Math.max(points.length, 1)) * 100).toFixed(2)}%`;
      dot.style.top = `${((coords[i][1] / height) * 100).toFixed(2)}%`;
      dot.title = `${points[i].label}: ${formatChartValue(spec, points[i])}`;
      plotWrap.appendChild(dot);
    }
    wrap.appendChild(plotWrap);
    wrap.appendChild(renderChartNames(points, few));
    return wrap;
  }

  function renderCodeBox(text, language, isDiagram) {
    const box = el("div", "luau-code");
    const head = el("div", "luau-code-head");
    head.appendChild(el("span", "luau-code-lang", isDiagram ? `${language} diagram` : language));
    const copy = el("button", "luau-code-copy", "Copy");
    copy.type = "button";
    copy.addEventListener("click", () => {
      if (!navigator.clipboard?.writeText) return;
      navigator.clipboard.writeText(text).then(() => {
        copy.textContent = "Copied";
        setTimeout(() => {
          copy.textContent = "Copy";
        }, 1400);
      }).catch(() => {});
    });
    head.appendChild(copy);
    box.appendChild(head);
    const pre = el("pre", "luau-code-pre thin-scroll");
    pre.appendChild(el("code", "", text));
    box.appendChild(pre);
    return box;
  }

  function renderProgress(spec) {
    const track = el("div", "luau-progress");
    track.setAttribute("role", "progressbar");
    const fill = el("div", "luau-progress-fill");
    fill.dataset.tone = toneAttr(spec.tone);
    if (typeof spec.value === "number" && Number.isFinite(spec.value)) {
      const pct = Math.max(0, Math.min(100, spec.value * 100));
      track.setAttribute("aria-valuenow", String(Math.round(pct)));
      track.setAttribute("aria-valuemin", "0");
      track.setAttribute("aria-valuemax", "100");
      fill.style.width = `${pct.toFixed(1)}%`;
    } else {
      track.dataset.indeterminate = "true";
    }
    track.appendChild(fill);
    return track;
  }

  function renderMeter(spec) {
    const wrap = el("div", "luau-meter");
    const pct = Math.max(0, Math.min(100, (Number(spec.value) || 0) * 100));
    const head = el("div", "luau-meter-head");
    head.appendChild(el("span", "luau-meter-label", spec.label || ""));
    head.appendChild(el("span", "luau-meter-pct", `${Math.round(pct)}%`));
    wrap.appendChild(head);
    const track = el("div", "luau-progress");
    const fill = el("div", "luau-progress-fill");
    fill.dataset.tone = toneAttr(spec.tone);
    fill.style.width = `${pct.toFixed(1)}%`;
    track.appendChild(fill);
    wrap.appendChild(track);
    return wrap;
  }

  function renderButton(spec, ctx) {
    const btn = el("button", "luau-btn");
    btn.type = "button";
    btn.dataset.tone = toneAttr(spec.tone);
    if (spec.filled) btn.dataset.filled = "true";
    if (!spec.label && spec.icon) btn.dataset.iconOnly = "true";
    if (spec.spoken) btn.setAttribute("aria-label", spec.spoken);
    else if (!spec.label && spec.icon) btn.setAttribute("aria-label", spec.icon);
    const disabled = Boolean(spec.disabled) || (spec.msg === undefined && !spec.url);
    btn.disabled = disabled;

    if (spec.icon) {
      btn.appendChild(svgIcon(spec.icon, "luau-svg"));
    }
    let labelEl = null;
    if (spec.label) {
      labelEl = el("span", "luau-btn-label", spec.label);
      btn.appendChild(labelEl);
    }

    if (!disabled) {
      if (spec.msg !== undefined) {
        btn.addEventListener("click", event => {
          event.stopPropagation();
          ctx.send(spec.msg);
        });
      } else if (spec.url) {
        btn.title = `${spec.url}\nShared pages don't open links. Click to copy it.`;
        btn.addEventListener("click", event => {
          event.stopPropagation();
          copyUrl(spec.url, btn, labelEl);
        });
      }
    }
    return btn;
  }

  function renderToggle(spec, ctx) {
    const btn = el("button", "luau-toggle");
    btn.type = "button";
    btn.setAttribute("role", "switch");
    btn.setAttribute("aria-checked", String(Boolean(spec.on)));
    btn.dataset.on = String(Boolean(spec.on));
    const track = el("span", "luau-toggle-track");
    track.appendChild(el("span", "luau-toggle-thumb"));
    btn.appendChild(track);
    btn.appendChild(el("span", "luau-toggle-label", spec.label || ""));
    btn.addEventListener("click", event => {
      event.stopPropagation();
      ctx.send(spec.msg);
    });
    return btn;
  }

  function renderLink(spec) {
    // Shared pages never open external links from agent content; copy instead.
    const btn = el("button", "luau-link");
    btn.type = "button";
    btn.title = `${spec.url}\nShared pages don't open links. Click to copy it.`;
    const label = el("span", "luau-link-label", spec.label || spec.url || "");
    btn.appendChild(label);
    const host = hostOf(spec.url);
    if (host) btn.appendChild(el("span", "luau-link-host", host));
    btn.addEventListener("click", event => {
      event.stopPropagation();
      copyUrl(spec.url, btn, label);
    });
    return btn;
  }

  function renderTooltip(spec, ctx) {
    const wrap = el("span", "luau-tooltip");
    if (spec.text) wrap.title = spec.text;
    const child = Array.isArray(spec.children) ? spec.children[0] : null;
    const drawn = renderNode(child, ctx);
    if (drawn) wrap.appendChild(drawn);
    return wrap;
  }

  function renderInput(spec, ctx) {
    const input = el("input", "luau-input");
    input.type = "text";
    input.dataset.luauInputId = spec.id;
    input.placeholder = spec.placeholder || "";
    if (spec.label) input.setAttribute("aria-label", spec.label);
    else if (spec.placeholder) input.setAttribute("aria-label", spec.placeholder);

    const localDraft = ctx.drafts?.get(spec.id);
    if (localDraft !== undefined && !ctx.answered) {
      input.value = localDraft;
    } else if (spec.value !== undefined && spec.value !== null) {
      input.value = String(spec.value);
      ctx.drafts?.delete(spec.id);
    } else if (localDraft !== undefined) {
      input.value = localDraft;
    }

    input.addEventListener("input", () => {
      const bounded = truncateUtf8Bytes(input.value, MAX_INPUT_BYTES);
      if (bounded !== input.value) {
        input.value = bounded;
      }
      ctx.drafts?.set(spec.id, bounded);
      ctx.send({ id: spec.id, value: bounded });
    });
    return makeLabelled(spec.label, input);
  }

  function renderSelect(spec, ctx) {
    const select = el("select", "luau-select");
    select.dataset.luauSelectId = spec.id;
    if (spec.label) select.setAttribute("aria-label", spec.label);
    const options = Array.isArray(spec.options) ? spec.options : [];
    for (let i = 0; i < options.length; i++) {
      const opt = el("option", "", options[i]);
      opt.value = options[i];
      if (options[i] === spec.value) opt.selected = true;
      select.appendChild(opt);
    }
    select.value = spec.value || options[0] || "";
    select.addEventListener("change", () => {
      ctx.send({ id: spec.id, value: select.value });
    });
    return makeLabelled(spec.label, select);
  }

  function renderTabs(spec, ctx) {
    const bar = el("div", "luau-tabs");
    bar.setAttribute("role", "tablist");
    if (spec.label) bar.setAttribute("aria-label", spec.label);
    const options = Array.isArray(spec.options) ? spec.options : [];
    for (let i = 0; i < options.length; i++) {
      const option = options[i];
      const active = option === spec.value;
      const tab = el("button", "luau-tab", option);
      tab.type = "button";
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-selected", String(active));
      tab.dataset.active = String(active);
      tab.dataset.luauTab = `${spec.id}:${i}`;
      tab.addEventListener("click", event => {
        event.stopPropagation();
        if (!active) ctx.send({ id: spec.id, value: option });
      });
      bar.appendChild(tab);
    }
    return makeLabelled(spec.label, bar);
  }

  function renderSlider(spec, ctx) {
    const row = el("div", "luau-slider-row");
    const range = el("input", "luau-slider");
    range.type = "range";
    range.dataset.luauSliderId = spec.id;
    range.min = String(spec.min ?? 0);
    range.max = String(spec.max ?? 100);
    range.step = String(spec.step ?? 1);
    range.value = String(spec.value ?? spec.min ?? 0);
    if (spec.label) range.setAttribute("aria-label", spec.label);
    const readout = el("span", "luau-slider-val", formatNumber(Number(range.value)));
    const startDrag = () => ctx.beginDrag?.();
    range.addEventListener("pointerdown", startDrag);
    range.addEventListener("mousedown", startDrag);
    range.addEventListener("touchstart", startDrag);
    let lastSent = Number(range.value);
    range.addEventListener("input", () => {
      const num = Number(range.value);
      readout.textContent = formatNumber(num);
      lastSent = num;
      ctx.send({ id: spec.id, value: num });
    });
    range.addEventListener("change", () => {
      const num = Number(range.value);
      readout.textContent = formatNumber(num);
      if (num !== lastSent) {
        lastSent = num;
        ctx.send({ id: spec.id, value: num });
      }
      ctx.endDrag?.();
    });
    row.appendChild(range);
    row.appendChild(readout);
    return makeLabelled(spec.label, row);
  }

  function captureFocus(container) {
    const active = typeof document !== "undefined" ? document.activeElement : null;
    if (!active || !container.contains?.(active)) return null;
    if (active.dataset?.luauInputId) {
      return {
        kind: "input",
        id: active.dataset.luauInputId,
        start: active.selectionStart,
        end: active.selectionEnd
      };
    }
    if (active.dataset?.luauSliderId) {
      return { kind: "slider", id: active.dataset.luauSliderId };
    }
    if (active.dataset?.luauSelectId) {
      return { kind: "select", id: active.dataset.luauSelectId };
    }
    if (active.dataset?.luauTab) {
      return { kind: "tab", id: active.dataset.luauTab };
    }
    return null;
  }

  function restoreFocus(container, saved) {
    if (!saved || !container.querySelector) return;
    let target = null;
    if (saved.kind === "input") {
      target = container.querySelector(`[data-luau-input-id="${CSS.escape(saved.id)}"]`);
    } else if (saved.kind === "slider") {
      target = container.querySelector(`[data-luau-slider-id="${CSS.escape(saved.id)}"]`);
    } else if (saved.kind === "select") {
      target = container.querySelector(`[data-luau-select-id="${CSS.escape(saved.id)}"]`);
    } else if (saved.kind === "tab") {
      target = container.querySelector(`[data-luau-tab="${CSS.escape(saved.id)}"]`);
    }
    if (!target || typeof target.focus !== "function") return;
    target.focus({ preventScroll: true });
    if (saved.kind === "input" && typeof target.setSelectionRange === "function" && saved.start != null) {
      try {
        target.setSelectionRange(saved.start, saved.end ?? saved.start);
      } catch {}
    }
  }

  function render(container, tree, options) {
    const saved = captureFocus(container);
    const ctx = {
      look: "card",
      send: options?.send || (() => {}),
      drafts: options?.drafts || null,
      answered: options?.answered !== false,
      beginDrag: options?.beginDrag || null,
      endDrag: options?.endDrag || null
    };
    const root = el("div", "luau-root");
    if (tree) {
      const drawn = renderNode(tree, ctx);
      if (drawn) root.appendChild(drawn);
    } else {
      root.appendChild(el("p", "luau-empty", "This component currently draws nothing."));
    }
    if (typeof container.replaceChildren === "function") {
      container.replaceChildren(root);
    } else {
      container.children = [root];
    }
    restoreFocus(container, saved);
  }

  function formatSentPayload(summary, data) {
    if (data === null || data === undefined) return summary || "";
    const json = JSON.stringify(data, null, 2);
    if (!summary) return json;
    return `${summary}\n\n${json}`;
  }

  function renderSentBanner(notice, onDismiss) {
    const bar = el("div", "luau-sent-banner");
    bar.setAttribute("role", "status");
    const info = el("div", "luau-sent-info");
    info.appendChild(el("span", "luau-sent-pill", "View only"));
    info.appendChild(
      el(
        "span",
        "luau-sent-text",
        notice.summary || "Action ready — shared pages cannot send messages to the agent."
      )
    );
    bar.appendChild(info);

    const actions = el("div", "luau-sent-actions");
    const copy = el("button", "luau-sent-btn", "Copy result");
    copy.type = "button";
    copy.addEventListener("click", () => {
      const payload = formatSentPayload(notice.summary, notice.data);
      if (!navigator.clipboard?.writeText) return;
      navigator.clipboard.writeText(payload).then(() => {
        copy.textContent = "Copied";
        setTimeout(() => {
          copy.textContent = "Copy result";
        }, 1400);
      }).catch(() => {});
    });
    actions.appendChild(copy);

    if (onDismiss) {
      const close = el("button", "luau-sent-close");
      close.type = "button";
      close.setAttribute("aria-label", "Dismiss");
      close.appendChild(svgIcon("close", "luau-svg"));
      close.addEventListener("click", onDismiss);
      actions.appendChild(close);
    }
    bar.appendChild(actions);
    return bar;
  }

  function createHost(workerFactory) {
    let worker = null;
    let nextRun = 0;
    const slots = new Map();
    const byteLength = text =>
      typeof TextEncoder === "function" ? new TextEncoder().encode(text).byteLength : text.length;

    function ensureWorker() {
      if (worker) return worker;
      worker = workerFactory
        ? workerFactory()
        : new Worker("luau-worker.js", { type: "module" });
      worker.onmessage = ({ data }) => {
        if (!data || typeof data !== "object") return;
        const slot = slots.get(data.key);
        if (!slot || slot.run !== data.run) return;
        if (data.type === "drawn") {
          slot.status = "drawn";
          slot.heard = data.heard ?? slot.heard;
          slot.tree = data.tree ?? null;
          slot.error = null;
          paint(slot);
        } else if (data.type === "failed") {
          slot.status = "failed";
          slot.heard = data.heard ?? slot.heard;
          slot.error = data.error || "Component failed to run";
          paint(slot);
        } else if (data.type === "paused") {
          slot.status = "paused";
          paint(slot);
        } else if (data.type === "sent") {
          slot.notice = { summary: data.summary || "", data: data.data ?? null };
          paintNotice(slot);
        }
      };
      worker.onerror = () => {
        for (const slot of slots.values()) {
          if (slot.status === "starting") {
            slot.status = "failed";
            slot.error = "Could not start the Luau runtime";
            paint(slot);
          }
        }
      };
      return worker;
    }

    function send(slot, msg) {
      if (!worker || slot.status !== "drawn") return;
      slot.sent += 1;
      worker.postMessage({ type: "send", key: slot.key, run: slot.run, msg });
    }

    function cleanupDrag(slot) {
      if (slot.endDragCleanup) {
        slot.endDragCleanup();
        slot.endDragCleanup = null;
      }
      slot.dragging = false;
      slot.pendingPaint = false;
    }

    function beginDrag(slot) {
      if (slot.dragging) return;
      slot.dragging = true;
      if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
        const done = () => endDrag(slot);
        const events = ["pointerup", "pointercancel", "mouseup", "touchend"];
        for (const name of events) window.addEventListener(name, done, { once: true });
        slot.endDragCleanup = () => {
          for (const name of events) window.removeEventListener?.(name, done);
        };
      }
    }

    function endDrag(slot) {
      if (!slot.dragging) return;
      const shouldPaint = slot.pendingPaint;
      cleanupDrag(slot);
      if (shouldPaint) paint(slot);
    }

    function reload(slot) {
      cleanupDrag(slot);
      slot.run = ++nextRun;
      slot.status = "starting";
      slot.tree = null;
      slot.error = null;
      slot.sent = 0;
      slot.heard = 0;
      slot.drafts.clear();
      slot.notice = null;
      paint(slot);
      paintNotice(slot);
      try {
        ensureWorker().postMessage({
          type: "load",
          key: slot.key,
          run: slot.run,
          source: slot.source
        });
      } catch {
        slot.status = "failed";
        slot.error = "Could not start the Luau runtime";
        paint(slot);
      }
    }

    function paintNotice(slot) {
      if (!slot.noticeEl) return;
      if (!slot.notice || slot.showCode) {
        slot.noticeEl.hidden = true;
        slot.noticeEl.replaceChildren();
        return;
      }
      slot.noticeEl.hidden = false;
      slot.noticeEl.replaceChildren(
        renderSentBanner(slot.notice, () => {
          slot.notice = null;
          paintNotice(slot);
        })
      );
    }

    function paint(slot) {
      if (!slot.stageEl) return;
      slot.stageEl.hidden = slot.showCode;
      if (slot.toolbarEl) slot.toolbarEl.hidden = slot.showCode;
      if (slot.codeWrapEl) slot.codeWrapEl.hidden = !slot.showCode;
      paintNotice(slot);
      if (slot.showCode) return;

      if (slot.status === "drawn") {
        // Keep an active range slider mounted until the drag gesture finishes.
        if (slot.dragging && slot.stageEl.children && slot.stageEl.children.length > 0) {
          slot.pendingPaint = true;
          return;
        }
        render(slot.stageEl, slot.tree, {
          send: msg => send(slot, msg),
          drafts: slot.drafts,
          answered: slot.heard >= slot.sent,
          beginDrag: () => beginDrag(slot),
          endDrag: () => endDrag(slot)
        });
        return;
      }

      const box = el("div", "luau-status-box");
      if (slot.status === "starting") {
        box.dataset.kind = "loading";
        box.appendChild(el("span", "luau-status-text", "Loading interactive view…"));
      } else if (slot.status === "paused") {
        box.dataset.kind = "paused";
        box.appendChild(el("span", "luau-status-text", "Paused to save memory."));
        const retry = el("button", "luau-btn", "Run again");
        retry.type = "button";
        retry.addEventListener("click", () => reload(slot));
        box.appendChild(retry);
      } else {
        box.dataset.kind = "error";
        box.appendChild(el("span", "luau-status-text", slot.error || "Component failed to run."));
        const retry = el("button", "luau-btn", "Run again");
        retry.type = "button";
        retry.addEventListener("click", () => reload(slot));
        box.appendChild(retry);
      }
      slot.stageEl.replaceChildren(box);
    }

    function mount(container, key, source, makeCopyButton) {
      if (byteLength(source) > 32 * 1024) return false;

      let slot = slots.get(key);
      const needsLoad = !slot || slot.source !== source;
      if (!slot) {
        slot = {
          key,
          source,
          run: 0,
          status: "starting",
          tree: null,
          error: null,
          sent: 0,
          heard: 0,
          drafts: new Map(),
          notice: null,
          showCode: false,
          dragging: false,
          pendingPaint: false,
          endDragCleanup: null,
          stageEl: null,
          noticeEl: null,
          toolbarEl: null,
          codeWrapEl: null
        };
        slots.set(key, slot);
      } else if (needsLoad) {
        slot.source = source;
      }

      const host = el("div", "luau-host");
      host.dataset.luauComponent = "true";
      host.dataset.view = slot.showCode ? "source" : "preview";

      const stageEl = el("div", "luau-stage");
      const noticeEl = el("div", "luau-notice-slot");
      noticeEl.hidden = true;

      const toolbarEl = el("div", "luau-toolbar");
      const showCodeBtn = el("button", "luau-toolbar-btn", "Show code");
      showCodeBtn.type = "button";
      toolbarEl.appendChild(showCodeBtn);

      const codeWrapEl = el("div", "my-2.5 rounded-xl bg-code border border-hairline overflow-hidden");
      codeWrapEl.hidden = !slot.showCode;
      const codeHead = el(
        "div",
        "flex items-center justify-between gap-2 flex-wrap px-3 py-1.5 bg-code-head border-b border-hairline text-[11.5px] text-muted"
      );
      codeHead.appendChild(el("span", "font-mono uppercase tracking-wider text-[10.5px]", "luau"));
      const codeControls = el("div", "flex items-center gap-2 shrink-0");
      const runBtn = el("button", "luau-toolbar-btn", "Run component");
      runBtn.type = "button";
      codeControls.appendChild(runBtn);
      if (typeof makeCopyButton === "function") {
        codeControls.appendChild(makeCopyButton(() => slot.source, "Copy code", true));
      }
      codeHead.appendChild(codeControls);
      codeWrapEl.appendChild(codeHead);

      const pre = el("pre", "m-0 p-3 overflow-x-auto thin-scroll text-[12.5px] leading-[1.55] text-ink");
      let codeBuilt = false;
      const codeEl = document.createElement("code");
      pre.appendChild(codeEl);
      codeWrapEl.appendChild(pre);

      function ensureCodeBuilt() {
        if (!codeBuilt) {
          codeEl.textContent = slot.source;
          codeBuilt = true;
        }
      }

      showCodeBtn.addEventListener("click", () => {
        cleanupDrag(slot);
        slot.showCode = true;
        host.dataset.view = "source";
        ensureCodeBuilt();
        paint(slot);
      });

      runBtn.addEventListener("click", () => {
        slot.showCode = false;
        host.dataset.view = "preview";
        if (slot.status === "paused") reload(slot);
        else paint(slot);
      });

      if (slot.showCode) ensureCodeBuilt();

      cleanupDrag(slot);
      slot.stageEl = stageEl;
      slot.noticeEl = noticeEl;
      slot.toolbarEl = toolbarEl;
      slot.codeWrapEl = codeWrapEl;

      host.appendChild(stageEl);
      host.appendChild(noticeEl);
      host.appendChild(toolbarEl);
      host.appendChild(codeWrapEl);
      container.appendChild(host);

      if (needsLoad) {
        reload(slot);
      } else {
        paint(slot);
      }
      return true;
    }

    function dropEntry(prefix) {
      for (const [key, slot] of Array.from(slots.entries())) {
        if (key.startsWith(prefix)) {
          cleanupDrag(slot);
          slots.delete(key);
          worker?.postMessage({ type: "drop", key });
        }
      }
    }

    function clear() {
      for (const slot of slots.values()) cleanupDrag(slot);
      slots.clear();
      if (worker) {
        worker.terminate();
        worker = null;
      }
    }

    return { mount, dropEntry, clear };
  }

  window.SheprdLuauUI = {
    render,
    renderSentBanner,
    formatSentPayload,
    createHost
  };
})();
