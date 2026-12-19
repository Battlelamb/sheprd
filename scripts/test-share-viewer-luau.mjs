// Conformance, sandbox, and HTML renderer tests for the share viewer's Luau
// component runtime (`luau.wasm` + `luau-worker.js` + `luau-ui.js` + `viewer.js`).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

import createSheprdLuau from "../crates/sheprd-relay/src/viewer/assets/luau.js";
import {
  createRuntime,
  decodeWire,
  encodeWire,
} from "../crates/sheprd-relay/src/viewer/assets/luau-worker.js";

const luauUiSource = readFileSync(
  new URL("../crates/sheprd-relay/src/viewer/assets/luau-ui.js", import.meta.url),
  "utf8",
);
const viewerSource = readFileSync(
  new URL("../crates/sheprd-relay/src/viewer/assets/viewer.js", import.meta.url),
  "utf8",
);

const wasmPromise = createSheprdLuau();

class TextNode {
  constructor(text) {
    this.nodeType = 3;
    this.textContent = String(text);
  }
}

class Element {
  constructor(tag) {
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this.className = "";
    this.style = {};
    this.dataset = {};
    this.attributes = new Map();
    this.children = [];
    this.listeners = new Map();
    this.hidden = false;
    this.disabled = false;
    this.type = "";
    this.value = "";
    this.title = "";
    this.placeholder = "";
    this.tabIndex = -1;
    this.parentNode = null;
    this.classList = {
      add: (...names) => {
        const set = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const n of names) set.add(n);
        this.className = Array.from(set).join(" ");
      },
      contains: (name) => this.className.split(/\s+/).includes(name),
    };
  }

  set textContent(value) {
    this.children = value === "" ? [] : [new TextNode(value)];
  }

  get textContent() {
    return this.children.map((child) => child.textContent).join("");
  }

  appendChild(node) {
    if (node && typeof node === "object") node.parentNode = this;
    this.children.push(node);
    return node;
  }

  append(...nodes) {
    for (const node of nodes) {
      this.appendChild(typeof node === "string" ? new TextNode(node) : node);
    }
  }

  replaceChildren(...nodes) {
    this.children = [];
    this.append(...nodes);
  }

  setAttribute(name, value) {
    this.attributes.set(name, String(value));
    if (name === "class") this.className = String(value);
  }

  getAttribute(name) {
    return this.attributes.has(name) ? this.attributes.get(name) : null;
  }

  addEventListener(event, handler) {
    const list = this.listeners.get(event) || [];
    list.push(handler);
    this.listeners.set(event, list);
  }

  dispatch(event, extra = {}) {
    const payload = {
      target: this,
      stopPropagation() {},
      preventDefault() {},
      ...extra,
    };
    for (const handler of this.listeners.get(event) || []) {
      handler(payload);
    }
  }

  click() {
    if (!this.disabled) this.dispatch("click");
  }

  contains(other) {
    if (other === this) return true;
    return this.children.some((child) => child.nodeType === 1 && child.contains(other));
  }

  closest(selector) {
    let cur = this;
    const parts = String(selector || "")
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    while (cur && cur.nodeType === 1) {
      for (const part of parts) {
        const roleMatch = part.match(/^\[role=['"]([^'"]+)['"]\]$/);
        if (roleMatch && cur.getAttribute("role") === roleMatch[1]) return cur;
        if (cur.tagName.toLowerCase() === part.toLowerCase()) return cur;
      }
      cur = cur.parentNode;
    }
    return null;
  }
}

function walk(node, predicate, out = []) {
  if (!node || node.nodeType !== 1) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.children) walk(child, predicate, out);
  return out;
}

