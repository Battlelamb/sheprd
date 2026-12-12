// Regression checks for the share viewer's Markdown fence preview, segmented source toggle,
// and chat directives (sizes, bubbles, interaction blocks, buttons, hidden lines).
// Executes the shipped functions from viewer.js against a minimal DOM; no duplicated logic.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = readFileSync(
  new URL("../crates/sheprd-relay/src/viewer/assets/viewer.js", import.meta.url),
  "utf8",
);

const names = [
  "copyButton",
  "renderInline",
  "isMarkdownFence",
  "renderCodeBlock",
  "splitTableRow",
  "isTableSeparator",
  "matchFenceOpen",
  "isFenceClose",
  "matchListItem",
  "directiveStart",
  "directiveWord",
  "directiveEnds",
  "bubbleEnd",
  "matchDirective",
  "matchNextLine",
  "matchButton",
  "isDirectiveLine",
  "parseInteraction",
  "renderInteraction",
  "renderDirective",
  "isSpecialBlock",
  "renderMarkdown",
];

const extracted = names
  .map((name) => {
    const match = source.match(
      new RegExp(`^  function ${name}\\([^\\n]*\\) \\{[\\s\\S]*?^  \\}`, "m"),
    );
    assert.ok(match, `missing production function ${name}`);
    return match[0];
  })
  .join("\n\n");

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
    this.dataset = {};
    this.attributes = new Map();
    this.children = [];
    this.listeners = new Map();
    this.hidden = false;
    this.type = "";
    this.start = 1;
    this.style = {};
  }

  set textContent(value) {
    this.children = value === "" ? [] : [new TextNode(value)];
  }

  get textContent() {
    return this.children.map((child) => child.textContent).join("");
  }

  get lastChild() {
    return this.children.length ? this.children[this.children.length - 1] : null;
  }

  appendChild(node) {
    this.children.push(node);
    return node;
  }

  append(...nodes) {
    for (const node of nodes) {
      this.children.push(typeof node === "string" ? new TextNode(node) : node);
    }
  }

  setAttribute(name, value) {
    this.attributes.set(name, String(value));
  }

  getAttribute(name) {
    return this.attributes.has(name) ? this.attributes.get(name) : null;
  }

  addEventListener(event, handler) {
    const list = this.listeners.get(event) || [];
    list.push(handler);
    this.listeners.set(event, list);
  }

  click() {
    for (const handler of this.listeners.get("click") || []) {
      handler({ target: this });
    }
  }
}

function walk(node, predicate, out = []) {
  if (node.nodeType !== 1) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.children) walk(child, predicate, out);
  return out;
}

function createHarness() {
  const copied = [];
  const context = vm.createContext({
    document: {
      createElement: (tag) => new Element(tag),
      createTextNode: (text) => new TextNode(text),
    },
    navigator: {
      clipboard: {
        writeText: async (text) => {
          copied.push(text);
        },
      },
    },
    setTimeout: () => 1,
    clearTimeout: () => {},
  });
  vm.runInContext(extracted, context);
  return {
    copied,
    context,
    render(markdown, opts = null) {
      const root = new Element("div");
      context.renderMarkdown(root, markdown, opts);
      return root;
    },
  };
}

