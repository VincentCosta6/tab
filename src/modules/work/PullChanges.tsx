import { createContext, lazy, Suspense, useContext, useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { parsePullUrl, type PullRef } from "../github/pullRefs";

const Workspace = lazy(() => import("../github/review/Workspace"));

export const ChatReview = createContext<((pull: PullRef) => void) | null>(null);

export function useReviewLink() {
  const open = useContext(ChatReview);
  return (url?: string | null, e?: { metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }) => {
    if (!open || e?.metaKey || e?.ctrlKey || e?.shiftKey) return false;
    const pull = parsePullUrl(url);
    if (!pull) return false;
    open(pull);
    return true;
  };
}

// A modal over the original thread preserves scroll, expanded replies and
// drafts. The native dialog also restores focus and blocks queue shortcuts.
export function PullChanges({ pull, sample = false, local, onBack, onMerged }: {
  pull: PullRef; sample?: boolean; local?: boolean; onBack: () => void; onMerged?: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return createPortal(
    <dialog ref={ref} className="rv-takeover chat-review" aria-label={`Changes in ${pull.repo} #${pull.number}`}
      onKeyDownCapture={e => {
        if (e.key === "Escape" && e.currentTarget.querySelector(".rv-modal-backdrop, .rv-menu, .rv-popover, [role=menu]")) e.preventDefault();
      }}
      onCancel={e => { e.preventDefault(); onBack(); }}>
      <Suspense fallback={<button className="btn btn-ghost btn-sm" onClick={onBack}>← Back to chat</button>}>
        <Workspace repo={pull.repo} number={pull.number} sample={sample} fromChat remote={!local} onBack={onBack} onMerged={onMerged} />
      </Suspense>
    </dialog>, document.body);
}