function createDomHarness(wasm) {
  const copied = [];
  const winListeners = new Map();
  const win = {
    addEventListener(event, handler) {
      const list = winListeners.get(event) || [];
      list.push(handler);
      winListeners.set(event, list);
    },
    removeEventListener(event, handler) {
      const list = winListeners.get(event) || [];
      winListeners.set(
        event,
        list.filter((fn) => fn !== handler),
      );
    },
    dispatchWindowEvent(event) {
      const list = Array.from(winListeners.get(event) || []);
      for (const handler of list) handler({});
    },
  };
  const context = vm.createContext({
    window: win,
    document: {
      activeElement: null,
      createElement: (tag) => new Element(tag),
      createElementNS: (_ns, tag) => new Element(tag),
      createTextNode: (text) => new TextNode(text),
    },
    navigator: {
      clipboard: {
        writeText: async (text) => {
          copied.push(text);
        },
      },
    },
    URL,
    CSS: { escape: (s) => s },
    TextEncoder,
    setTimeout: () => 1,
    clearTimeout: () => {},
  });
  vm.runInContext(luauUiSource, context);

  // Build an in-process fake Worker backed by the real WASM Luau runtime.
  function createMockWorker() {
    let terminated = false;
    const workerObj = {
      onmessage: null,
      onerror: null,
      postMessage(data) {
        if (terminated) return;
        if (data.type === "load") rt.load(data.key, data.run, data.source);
        else if (data.type === "send") rt.send(data.key, data.run, data.msg);
        else if (data.type === "drop") rt.drop(data.key);
        else if (data.type === "clear") rt.clear();
      },
      terminate() {
        terminated = true;
        rt.clear();
      },
    };
    const rt = createRuntime(
      wasm,
      (msg) => {
        if (!terminated) workerObj.onmessage?.({ data: msg });
      },
      { setTimeout: () => 1, clearTimeout: () => {} },
    );
    return workerObj;
  }

  return {
    copied,
    window: win,
    SheprdLuauUI: win.SheprdLuauUI,
    createHost: () => win.SheprdLuauUI.createHost(createMockWorker),
    Element,
  };
}

test("wire codec round-trips primitives, nested lists, and maps", () => {
  const sample = {
    nil: null,
    t: true,
    f: false,
    int: 42,
    float: 3.5,
    str: "héllo 🍐",
    list: [1, "two", { nested: true }],
    empty: [],
  };
  assert.deepEqual(decodeWire(encodeWire(sample)), sample);
});

test("Luau WASM runtime matches all recorded desktop/mobile fixtures", async () => {
  const wasm = await wasmPromise;
  for (const name of ["nothing", "merge", "kit"]) {
    const src = readFileSync(
      new URL(`../design/components/fixtures/${name}.luau`, import.meta.url),
      "utf8",
    );
    const expected = JSON.parse(
      readFileSync(
        new URL(`../design/components/fixtures/${name}.json`, import.meta.url),
        "utf8",
      ),
    );
    const events = [];
    const rt = createRuntime(wasm, (e) => events.push(e), {
      setTimeout: () => 1,
      clearTimeout: () => {},
    });

    rt.load(name, 1, src);
    const first = events.shift();
    assert.equal(first.type, "drawn", `${name} initial draw failed: ${JSON.stringify(first)}`);
    assert.deepEqual(first.tree, expected[0].view);

    for (let i = 1; i < expected.length; i++) {
      const step = expected[i];
      events.length = 0;
      rt.send(name, 1, step.send);
      const drawn = events.find((e) => e.type === "drawn");
      assert.ok(drawn, `${name} step ${i} did not draw: ${JSON.stringify(events)}`);
      assert.deepEqual(drawn.tree, step.view, `${name} step ${i} view mismatch`);

      const sendEff = step.effects?.find((e) => e.effect === "send");
      const sent = events.find((e) => e.type === "sent");
      if (sendEff) {
        assert.ok(sent, `${name} step ${i} missing sent effect`);
        assert.equal(sent.summary, sendEff.summary);
        assert.deepEqual(sent.data, sendEff.data ?? null);
      } else {
        assert.equal(sent, undefined);
      }
    }
    rt.clear();
  }
});