test("markdown fences default to rendered preview with Preview/Source segment and Copy source", async () => {
  const { render, copied } = createHarness();
  const inner = [
    "# Task: Build a monorepo",
    "",
    "## Inputs",
    "- Primary: `<OWNER>/<REPO>`",
    "  - Nested A",
    "  - Nested B",
    "",
    "1. **Read-only.** Never push.",
    "2. **Guarded.** In this order:",
    "   - Turn off Actions",
    "   - Add guard:",
    "     `if: vars.LIVE == 'true'`",
    "3. **Ask first.**",
  ].join("\n");
  const root = render("Intro\n\n```markdown\n" + inner + "\n```", {
    entryId: 7,
    blockCounter: { count: 0 },
    markdownSourceBlocks: new Set(),
    depth: 0,
  });

  const cards = walk(root, (el) => el.dataset.markdownCard === "true");
  assert.equal(cards.length, 1);
  const card = cards[0];
  assert.equal(card.dataset.view, "preview");

  const buttons = walk(card, (el) => el.tagName === "BUTTON");
  const previewBtn = buttons.find((b) => b.textContent === "Preview");
  const sourceBtn = buttons.find((b) => b.textContent === "Source");
  const copyBtn = buttons.find((b) => b.textContent === "Copy source");
  assert.ok(previewBtn && sourceBtn && copyBtn);
  assert.equal(previewBtn.getAttribute("aria-pressed"), "true");
  assert.equal(sourceBtn.getAttribute("aria-pressed"), "false");

  const previewPane = walk(card, (el) => el.className.includes("md-preview"))[0];
  const pre = walk(card, (el) => el.tagName === "PRE")[0];
  assert.equal(previewPane.hidden, false);
  assert.equal(pre.hidden, true);

  // Rendered preview contains headings, bold, inline code, and nested lists.
  assert.equal(walk(previewPane, (el) => el.tagName === "H3")[0].textContent, "Task: Build a monorepo");
  assert.equal(walk(previewPane, (el) => el.tagName === "H4")[0].textContent, "Inputs");
  const topLists = previewPane.children.filter((el) => el.tagName === "UL" || el.tagName === "OL");
  assert.equal(topLists.length, 2);
  assert.equal(topLists[0].tagName, "UL");
  assert.equal(topLists[0].children.length, 1);
  assert.equal(walk(topLists[0].children[0], (el) => el.tagName === "UL").length, 1);
  assert.equal(topLists[1].tagName, "OL");
  assert.equal(topLists[1].children.length, 3);
  const nestedInSecond = walk(topLists[1].children[1], (el) => el.tagName === "UL");
  assert.equal(nestedInSecond.length, 1);
  assert.equal(nestedInSecond[0].children.length, 2);
  assert.ok(nestedInSecond[0].children[1].textContent.includes("if: vars.LIVE == 'true'"));

  // Copy source copies exact raw markdown even while viewing Preview.
  copyBtn.click();
  await Promise.resolve();
  assert.deepEqual(copied, [inner]);
  assert.equal(copyBtn.textContent, "Copied");

  // Switching to Source reveals raw source and hides preview.
  sourceBtn.click();
  assert.equal(card.dataset.view, "source");
  assert.equal(previewBtn.getAttribute("aria-pressed"), "false");
  assert.equal(sourceBtn.getAttribute("aria-pressed"), "true");
  assert.equal(previewPane.hidden, true);
  assert.equal(pre.hidden, false);
  assert.equal(pre.textContent, inner);

  // Copy source still copies exact raw markdown in Source mode.
  copyBtn.click();
  await Promise.resolve();
  assert.deepEqual(copied, [inner, inner]);

  // Switching back to Preview restores preview.
  previewBtn.click();
  assert.equal(card.dataset.view, "preview");
  assert.equal(previewPane.hidden, false);
  assert.equal(pre.hidden, true);
});

test("md and uppercase MARKDOWN fences also preview and preserve Source state within an epoch", () => {
  const { render } = createHarness();
  const sourceBlocks = new Set();
  const text = "```MD\n# First\n```\n\n```MARKDOWN\n# Second\n```";

  const first = render(text, {
    epoch: 1,
    entryId: 42,
    blockCounter: { count: 0 },
    markdownSourceBlocks: sourceBlocks,
    depth: 0,
  });
  const firstCards = walk(first, (el) => el.dataset.markdownCard === "true");
  assert.equal(firstCards.length, 2);
  const secondSourceBtn = walk(firstCards[1], (el) => el.tagName === "BUTTON" && el.textContent === "Source")[0];
  secondSourceBtn.click();
  assert.ok(sourceBlocks.has("1:42:1"));

  // Re-render the same entry in the same epoch: card 0 stays Preview, card 1 stays Source.
  const second = render(text, {
    epoch: 1,
    entryId: 42,
    blockCounter: { count: 0 },
    markdownSourceBlocks: sourceBlocks,
    depth: 0,
  });
  const secondCards = walk(second, (el) => el.dataset.markdownCard === "true");
  assert.equal(secondCards[0].dataset.view, "preview");
  assert.equal(secondCards[1].dataset.view, "source");
  assert.equal(walk(secondCards[1], (el) => el.tagName === "PRE")[0].textContent, "# Second");

  // A new epoch with renumbered entries must not inherit the old epoch's Source selection.
  const nextEpoch = render(text, {
    epoch: 2,
    entryId: 42,
    blockCounter: { count: 0 },
    markdownSourceBlocks: sourceBlocks,
    depth: 0,
  });
  const nextEpochCards = walk(nextEpoch, (el) => el.dataset.markdownCard === "true");
  assert.equal(nextEpochCards[0].dataset.view, "preview");
  assert.equal(nextEpochCards[1].dataset.view, "preview");
});

