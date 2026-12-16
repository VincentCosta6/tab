import { useLayoutEffect, useRef, useState } from "react";
import { SourceGlyph } from "../../design/brands";
import { Icon } from "../../design/icons";
import { useApp } from "../../lib/app-context";
import { useItems } from "../../lib/hooks";
import { openItem } from "../../lib/links";

export interface Command {
  id: string;
  label: string;
  icon: string;
  shortcut?: string;
  run: () => void;
}

export function CommandPalette({ commands, close }: { commands: Command[]; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const { kind } = useApp();
  const { data: items = [] } = useItems("open", "");
  const words = query.toLowerCase().trim().split(/\s+/);
  const matches = (text: string) => words.every((word) => text.toLowerCase().includes(word));
  const actions = commands.filter((c) => matches(c.label));
  const work = items.filter((i) => matches([i.title, i.actor, i.context, i.source].join(" "))).slice(0, 30);
  const count = actions.length + work.length;
  const current = Math.min(index, count - 1);

  useLayoutEffect(() => {
    const el = dialog.current!;
    el.showModal();
    el.querySelector("input")?.focus();
    return () => el.close();
  }, []);
  useLayoutEffect(() => {
    dialog.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [current, query]);

  const choose = (i: number) => {
    if (i < 0) return;
    // Let the system restore focus before a command focuses its own field.
    dialog.current?.close();
    close();
    if (actions[i]) actions[i].run();
    else openItem(work[i - actions.length].id);
  };
  const option = (i: number) => ({
    id: `command-${i}`, role: "option", "aria-selected": current === i,
    onMouseMove: () => setIndex(i), onClick: () => choose(i),
  });
  return (
    <dialog className="palette" ref={dialog} aria-label="Command palette" onCancel={close}
      onMouseDown={(e) => { if (e.target === e.currentTarget) close(); }}
      onKeyDown={(e) => {
        if (e.metaKey || e.ctrlKey) return;
        e.stopPropagation();
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Enter") {
          e.preventDefault();
          choose(current);
        } else if (count && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
          e.preventDefault();
          setIndex((current + count + (e.key === "ArrowDown" ? 1 : -1)) % count);
        }
      }}>
      <div className="palette-search">
        <Icon name="search" size={18} />
        <input role="combobox" aria-controls="commands" aria-expanded aria-label="Search commands and open work"
          aria-activedescendant={current >= 0 ? `command-${current}` : undefined}
          placeholder="Search commands and open work" spellCheck={false}
          value={query} onChange={(e) => { setQuery(e.target.value); setIndex(0); }} />
        <kbd>esc</kbd>
      </div>
      <div id="commands" role="listbox" className="palette-list" aria-label="Results">
        {actions.map((c, i) => (
          <div key={c.id} {...option(i)}><Icon name={c.icon} /><span>{c.label}</span>{c.shortcut && <kbd>{c.shortcut}</kbd>}</div>
        ))}
        {work.length > 0 && <div className="palette-label">Open work</div>}
        {work.map((item, i) => (
          <div key={item.id} {...option(actions.length + i)}>
            <SourceGlyph kind={item.kind} source={item.source} icon={kind(item.kind).icon} size={20} />
            <span>{item.title}</span>
          </div>
        ))}
        {!count && <div className="palette-empty">No matching commands or work</div>}
      </div>
    </dialog>
  );
}
