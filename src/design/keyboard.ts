// Nonmodal helpers (e.g. the browser login offer) can coexist with the queue.
export function modalOpen() {
  return !!document.querySelector('dialog[open], [role="alertdialog"], [role="dialog"]:not(.done-offer, .blogins), .onboarding-backdrop');
}

export function editing(target: EventTarget | null) {
  return target instanceof HTMLElement && (target.isContentEditable || target.matches("input, textarea, select"));
}

/** Give the app's custom menus and tab strips the usual arrow-key behavior.
 * Run after component handlers and before window-level queue shortcuts. */
export function navigateControls(e: KeyboardEvent) {
  if (e.defaultPrevented || e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
  const target = e.target;
  if (!(target instanceof HTMLElement)) return;
  const menu = target.closest('[role="menu"]') ?? Array.from(document.querySelectorAll<HTMLElement>('[role="menu"]'))
    .find((el) => el.getClientRects().length && !el.closest("[inert]"));
  if (menu && e.key === "Escape" && menu.contains(target)) {
    menu.parentElement?.querySelector<HTMLElement>('button[aria-expanded="true"]')?.focus();
    return; // Let the owner dismiss its menu.
  }
  const tabs = target.closest('[role="tab"]')?.closest('[role="tablist"]');
  if (!menu && !tabs) return;
  const field = editing(target);
  if (field && !menu?.contains(target)) return;
  const next = e.key === (menu ? "ArrowDown" : "ArrowRight");
  const prev = e.key === (menu ? "ArrowUp" : "ArrowLeft");
  if (!next && !prev && (field || !["Home", "End"].includes(e.key))) return;
  const buttons = Array.from((menu ?? tabs!).querySelectorAll<HTMLButtonElement>(menu ? "button:enabled" : 'button[role="tab"]:enabled'))
    .filter((el) => el.getClientRects().length);
  if (!buttons.length) return;
  e.preventDefault();
  const i = buttons.findIndex((el) => el === target);
  const last = buttons.length - 1;
  const index = next ? (i + 1) % buttons.length : prev ? (i <= 0 ? last : i - 1) : e.key === "Home" ? 0 : last;
  buttons[index].focus();
  if (!menu) buttons[index].click();
}