test("sandbox stops infinite loops, blocks unsafe globals, evicts oldest slots, and drops timer sends", async () => {
  const wasm = await wasmPromise;

  // 1. Infinite loop hits instruction budget.
  {
    const events = [];
    const rt = createRuntime(wasm, (e) => events.push(e), { interruptLimit: 20_000 });
    rt.load("loop", 1, "return sheprd.mod { view = function() while true do end end }");
    assert.equal(events[0].type, "failed");
    assert.match(events[0].error, /budget|long/i);
  }

  // 2. Unsafe globals and unknown modules are blocked.
  {
    const events = [];
    const rt = createRuntime(wasm, (e) => events.push(e));
    rt.load(
      "unsafe",
      1,
      `assert(loadstring == nil and getfenv == nil and setfenv == nil and collectgarbage == nil)
       local ok = pcall(function() require("os") end)
       assert(not ok)
       local ui = require("@sheprd/ui")
       return sheprd.mod { view = function() return ui.text("safe") end }`,
    );
    assert.equal(events[0].type, "drawn");
    assert.equal(events[0].tree.text, "safe");
    rt.clear();
  }

  // 3. Evicts oldest component when exceeding maxActive.
  {
    const events = [];
    const rt = createRuntime(wasm, (e) => events.push(e), { maxActive: 2 });
    const simple = 'local ui = require("@sheprd/ui"); return sheprd.mod { view = function() return ui.text("x") end }';
    rt.load("a", 1, simple);
    rt.load("b", 2, simple);
    rt.load("c", 3, simple);
    assert.ok(events.some((e) => e.type === "paused" && e.key === "a" && e.run === 1));
    assert.equal(rt.size(), 2);
    rt.clear();
  }

  // 4. Timers allow waits longer than 5s, drop `sheprd.send` from timers, and
  //    cap cumulative callback execution time at 5s between user clicks.
  {
    const events = [];
    let pendingTimer = null;
    let pendingDelay = null;
    let clock = 1000;
    const rt = createRuntime(wasm, (e) => events.push(e), {
      now: () => clock,
      setTimeout: (fn, delay) => {
        pendingTimer = fn;
        pendingDelay = delay;
        return 7;
      },
      clearTimeout: () => {
        pendingTimer = null;
        pendingDelay = null;
      },
    });
    rt.load(
      "timer",
      1,
      `local ui = require("@sheprd/ui")
       return sheprd.mod {
         init = function() return { count = 0 } end,
         update = function(s, msg)
           if msg == "go" then return s, { sheprd.timer(10, "tick") } end
           s.count += 1
           return s, { sheprd.send("from timer"), sheprd.timer(10, "tick") }
         end,
         view = function(s) return ui.text("count:" .. s.count) end,
       }`,
    );
    events.length = 0;
    rt.send("timer", 1, "go");
    assert.ok(pendingTimer, "expected 10s timer to be scheduled");
    assert.equal(pendingDelay, 10_000);
    // Waiting 10s wall time does not exhaust the 5s execution budget.
    events.length = 0;
    clock += 10_000;
    const firstFire = pendingTimer;
    pendingTimer = null;
    firstFire();
    const drawn = events.find((e) => e.type === "drawn");
    assert.equal(drawn.tree.text, "count:1");
    assert.equal(events.find((e) => e.type === "sent"), undefined);
    assert.ok(pendingTimer, "expected chained 10s timer to stay scheduled");

    // Exhausting 5s of callback execution time stops further timers until a click.
    let callCount = 0;
    const slowRt = createRuntime(wasm, (e) => events.push(e), {
      now: () => {
        // Each timer callback sees 3000ms elapsed between start and finish.
        callCount += 1;
        return callCount * 3000;
      },
      setTimeout: (fn) => {
        pendingTimer = fn;
        return 8;
      },
      clearTimeout: () => {
        pendingTimer = null;
      },
    });
    slowRt.load(
      "slow",
      1,
      `local ui = require("@sheprd/ui")
       return sheprd.mod {
         init = function() return { n = 0 } end,
         update = function(s, msg)
           if msg == "go" then return s, { sheprd.timer(10, "tick") } end
           s.n += 1
           return s, { sheprd.timer(10, "tick") }
         end,
         view = function(s) return ui.text("n:" .. s.n) end,
       }`,
    );
    pendingTimer = null;
    slowRt.send("slow", 1, "go");
    assert.ok(pendingTimer);
    // First timer runs 3000ms (< 5000ms), so it can schedule once more.
    const t1 = pendingTimer;
    pendingTimer = null;
    t1();
    assert.ok(pendingTimer);
    // Second timer adds another 3000ms (6000ms >= 5000ms), so chaining stops.
    const t2 = pendingTimer;
    pendingTimer = null;
    t2();
    assert.equal(pendingTimer, null);

    rt.clear();
    slowRt.clear();
  }
});

