import type { ReactNode } from "react";

export function PrimaryButton(props: { children: ReactNode; onClick?: () => void; disabled?: boolean }) {
  return (
    <button
      onClick={props.onClick}
      disabled={props.disabled}
      className="w-full py-2.5 px-3 rounded-md bg-accent hover:bg-indigo-500 text-white font-semibold text-xs transition cursor-pointer"
    >
      {props.children}
    </button>
  );
}

export function SecondaryButton(props: { children: ReactNode; onClick?: () => void; disabled?: boolean; className?: string }) {
  return (
    <button
      onClick={props.onClick}
      disabled={props.disabled}
      className={`py-2 px-3 rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-200 font-medium text-xs transition cursor-pointer ${props.className ?? "w-full"}`}
    >
      {props.children}
    </button>
  );
}

export function ProgressBar({ label, pct }: { label: string; pct: number }) {
  return (
    <div className="space-y-1 pb-1">
      <div className="flex justify-between text-xs font-mono text-zinc-400">
        <span>{label}</span>
        <span>{Math.round(pct)}%</span>
      </div>
      <div className="w-full h-1.5 bg-zinc-800 rounded overflow-hidden">
        <div className="h-full bg-indigo-500 transition-all duration-150" style={{ width: `${pct}%` }} />
      </div>
    </div>
  );
}

export function SideRail({ children, footer }: { children: ReactNode; footer: ReactNode }) {
  return (
    <aside className="w-[300px] bg-panel border-l border-line flex flex-col shrink-0 min-h-0">
      <div className="flex-1 min-h-0 overflow-y-auto divide-y divide-line">{children}</div>
      <div className="p-4 border-t border-line space-y-2.5">{footer}</div>
    </aside>
  );
}

export function Slider(props: {
  label: string;
  value: number;
  display: string;
  min: number;
  max: number;
  step?: number;
  onChange: (v: number) => void;
  disabled?: boolean;
}) {
  return (
    <div>
      <div className="flex justify-between text-xs mb-1.5">
        <span className="text-zinc-300">{props.label}</span>
        <span className="font-mono text-zinc-200">{props.display}</span>
      </div>
      <input
        type="range"
        className="simple-slider"
        min={props.min}
        max={props.max}
        step={props.step ?? 1}
        value={props.value}
        disabled={props.disabled}
        onChange={(e) => props.onChange(Number(e.target.value))}
      />
    </div>
  );
}

export function Modal(props: { title: string; onClose: () => void; children: ReactNode }) {
  return (
    <div className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4" onClick={props.onClose}>
      <div
        className="w-full max-w-sm bg-panel border border-line rounded-lg p-4 shadow-2xl space-y-3.5"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between">
          <h3 className="text-sm font-semibold text-zinc-100">{props.title}</h3>
          <button onClick={props.onClose} className="text-zinc-500 hover:text-zinc-200 text-xs cursor-pointer">
            ✕
          </button>
        </div>
        {props.children}
      </div>
    </div>
  );
}

/** Empty state for views that start with "drop a file". */
export function DropZone(props: { hovering: boolean; title: string; hint: string; onChoose: () => void }) {
  return (
    <div
      className={`flex-1 m-4 rounded border border-dashed flex flex-col items-center justify-center gap-3 text-center ${
        props.hovering ? "border-indigo-400 bg-indigo-500/5" : "border-zinc-700"
      }`}
    >
      <div className="text-sm text-zinc-200 font-medium">{props.title}</div>
      <div className="text-xs text-zinc-500">{props.hint}</div>
      <button
        onClick={props.onChoose}
        className="mt-1 px-3 py-1.5 rounded-md bg-zinc-800 hover:bg-zinc-700 text-xs text-zinc-200 font-medium cursor-pointer"
      >
        Choose File
      </button>
    </div>
  );
}
