// Delegate per document so menus, dialogs and detached sessions share one tooltip.
export function installTooltips(doc: Document) {
  const win = doc.defaultView!;
  const tip = doc.createElement("div");
  tip.className = "airhand-tooltip";
  tip.id = "airhand-tooltip";
  tip.setAttribute("role", "tooltip");
  if (typeof tip.showPopover === "function") tip.popover = "manual";
  let current: HTMLElement | null = null;
  let timer: number | undefined;
  let described = false;
  const observer = new MutationObserver(() => {
    if (!current?.isConnected || (current.dataset.tooltip ?? current.getAttribute("aria-label")) !== tip.textContent) hide();
  });

  function hide() {
    win.clearTimeout(timer);
    observer.disconnect();
    if (described && current?.getAttribute("aria-describedby") === tip.id)
      current.removeAttribute("aria-describedby");
    described = false;
    current = null;
    tip.remove();
  }

  function show(el: HTMLElement) {
    const text = el.dataset.tooltip ?? el.getAttribute("aria-label");
    if (!el.isConnected || !text || el.matches('[aria-expanded=true]')) return hide();
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height) return hide();
    tip.textContent = text;
    const container = el.closest("dialog[open]") ?? doc.fullscreenElement ?? doc.body;
    container.append(tip);
    tip.showPopover?.();
    const width = tip.offsetWidth, height = tip.offsetHeight;
    let left = r.left + (r.width-width)/2;
    let top = r.bottom+8;
    if (top+height > win.innerHeight-6) top = r.top-height-8;
    if (el.closest(".side-bar")) {
      left = r.left < win.innerWidth/2 ? r.right+8 : r.left-width-8;
      top = r.top+(r.height-height)/2;
    }
    tip.style.left = Math.round(Math.max(6,Math.min(left,win.innerWidth-width-6)))+"px";
    tip.style.top = Math.round(Math.max(6,Math.min(top,win.innerHeight-height-6)))+"px";
    if (!el.hasAttribute("aria-describedby") && text !== el.getAttribute("aria-label")) {
      described = true;
      el.setAttribute("aria-describedby",tip.id);
    }
    observer.observe(doc.body, {childList:true,subtree:true});
    observer.observe(el, {attributes:true,attributeFilter:["data-tooltip","aria-label"]});
  }

  const selector = '[data-tooltip], button[aria-label], [role=button][aria-label]';
  function target(e: Event) {
    const el = e.target as HTMLElement;
    const found = el.closest?.<HTMLElement>(selector);
    if (found && !found.hasAttribute("data-tooltip") && found.innerText?.trim()) return null;
    return found;
  }
  function enter(e: Event) {
    const el = target(e);
    if (el === current) return;
    hide();
    if (!el || (e.type === "focusin" && !el.matches(":focus-visible"))) return;
    current = el;
    timer = win.setTimeout(()=>show(el), e.type==="focusin" ? 120 : 360);
  }
  doc.addEventListener("pointerover", e=>{
    if (e.pointerType !== "touch" && !e.buttons) enter(e);
  }, true);
  doc.addEventListener("pointerout", e=>{
    if (current && (!(e.relatedTarget instanceof win.Node) || !current.contains(e.relatedTarget))) hide();
  }, true);
  doc.addEventListener("focusin",enter,true);
  for (const event of ["focusout","pointerdown","scroll","keydown","visibilitychange","fullscreenchange"])
    doc.addEventListener(event,hide,true);
  win.addEventListener("resize",hide);
  win.addEventListener("blur",hide);
  win.addEventListener("pagehide",hide);
}
