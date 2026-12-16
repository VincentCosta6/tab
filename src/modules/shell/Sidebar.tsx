import { createContext, useContext, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

// Modules own the state of their lists, even when the sidebar is hidden.
export const SidebarSlot = createContext<HTMLElement | null>(null);

export function SidebarContent({ children }: { children: ReactNode }) {
  const slot = useContext(SidebarSlot);
  return slot && createPortal(children, slot);
}

const widthKey = "tab.queueWidth";
const defaultWidth = 354;
const min = 292;
const max = 640;

export function useQueueWidth() {
  return useState(() => {
    try { return Math.max(min, Math.min(max, Number(localStorage.getItem(widthKey)) || defaultWidth)); }
    catch { return defaultWidth; }
  });
}

export function SidebarGrip({ value, onResize }: { value: number; onResize: (width: number) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const offset = useRef(0);
  const width = () => ref.current!.parentElement!.offsetWidth;
  const resize = (value: number, save = true) => {
    const next = Math.round(Math.max(min, Math.min(max, window.innerWidth - 490, value)));
    // Drag the grid directly so a pointer move doesn't rerender the transcript.
    ref.current?.closest<HTMLElement>(".shell")?.style.setProperty("--queue-width", `${next}px`);
    if (!save) return;
    onResize(next);
    try { localStorage.setItem(widthKey, String(next)); } catch { /* session only */ }
  };
  return (
    <div ref={ref} className="queue-resize" role="separator" aria-label="Queue width" aria-orientation="vertical"
      aria-valuenow={value} aria-valuemin={min} aria-valuemax={max} aria-valuetext={`${value} pixels`}
      tabIndex={0} title="Drag to resize. Double-click to reset."
      onDoubleClick={() => resize(defaultWidth)}
      onKeyDown={(e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          resize(width() + (e.key === "ArrowLeft" ? -12 : 12));
        } else if (e.key === "Enter") resize(defaultWidth);
      }}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        offset.current = e.clientX - width();
        e.currentTarget.setPointerCapture(e.pointerId);
      }}
      onPointerMove={(e) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) resize(e.clientX - offset.current, false);
      }}
      onPointerCancel={() => resize(value, false)}
      onPointerUp={(e) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) resize(e.clientX - offset.current);
      }}
    />
  );
}

// A toolbar/menu action may first have to mount Work.
export const WorkAction = createContext<{ type: "new" | "search"; handled: () => void } | null>(null);
