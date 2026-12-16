import { useState } from "react";
import { cx } from "../../design/components";
import { Icon } from "../../design/icons";
import type { QueueItem } from "../../lib/types";
import { ContextChip } from "./ContextCards";
import { ContextRail, useContextEntries } from "./ContextRail";

/** Items dock the navigator next to the chat. The review workspace hosts
 * the same navigator below its toolbar. */
export function ContextDrawer({ item, onSelect, left, right, rail }: {
  item: QueueItem; onSelect: (id: string) => void; left?: React.ReactNode; right?: React.ReactNode;
  rail?: { open: boolean; toggle: () => void };
}) {
  const [expanded, setExpanded] = useState(false);
  const open = rail ? rail.open : expanded;
  const toggle = rail?.toggle ?? (() => setExpanded(v => !v));
  const { attached, found, related } = useContextEntries(item);
  const count = found.length + related.length;
  return (
    <div className={cx("ctx", open && "open")}>
      <div className={cx("pane-toolbar", rail && "item-navigation")}>
        <div className="pane-toolbar-left">{left}</div>
        <div className="pane-toolbar-right">
          {right}
          {!rail && !open && attached.length > 0 && (
            <div className="ctx-pills">
              {attached.slice(0, 2).map(e => <ContextChip key={e.id} entry={e} onSelect={onSelect} />)}
            </div>
          )}
          <button className={cx("ctx-toggle", open && "active")} onClick={toggle} aria-expanded={open}
            aria-label="Context" title={`Context${rail ? " (C)" : ""} · ${attached.length} attached · ${count} suggested`}>
            <Icon name={rail ? "panel-right" : "graph"} size={14} />
            <span className="context-label">Context</span>
            {attached.length > 0 && <span className="ctx-count">{attached.length}</span>}
            {!attached.length && count > 0 && <span className="ctx-count fresh">+{count}</span>}
          </button>
        </div>
      </div>
      {!rail && open && <ContextRail item={item} onSelect={onSelect} onClose={toggle} inline />}
    </div>
  );
}
