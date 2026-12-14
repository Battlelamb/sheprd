// Runs only in a dedicated WKContentWorld in the main frame.
// Data is supplied by the native host. No page API or message handler.
(request => {
  const { origin, frame, action } = request;
  const key = "__sheprdLiveFrame";
  const input = "__sheprdLiveInput";
  if (location.origin !== origin || window.top !== window || document.readyState === "loading")
    return "ended";

  // Fail closed around common private fields, embedded browsing contexts
  // and payment/sign-in challenges. Do not inspect or return field values.
  const sensitive = 'iframe,frame,object,embed,input[type=password i],input[type=file i],[autocomplete*="password" i],[autocomplete*="cc-" i],[autocomplete*="one-time-code" i]';
  // Selectors and mutation observers stop at shadow boundaries. Walk each
  // accessible root, including nested components, on both sides of capture and
  // before dispatch. Bound the walk and refuse pages we cannot inspect.
  const roots = [document];
  const elements = [];
  const shadow = Object.getOwnPropertyDescriptor(Element.prototype, "shadowRoot").get;
  for (const root of roots) {
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    for (let el; (el = walk.nextNode());) {
      if (elements.length >= 20000 || Element.prototype.matches.call(el, sensitive))
        return "private";
      elements.push(el);
      const child = shadow.call(el);
      if (child) roots.push(child);
    }
  }
  let focus = document.activeElement;
  while (focus && shadow.call(focus)?.activeElement) focus = shadow.call(focus).activeElement;

  // CSS transforms, stylesheet edits and nested scrolling can all move a
  // control without a DOM mutation. Compare the whole layout, including
  // potential occluders, synchronously with hit testing.
  const bounds = el => {
    const r = Element.prototype.getBoundingClientRect.call(el);
    return [r.x, r.y, r.width, r.height, el.scrollLeft, el.scrollTop];
  };
  if (action.kind === "stamp") {
    globalThis[key]?.observer.disconnect();
    const state = {
      frame, href: location.href, scrollX, scrollY, innerWidth, innerHeight,
      focus, roots, elements, layout: elements.map(bounds), time: performance.now(), changed: false,
    };
    state.observer = new MutationObserver(() => { state.changed = true; });
    for (const root of roots)
      state.observer.observe(root, { subtree: true, attributes: true, childList: true, characterData: true });
    globalThis[key] = state;
    setTimeout(() => {
      if (globalThis[key] === state) {
        state.observer.disconnect();
        delete globalThis[key];
      }
    }, 2100);
    return "ok";
  }
  const last = globalThis[key];
  if (!last || last.frame !== frame || last.href !== location.href ||
      last.innerWidth !== innerWidth || last.innerHeight !== innerHeight ||
      last.scrollX !== scrollX || last.scrollY !== scrollY ||
      performance.now() - last.time > 2000)
    return "stale";
  if (last.changed || last.focus !== focus || last.roots.length !== roots.length ||
      roots.some((root, i) => root !== last.roots[i])) return "stale";
  if (action.kind === "check") return "ok";
  last.observer.disconnect();
  delete globalThis[key];

  const editable = el => el instanceof HTMLTextAreaElement ||
    (el instanceof HTMLInputElement && ["text", "search"].includes(el.type));
  switch (action.kind) {
    case "tap": {
      if (elements.length !== last.elements.length || elements.some((item, i) =>
          item !== last.elements[i] || bounds(item).some((value, k) => value !== last.layout[i][k])))
        return "stale";
      const el = document.elementFromPoint(action.x * innerWidth / 10000, action.y * innerHeight / 10000);
      if (!(el instanceof HTMLElement) || (shadow.call(el) && !editable(el)) || el.closest("a[target],a[download],input[type=file],select"))
        return "unsupported";
      const link = el.closest("a[href]");
      if (link && (!["http:", "https:"].includes(link.protocol) || link.username || link.password))
        return "unsupported";
      const button = el.closest("button,input");
      if (button?.form && ["submit", "image"].includes(button.type)) {
        const target = button.hasAttribute("formaction") ? button.formAction : button.form.action;
        if (button.formTarget || button.form.target || !/^https?:/i.test(target)) return "unsupported";
      }
      delete globalThis[input];
      if (editable(el)) {
        el.focus();
        if (document.activeElement === el && action.grant)
          globalThis[input] = { element: new WeakRef(el), grant: action.grant };
      } else el.click();
      break;
    }
    case "scroll": window.scrollBy({ top: action.dy, behavior: "instant" }); break;
    case "insert":
      if (!action.grant || globalThis[input]?.grant !== action.grant ||
          globalThis[input].element.deref() !== last.focus) return "stale";
      if (!editable(last.focus) || last.focus.readOnly || last.focus.disabled ||
          !document.execCommand("insertText", false, action.text)) return "unsupported";
      break;
    case "back": history.back(); break;
    case "forward": history.forward(); break;
    case "reload": location.reload(); break;
    case "navigate": {
      const target = new URL(action.url);
      if (target.origin !== origin || target.username || target.password) return "unsupported";
      location.assign(target.href);
      break;
    }
    default: return "unsupported";
  }
  return "ok";
})