test("slider drag keeps range input mounted, long input clamps to 2048 UTF-8 bytes, and nested keys are not swallowed", async () => {
  const wasm = await wasmPromise;
  const { createHost, window: win, Element: El } = createDomHarness(wasm);
  const host = createHost();

  const src = `local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { n = 2, text = "", clicks = 0 } end,
  update = function(s, msg)
    if msg == "row" then s.clicks += 1
    elseif type(msg) == "table" then s[msg.id] = msg.value end
    return s
  end,
  view = function(s)
    return ui.card { title = "Controls",
      ui.text("clicks:" .. s.clicks .. " n:" .. s.n),
      ui.slider { id = "n", label = "Count", value = s.n, min = 1, max = 10 },
      ui.row { msg = "row",
        ui.input { id = "text", value = s.text, placeholder = "Type" },
        ui.button { label = "Inner", msg = "noop" },
      },
      ui.table {
        columns = { "Field" },
        rows = {
          { ui.input { id = "text", value = s.text, placeholder = "Cell" }, msg = "row" },
        },
      },
    }
  end,
}`;

  const root = new El("div");
  host.mount(root, "e2:1:0", src, () => new El("button"));

  // 1. Slider drag keeps the exact <input type="range"> mounted across input replies.
  const sliderBefore = walk(root, (n) => n.classList.contains("luau-slider"))[0];
  sliderBefore.dispatch("pointerdown");
  sliderBefore.value = "7";
  sliderBefore.dispatch("input");
  const sliderDuring = walk(root, (n) => n.classList.contains("luau-slider"))[0];
  assert.equal(sliderDuring, sliderBefore, "slider element must stay mounted during drag");
  // Once the drag ends, the deferred tree (with n:7) is flushed.
  win.dispatchWindowEvent("pointerup");
  assert.match(root.textContent, /n:7/);

  // 2. Pasting >2048 UTF-8 bytes (including multi-byte emoji) clamps safely without failing.
  const inputEl = walk(root, (n) => n.classList.contains("luau-input"))[0];
  inputEl.value = "a".repeat(2047) + "🍐" + "z".repeat(50);
  inputEl.dispatch("input");
  assert.equal(new TextEncoder().encode(inputEl.value).byteLength, 2047);
  assert.equal(walk(root, (n) => n.dataset.kind === "error").length, 0);

  // 3. Space/Enter on a nested input or button does not call preventDefault or trigger parent.
  const clickableRow = walk(root, (n) => n.classList.contains("luau-clickable"))[0];
  const nestedInput = walk(clickableRow, (n) => n.classList.contains("luau-input"))[0];
  let prevented = false;
  clickableRow.dispatch("keydown", {
    key: " ",
    target: nestedInput,
    preventDefault() {
      prevented = true;
    },
  });
  assert.equal(prevented, false, "parent row must not preventDefault for nested input Space");
  assert.match(root.textContent, /clicks:0/);

  const clickableTr = walk(root, (n) => n.classList.contains("luau-tr-clickable"))[0];
  const cellInput = walk(clickableTr, (n) => n.classList.contains("luau-input"))[0];
  clickableTr.dispatch("keydown", {
    key: " ",
    target: cellInput,
    preventDefault() {
      prevented = true;
    },
  });
  assert.equal(prevented, false, "clickable table row must not preventDefault for nested input Space");
  assert.match(root.textContent, /clicks:0/);

  // Pressing Space directly on the clickable row still prevents default and activates it.
  clickableRow.dispatch("keydown", {
    key: " ",
    target: clickableRow,
    preventDefault() {
      prevented = true;
    },
  });
  assert.equal(prevented, true);
  assert.match(root.textContent, /clicks:1/);

  // 4. Clicking a table row without `selected` inside a clickable container runs the row's msg,
  //    not the outer container's action.
  const nestedTableSrc = `local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { log = "" } end,
  update = function(s, msg)
    s.log = s.log .. msg .. ";"
    return s
  end,
  view = function(s)
    return ui.column { msg = "outer",
      ui.text("log:" .. s.log),
      ui.table {
        columns = { "Item" },
        rows = {
          { ui.text("Row A"), msg = "row-a" },
        },
      },
    }
  end,
}`;
  const nestedRoot = new El("div");
  host.mount(nestedRoot, "e2:2:0", nestedTableSrc, () => new El("button"));
  const innerTr = walk(nestedRoot, (n) => n.classList.contains("luau-tr-clickable"))[0];
  const innerText = walk(innerTr, (n) => n.classList.contains("luau-text"))[0];
  let stopped = false;
  innerTr.dispatch("click", {
    target: innerText,
    stopPropagation() {
      stopped = true;
    },
  });
  assert.equal(stopped, true, "clickable table row must stop propagation to outer container");
  assert.match(nestedRoot.textContent, /log:row-a;/);

  host.clear();
});