test("parent list item continuation after a nested list stays in the same list", () => {
  const { render } = createHarness();
  const markdown = [
    "- Parent",
    "    - Child",
    "  Parent continued",
    "  Second continuation line",
    "- Next",
  ].join("\n");
  const root = render(markdown);

  // One top-level <ul> with two <li> items: Parent and Next.
  assert.equal(root.children.length, 1);
  const ul = root.children[0];
  assert.equal(ul.tagName, "UL");
  assert.equal(ul.children.length, 2);

  const parentLi = ul.children[0];
  assert.equal(parentLi.tagName, "LI");
  const nestedUls = parentLi.children.filter((el) => el.tagName === "UL");
  assert.equal(nestedUls.length, 1);
  assert.equal(nestedUls[0].children.length, 1);
  assert.equal(nestedUls[0].children[0].textContent, "Child");

  const continuationPs = parentLi.children.filter((el) => el.tagName === "P");
  assert.equal(continuationPs.length, 1);
  assert.equal(continuationPs[0].textContent, "Parent continued\nSecond continuation line");

  const nextLi = ul.children[1];
  assert.equal(nextLi.tagName, "LI");
  assert.equal(nextLi.textContent, "Next");
});

test("non-markdown fences keep normal code block layout without a segment switch", () => {
  const { render } = createHarness();
  const root = render("```rust\nfn main() {}\n```\n\n```diff\n+added\n-removed\n```");
  assert.equal(walk(root, (el) => el.dataset.markdownCard === "true").length, 0);
  assert.equal(walk(root, (el) => el.className.includes("md-segment")).length, 0);
  const copyButtons = walk(root, (el) => el.tagName === "BUTTON");
  assert.deepEqual(copyButtons.map((b) => b.textContent), ["Copy code", "Copy code"]);
});

test("nested markdown fences stay plain code blocks to keep recursion bounded", () => {
  const { render } = createHarness();
  const text = "````markdown\n# Outer\n\n```markdown\n# Inner\n```\n````";
  const root = render(text, {
    entryId: 1,
    blockCounter: { count: 0 },
    markdownSourceBlocks: new Set(),
    depth: 0,
  });
  const mdCards = walk(root, (el) => el.dataset.markdownCard === "true");
  assert.equal(mdCards.length, 1);
  const previewPane = walk(mdCards[0], (el) => el.className.includes("md-preview"))[0];
  const innerPres = walk(previewPane, (el) => el.tagName === "PRE");
  assert.equal(innerPres.length, 1);
  assert.equal(innerPres[0].textContent, "# Inner");
});

test("markdown preview never emits anchor or image elements and handles unclosed streaming fences", () => {
  const { render } = createHarness();
  const text = [
    "```markdown",
    "# [Click](javascript:alert(1)) ![x](https://evil.test/p.png)",
    "<script>alert(1)</script>",
    "",
    "5. Starts at five",
    "6. Continues at six",
  ].join("\n");
  const root = render(text);
  assert.equal(walk(root, (el) => el.tagName === "A" || el.tagName === "IMG" || el.tagName === "SCRIPT").length, 0);
  const previewPane = walk(root, (el) => el.className.includes("md-preview"))[0];
  const ol = walk(previewPane, (el) => el.tagName === "OL")[0];
  assert.equal(ol.start, 5);
  assert.equal(ol.children.length, 2);
});

