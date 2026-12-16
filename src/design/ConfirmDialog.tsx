import { useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { Button } from "./components";

/**
 * In-app stand-ins for `window.confirm` and `window.alert`, which the macOS
 * webview doesn't show: there `confirm` returns false at once, unseen.
 * `ConfirmDialog` is mounted once at the root; `ask` and `tell` open it.
 */
export interface Ask {
  title: string;
  lines?: string[];
  /** The go-ahead button. Without one, only OK is offered (an alert). */
  confirm?: string;
  danger?: boolean;
}

let open: (Ask & { done: (ok: boolean) => void }) | null = null;
const subs = new Set<() => void>();
const set = (next: typeof open) => {
  open?.done(false);
  open = next;
  subs.forEach((f) => f());
};

/** Resolves true when the person confirms, false on Cancel, Esc or a click outside. */
export const ask = (a: Ask) => new Promise<boolean>((resolve) => set({ ...a, done: resolve }));

/** Shows a message with only OK. */
export const tell = (title: string, lines?: string[]) => ask({ title, lines }).then(() => undefined);

const answer = (ok: boolean) => {
  const current = open;
  open = null;
  current?.done(ok);
  subs.forEach((f) => f());
};

export function ConfirmDialog() {
  const a = useSyncExternalStore((f) => (subs.add(f), () => void subs.delete(f)), () => open);
  const ref = useRef<HTMLDialogElement>(null);

  useLayoutEffect(() => {
    if (!a) return;
    const dialog = ref.current!;
    dialog.showModal();
    // Default to Cancel when pressing Return could destroy data.
    dialog.querySelector<HTMLButtonElement>(a.danger ? "button" : "button:last-child")?.focus();
    return () => dialog.close();
  }, [a]);

  if (!a) return null;
  return (
    <dialog ref={ref} className="confirm-backdrop" role="alertdialog" aria-label={a.title}
      aria-describedby={a.lines?.length ? "confirm-lines" : undefined}
      onCancel={() => answer(false)}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.repeat && e.key === "Enter") e.preventDefault();
      }}
      onMouseDown={(e) => { if (e.target === e.currentTarget) answer(false); }}>
      <div className="pj-dialog confirm-dialog">
        <p className="confirm-title">{a.title}</p>
        {!!a.lines?.length && (
          <ul className="confirm-lines" id="confirm-lines">
            {a.lines.map((l, i) => <li key={i}>{l}</li>)}
          </ul>
        )}
        <footer className="pj-dialog-actions">
          {a.confirm && <Button size="sm" onClick={() => answer(false)}>Cancel</Button>}
          <Button size="sm" variant={a.danger ? "danger" : "primary"} onClick={() => answer(true)}>{a.confirm ?? "OK"}</Button>
        </footer>
      </div>
    </dialog>
  );
}