test("HTML renderer draws all 24 elements safely (no <a>/<img>), handles interactions, and shows view-only send banner", async () => {
  const wasm = await wasmPromise;
  const { createHost, copied, Element: El } = createDomHarness(wasm);
  const host = createHost();

  const kitSrc = readFileSync(
    new URL("../design/components/fixtures/kit.luau", import.meta.url),
    "utf8",
  );
  const root = new El("div");
  const mounted = host.mount(root, "e1:1:0", kitSrc, () => new El("button"));
  assert.equal(mounted, true);

  // Strict security invariant: no anchor or image elements anywhere.
  assert.equal(walk(root, (n) => n.tagName === "A" || n.tagName === "IMG").length, 0);

  // Card, metrics, tabs, table, charts, controls all rendered.
  assert.equal(walk(root, (n) => n.classList.contains("luau-card")).length, 1);
  assert.equal(walk(root, (n) => n.classList.contains("luau-metric")).length, 2);
  assert.equal(walk(root, (n) => n.classList.contains("luau-tab")).length, 2);
  assert.equal(walk(root, (n) => n.classList.contains("luau-table")).length, 1);
  assert.equal(walk(root, (n) => n.classList.contains("luau-chart")).length, 2);

  // Clicking a tab updates Luau state and re-renders active tab.
  const flowTab = walk(root, (n) => n.classList.contains("luau-tab") && n.textContent === "Flow")[0];
  assert.equal(flowTab.dataset.active, "false");
  flowTab.click();
  const flowTabAfter = walk(
    root,
    (n) => n.classList.contains("luau-tab") && n.textContent === "Flow",
  )[0];
  assert.equal(flowTabAfter.dataset.active, "true");

  // Clicking the Notify toggle updates Luau state and flips both the switch and row checkbox.
  const toggleBtn = walk(root, (n) => n.classList.contains("luau-toggle"))[0];
  assert.equal(toggleBtn.getAttribute("aria-checked"), "false");
  toggleBtn.click();
  const toggleAfter = walk(root, (n) => n.classList.contains("luau-toggle"))[0];
  assert.equal(toggleAfter.getAttribute("aria-checked"), "true");
  const firstRowAfter = walk(root, (n) => n.classList.contains("luau-tr-clickable"))[0];
  assert.equal(firstRowAfter.getAttribute("aria-checked"), "true");

  // Also test merge.luau's interactive PR table row selection directly.
  const mergeSrc = readFileSync(
    new URL("../design/components/fixtures/merge.luau", import.meta.url),
    "utf8",
  );
  const mergeRoot = new El("div");
  host.mount(mergeRoot, "e1:2:0", mergeSrc, () => new El("button"));
  const mergeRows = walk(mergeRoot, (n) => n.classList.contains("luau-tr-clickable"));
  assert.equal(mergeRows.length, 2);
  assert.equal(mergeRows[0].getAttribute("aria-checked"), "true");
  assert.equal(mergeRows[1].getAttribute("aria-checked"), "false");
  mergeRows[1].click();
  const mergeRowsAfter = walk(mergeRoot, (n) => n.classList.contains("luau-tr-clickable"));
  assert.equal(mergeRowsAfter[1].getAttribute("aria-checked"), "true");

  // Clicking a link copies the URL instead of navigating.
  const linkBtn = walk(root, (n) => n.classList.contains("luau-link"))[0];
  linkBtn.click();
  await Promise.resolve();
  assert.equal(copied[copied.length - 1], "https://sheprd.org/docs");

  // Clicking the Merge button triggers `sheprd.send` and renders a view-only banner.
  const mergeBtn = walk(root, (n) => n.classList.contains("luau-btn") && n.textContent === "Merge")[0];
  mergeBtn.click();
  const banner = walk(root, (n) => n.classList.contains("luau-sent-banner"))[0];
  assert.ok(banner, "expected view-only banner after sheprd.send");
  assert.match(banner.textContent, /View only/);
  assert.match(banner.textContent, /Merged 2/);

  // Re-mounting the same (key, source) preserves live state (Flow tab still active!).
  const remountRoot = new El("div");
  host.mount(remountRoot, "e1:1:0", kitSrc, () => new El("button"));
  const preservedFlow = walk(
    remountRoot,
    (n) => n.classList.contains("luau-tab") && n.textContent === "Flow",
  )[0];
  assert.equal(preservedFlow.dataset.active, "true");

  // Show code ↔ Run component toggles cleanly.
  const showCode = walk(
    remountRoot,
    (n) => n.classList.contains("luau-toolbar-btn") && n.textContent === "Show code",
  )[0];
  showCode.click();
  const hostEl = walk(remountRoot, (n) => n.dataset.luauComponent === "true")[0];
  assert.equal(hostEl.dataset.view, "source");
  const runBtn = walk(
    remountRoot,
    (n) => n.classList.contains("luau-toolbar-btn") && n.textContent === "Run component",
  )[0];
  runBtn.click();
  assert.equal(hostEl.dataset.view, "preview");

  host.clear();
});

