export type Tab = "audio" | "captions" | "convert" | "pacing";

const TABS: { id: Tab; label: string }[] = [
  { id: "audio", label: "Audio & SFX" },
  { id: "captions", label: "Captions" },
  { id: "convert", label: "Convert" },
  { id: "pacing", label: "Cut Pauses" },
];

export function TopNav({ tab, onChange }: { tab: Tab; onChange: (t: Tab) => void }) {
  return (
    <nav className="flex items-center gap-1 bg-well border border-line rounded-md p-1">
      {TABS.map((t) => (
        <button
          key={t.id}
          onClick={() => onChange(t.id)}
          className={`px-3.5 py-1 rounded text-xs font-medium cursor-pointer ${
            tab === t.id ? "bg-zinc-800 text-white" : "text-zinc-400 hover:text-zinc-200"
          }`}
        >
          {t.label}
        </button>
      ))}
    </nav>
  );
}