const agent = { directives: true, blockCounter: { count: 0 }, markdownSourceBlocks: new Set(), depth: 0 };

test("directive lines read as every other client reads them (shared fixture)", () => {
  const { context } = createHarness();
  const fixture = JSON.parse(
    readFileSync(
      new URL(
        "../ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/chat_directives.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
  for (const { line, directive } of fixture.lines) {
    assert.deepEqual(
      JSON.parse(JSON.stringify(context.matchDirective(line))),
      directive,
      JSON.stringify(line),
    );
  }
  for (const { line, end } of fixture.bubble_ends) {
    assert.equal(context.bubbleEnd(line), end, JSON.stringify(line));
  }
});

test("next lines and buttons follow the protocol's rules", () => {
  const { context } = createHarness();
  assert.equal(context.matchNextLine("::next Commit it"), "Commit it");
  assert.equal(context.matchNextLine("   ::next"), "");
  assert.equal(context.matchNextLine("::nextstep"), null);
  assert.equal(context.matchNextLine("    ::next indented"), null);
  const button = context.matchButton("::button[Open the PR](https://github.com/o/r/pull/1)");
  assert.equal(button.label, "Open the PR");
  assert.equal(button.url, "https://github.com/o/r/pull/1");
  assert.equal(button.expires, null);
  const expiring = context.matchButton("::button[Install](https://x.test/a){expires=2026-12-11T18:42:00Z}");
  assert.equal(expiring.expires, Date.UTC(2026, 11, 11, 18, 42));
  assert.equal(context.matchButton("::button[Install](https://x.test/a){other}"), null);
  assert.equal(context.matchButton("::button[](https://x.test)"), null);
  assert.equal(context.matchButton("::button[x](has space)"), null);
  assert.equal(context.matchButton(`::button[${"a".repeat(41)}](https://x.test)`), null);
});

test("an agent's reply draws bubbles, blocks, and buttons and hides its directive lines", () => {
  const { render } = createHarness();
  const root = render(
    [
      "Intro line",
      ":::loud",
      "Rotate the **key**.",
      ":::",
      ":::slam loud Second. :::",
      ":::ink",
      "Hidden until hovered. :::",
      ":::modal League: which kind?",
      "choices: Local | Keys | Both",
      "Pick one.",
      "::next not this",
      ":::",
      ":::progress Building",
      "percent: 40",
      "step: Linking",
      ":::",
      ":::runbook Release",
      "- [x] agent: Tag it",
      "- [ ] you: Approve",
      ":::",
      ":::oauth Sign in",
      "url: https://login.test/device",
      "code: ABCD-EFGH",
      ":::",
      "::button[Open the PR](https://x.test/1)",
      "",
      "::button[Old](https://x.test/2){expires=2000-01-01T00:00:00Z}",
      "::confetti",
      "::cue done",
      "::next Commit and open a PR",
    ].join("\n"),
    agent,
  );
  const text = root.textContent;
  assert.ok(!text.includes(":::") && !text.includes("::"), text);
  assert.ok(!text.includes("Commit and open a PR") && !text.includes("not this"));
  assert.ok(!text.includes("choices:") && !text.includes("ABCD") && !text.includes("login.test"));

  const bubbles = walk(root, (el) => el.dataset.bubble);
  assert.deepEqual(bubbles.map((b) => b.dataset.bubble), ["loud", "loud", "ink"]);
  assert.equal(bubbles[0].textContent, "Rotate the key.");
  assert.equal(walk(bubbles[0], (el) => el.tagName === "STRONG")[0].textContent, "key");
  assert.equal(bubbles[1].textContent, "Second.");
  assert.equal(bubbles[2].textContent, "Hidden until hovered.");
  assert.equal(bubbles[2].tabIndex, 0);

  const blocks = walk(root, (el) => el.dataset.interaction);
  assert.deepEqual(blocks.map((b) => b.dataset.interaction), ["modal", "progress", "runbook", "oauth"]);
  const modal = blocks[0];
  assert.equal(walk(modal, (el) => el.className === "interaction-title")[0].textContent, "League: which kind?");
  assert.deepEqual(
    walk(modal, (el) => el.className === "interaction-choice").map((c) => c.textContent),
    ["Local", "Keys", "Both"],
  );
  assert.ok(modal.textContent.includes("Pick one."));
  assert.equal(walk(blocks[1], (el) => el.className === "interaction-bar-fill")[0].style.width, "40%");
  assert.ok(blocks[1].textContent.includes("Linking"));
  const steps = walk(blocks[2], (el) => el.tagName === "LI");
  assert.deepEqual(steps.map((s) => s.dataset.done), ["true", "false"]);
  assert.equal(blocks[3].textContent, "Sign-inSign in");

  const buttons = walk(root, (el) => el.className === "action-button");
  assert.deepEqual(buttons.map((b) => b.textContent), ["Open the PR", "Old"]);
  assert.equal(buttons[0].dataset.primary, "true");
  assert.equal(buttons[1].dataset.expired, "true");
  assert.equal(walk(root, (el) => el.className === "action-buttons").length, 1);
});

test("an unclosed bubble runs to the end of a streaming message, and fences inside stay code", () => {
  const { render } = createHarness();
  const root = render(":::slam\n```\n:::\n```\nstill inside", agent);
  const bubble = walk(root, (el) => el.dataset.bubble === "slam")[0];
  assert.ok(bubble);
  assert.equal(walk(bubble, (el) => el.tagName === "CODE")[0].textContent, ":::");
  assert.ok(bubble.textContent.includes("still inside"));
});

test("a person's message and code previews keep directives as written", () => {
  const { render } = createHarness();
  const user = render(":::loud\nHi :big[there]\n:::\n::next x");
  assert.equal(walk(user, (el) => el.dataset.bubble).length, 0);
  assert.ok(user.textContent.includes(":::loud") && user.textContent.includes("::next x"));
  // Size spans still apply in a person's message.
  assert.equal(walk(user, (el) => el.className.includes("text-size-big"))[0].textContent, "there");
});

test("size spans nest, keep inline Markdown, end with their text, and skip URLs", () => {
  const { render } = createHarness();
  const root = render("Tests :huge[pass: :big[**214**] of [all](x)] and http://x:big[no]\n\nopen :small[to the end", agent);
  const huge = walk(root, (el) => el.className.includes("text-size-huge"))[0];
  assert.equal(huge.textContent, "pass: 214 of all");
  const big = walk(huge, (el) => el.className.includes("text-size-big"))[0];
  assert.equal(walk(big, (el) => el.tagName === "STRONG")[0].textContent, "214");
  assert.ok(root.textContent.includes("http://x:big[no]"));
  const small = walk(root, (el) => el.className.includes("text-size-small"))[0];
  assert.equal(small.textContent, "to the end");
  const deep = render(":big[".repeat(12) + "x", agent);
  assert.equal(walk(deep, (el) => el.className.includes("text-size")).length, 8);
});

test("a message plays at most eight bubbles and eight buttons", () => {
  const { render } = createHarness();
  const many = Array.from({ length: 10 }, (_, n) => `:::gentle B${n} :::`).join("\n");
  const root = render(many, agent);
  assert.equal(walk(root, (el) => el.dataset.bubble).length, 8);
  assert.ok(root.textContent.includes("B9"));
  const buttons = Array.from({ length: 10 }, (_, n) => `::button[L${n}](https://x.test/${n})`).join("\n");
  const row = render(buttons, agent);
  assert.equal(walk(row, (el) => el.className === "action-button").length, 8);
  assert.ok(row.textContent.includes("L9"));
});

test("nested sizes are multiples of the prose, not of their parent span", () => {
  const { render } = createHarness();
  const root = render(":giant[big :small[small]]", agent);
  const giant = walk(root, (el) => el.className.includes("text-size-giant"))[0];
  const small = walk(giant, (el) => el.className.includes("text-size-small"))[0];
  assert.equal(giant.style.fontSize, "3em");
  // 0.85 of the prose inside a 3x span.
  assert.equal(small.style.fontSize, "0.2833em");
  const stacked = render(":giant[".repeat(8) + "x", agent);
  const sizes = walk(stacked, (el) => el.className.includes("text-size")).map((el) => el.style.fontSize);
  assert.deepEqual(sizes, ["3em", "1em", "1em", "1em", "1em", "1em", "1em", "1em"]);
});

test("size marks inside bold, italic, and struck text are read; inline code stays literal", () => {
  const { render } = createHarness();
  const root = render("**Deploy :big[now]** *and :small[then]* ~~was :huge[old]~~ `:big[code]`", agent);
  const strong = walk(root, (el) => el.tagName === "STRONG")[0];
  assert.equal(walk(strong, (el) => el.className.includes("text-size-big"))[0].textContent, "now");
  const em = walk(root, (el) => el.tagName === "EM")[0];
  assert.equal(walk(em, (el) => el.className.includes("text-size-small"))[0].textContent, "then");
  const del = walk(root, (el) => el.tagName === "DEL")[0];
  assert.equal(walk(del, (el) => el.className.includes("text-size-huge"))[0].textContent, "old");
  assert.equal(walk(root, (el) => el.tagName === "CODE")[0].textContent, ":big[code]");
  assert.ok(!root.textContent.includes(":big[now]"));
});

test("indented and tilde fences keep directive lines as code", () => {
  const { render } = createHarness();
  for (const fence of ["~~~", "   ```", "  ~~~~"]) {
    const close = fence.trim();
    const root = render(`${fence}md\n::next keep me\n:::modal Example\n:::\n${close}\nafter`, agent);
    assert.equal(walk(root, (el) => el.dataset.interaction).length, 0, fence);
    const code = walk(root, (el) => el.tagName === "PRE");
    assert.ok(code.length >= 1, fence);
    assert.ok(root.textContent.includes("::next keep me"), fence);
    assert.ok(root.textContent.includes("after"), fence);
  }
  const bubble = render(":::slam\n~~~\n:::\n~~~\nstill inside", agent);
  assert.ok(walk(bubble, (el) => el.dataset.bubble === "slam")[0].textContent.includes("still inside"));
  // A backtick run with a backtick after it is inline code, not a fence.
  assert.equal(walk(render("```a` b```\n::next hidden", agent), (el) => el.tagName === "PRE").length, 0);
});

test("buttons past the eighth follow the row in written order", () => {
  const { render } = createHarness();
  const lines = Array.from({ length: 10 }, (_, n) => `::button[L${n}](https://x.test/${n})`).join("\n");
  const root = render(lines, agent);
  assert.equal(root.children[0].className, "action-buttons");
  assert.deepEqual(root.children.slice(1).map((el) => el.textContent), ["L8", "L9"]);
});

test("sign-in and secret fields never show, even after prose in the block", () => {
  const { render } = createHarness();
  const root = render(
    ":::oauth Sign in\nOpen the page.\nurl: https://login.test/x\ncode: ABCD\n:::\n:::secret Key\nPaste it.\nkey: NAME\ndest: env-file:.env\n:::",
    agent,
  );
  for (const hidden of ["login.test", "ABCD", "NAME", ".env"]) {
    assert.ok(!root.textContent.includes(hidden), hidden);
  }
  assert.ok(root.textContent.includes("Open the page.") && root.textContent.includes("Paste it."));
});

test("a fence closes only as the desktop closes one", () => {
  const { context } = createHarness();
  assert.equal(context.isFenceClose("```", 3), true);
  assert.equal(context.isFenceClose("   ````  ", 3), true);
  assert.equal(context.isFenceClose("    ```", 3), false);
  assert.equal(context.isFenceClose("```x", 3), false);
  assert.equal(context.isFenceClose("~~~", 3, "~"), true);
  assert.equal(context.isFenceClose("``", 3), false);
});