test("viewer.js mounts closed sheprd-luau fences, ignores streaming/plain luau, and caps at 4 per message", async () => {
  const wasm = await wasmPromise;
  const { createHost, Element: El } = createDomHarness(wasm);

  const names = [
    "copyButton",
    "sizeOpening",
    "sizeClose",
    "renderInline",
    "isMarkdownFence",
    "renderCodeBlock",
    "splitTableRow",
    "isTableSeparator",
    "matchFenceOpen",
    "isFenceClose",
    "matchListItem",
    "isSpecialBlock",
    "renderMarkdown",
  ];
  const sizeConstants = viewerSource.match(/^  const (?:SIZES|MAX_SIZE_\w+) = .*;$/gm);
  const extracted =
    sizeConstants.join("\n") +
    "\n" +
    names
      .map((name) => {
        const match = viewerSource.match(
          new RegExp(`^  function ${name}\\([^\\n]*\\) \\{[\\s\\S]*?^  \\}`, "m"),
        );
        assert.ok(match, `missing ${name}`);
        return match[0];
      })
      .join("\n\n");

  const context = vm.createContext({
    document: {
      createElement: (tag) => new El(tag),
      createTextNode: (text) => new TextNode(text),
    },
    navigator: { clipboard: { writeText: async () => {} } },
    setTimeout: () => 1,
    clearTimeout: () => {},
  });
  vm.runInContext(extracted, context);

  const host = createHost();
  const mergeSrc = readFileSync(
    new URL("../design/components/fixtures/merge.luau", import.meta.url),
    "utf8",
  );

  // Closed backtick & tilde fences render as interactive components; plain `luau` stays code.
  const md = [
    "```sheprd-luau",
    mergeSrc,
    "```",
    "",
    "~~~sheprd-luau",
    'local ui = require("@sheprd/ui"); return sheprd.mod { view = function() return ui.text("tilde ok") end }',
    "~~~",
    "",
    "```luau",
    "local x = 1",
    "```",
  ].join("\n");

  const root = new El("div");
  context.renderMarkdown(root, md, {
    epoch: "1",
    entryId: 42,
    blockCounter: { count: 0 },
    luauCounter: { count: 0 },
    luauHost: host,
    depth: 0,
  });

  const mounted = walk(root, (n) => n.dataset.luauComponent === "true");
  assert.equal(mounted.length, 2);
  assert.match(mounted[0].textContent, /Ready to merge/);
  assert.match(mounted[1].textContent, /tilde ok/);

  // Unclosed streaming fence stays a plain code block until closed.
  const streamingRoot = new El("div");
  context.renderMarkdown(streamingRoot, "```sheprd-luau\nlocal ui = require(\"@sheprd/ui\")", {
    epoch: "1",
    entryId: 43,
    blockCounter: { count: 0 },
    luauCounter: { count: 0 },
    luauHost: host,
    depth: 0,
  });
  assert.equal(walk(streamingRoot, (n) => n.dataset.luauComponent === "true").length, 0);

  // At most 4 components per message.
  const five = Array.from(
    { length: 5 },
    (_, i) =>
      `\`\`\`sheprd-luau\nlocal ui = require("@sheprd/ui")\nreturn sheprd.mod { view = function() return ui.text("c${i}") end }\n\`\`\``,
  ).join("\n\n");
  const cappedRoot = new El("div");
  context.renderMarkdown(cappedRoot, five, {
    epoch: "1",
    entryId: 44,
    blockCounter: { count: 0 },
    luauCounter: { count: 0 },
    luauHost: host,
    depth: 0,
  });
  assert.equal(walk(cappedRoot, (n) => n.dataset.luauComponent === "true").length, 4);

  host.clear();
});
