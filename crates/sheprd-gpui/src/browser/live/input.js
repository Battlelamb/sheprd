// Runs only in WKContentWorld.defaultClientWorld in the main frame.
// Data is supplied by the native host. No page API or message handler.
(request => {
  const { origin, frame, action } = request;
  const key = "__sheprdLiveFrame";
  const input = "__sheprdLiveInput";
  if (location.origin !== origin || window.top !== window || document.readyState === "loading")
    return "ended";

  // Fail closed around common private fields, embedded browsing contexts
  // and payment/sign-in challenges. Do not inspect or return field values.
  if (document.querySelector('iframe,frame,object,embed,input[type=password i],input[type=file i],input[autocomplete*="password" i],input[autocomplete*="cc-" i],input[autocomplete*="one-time-code" i]'))
    return "private";
  if (action.kind === "stamp") {
    globalThis[key]?.observer.disconnect();
    const state = {
      frame, href: location.href, scrollX, scrollY, innerWidth, innerHeight,
      focus: document.activeElement, time: performance.now(), changed: false,
    };
    state.observer = new MutationObserver(() => { state.changed = true; });
    state.observer.observe(document, { subtree: true, attributes: true, childList: true, characterData: true });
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
  if (action.kind === "check") return last.changed ? "stale" : "ok";
  last.observer.disconnect();
  delete globalThis[key];
  if (last.changed || last.focus !== document.activeElement) return "stale";

  const editable = el => el instanceof HTMLTextAreaElement ||
    (el instanceof HTMLInputElement && ["text", "search"].includes(el.type));
  switch (action.kind) {
    case "tap": {
      const el = document.elementFromPoint(action.x * innerWidth / 10000, action.y * innerHeight / 10000);
      if (!(el instanceof HTMLElement) || el.closest("a[target],a[download],input[type=file],select"))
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
