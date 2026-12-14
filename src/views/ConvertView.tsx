import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, errorText } from "../lib/api";
import { formatSize } from "../lib/format";
import { useFileDrop } from "../lib/useFileDrop";
import { useToast } from "../lib/toast";
import { PrimaryButton, SecondaryButton, SideRail } from "../components/ui";

interface QueueItem {
  id: string;
  path: string;
  name: string;
  kind: string;
  size: number;
  input: InputKind;
  status: "ready" | "converting" | "done" | "error";
  progress: number;
  output?: string;
  error?: string;
}

type InputKind = "video" | "audio" | "image";

// Which inputs each group accepts: videos convert to anything, audio to audio, pictures to pictures.
const GROUPS: { label: string; accepts: InputKind[]; formats: { value: string; label: string }[] }[] = [
  {
    label: "Video",
    accepts: ["video"],
    formats: [
      { value: "mp4", label: "MP4 (Video)" },
      { value: "mp4_fast", label: "MP4 (Fast, Same Quality)" },
      { value: "mp4_hevc", label: "MP4 H.265 (Smaller File)" },
      { value: "mov", label: "MOV (Editing Video)" },
      { value: "mov_alpha", label: "MOV (Transparent Background)" },
      { value: "webm", label: "WebM (Web Video)" },
      { value: "mkv", label: "MKV (Keeps Every Track)" },
      { value: "avi", label: "AVI (Older Players)" },
      { value: "gif", label: "GIF (Animated)" },
    ],
  },
  {
    label: "Audio",
    accepts: ["video", "audio"],
    formats: [
      { value: "mp3", label: "MP3 (Small Audio)" },
      { value: "wav", label: "WAV (Full Quality)" },
      { value: "m4a", label: "M4A (Apple / AAC)" },
      { value: "flac", label: "FLAC (Lossless, Smaller)" },
      { value: "ogg", label: "OGG" },
      { value: "opus", label: "OPUS (Voice)" },
      { value: "aiff", label: "AIFF (Apple Full Quality)" },
    ],
  },
  {
    label: "Image",
    accepts: ["image", "video"],
    formats: [
      { value: "png", label: "PNG" },
      { value: "jpg", label: "JPG" },
      { value: "webp", label: "WebP" },
      { value: "gif_still", label: "GIF" },
      { value: "bmp", label: "BMP" },
      { value: "tiff", label: "TIFF" },
      { value: "ico", label: "ICO (Icon)" },
    ],
  },
];

const SIZE_LIMITED = ["mp4", "mp4_fast", "mp4_hevc", "webm", "mp3", "m4a"];

const SIZE_LIMITS = [
  { value: 0, label: "Original Quality (No Limit)" },
  { value: 10, label: "Under 10 MB (Discord)" },
  { value: 25, label: "Under 25 MB" },
  { value: 50, label: "Under 50 MB" },
  { value: 100, label: "Under 100 MB" },
];

let nextId = 1;

export default function ConvertView({ active }: { active: boolean }) {
  const toast = useToast();
  const [items, setItems] = useState<QueueItem[]>([]);
  const [format, setFormat] = useState("mp4");
  const [limit, setLimit] = useState(0);
  const [running, setRunning] = useState(false);

  const limitApplies = SIZE_LIMITED.includes(format);
  const kinds = new Set(items.map((i) => i.input));
  const usable = (accepts: InputKind[]) => kinds.size === 0 || accepts.some((k) => kinds.has(k));

  // If the files in the list can't use the chosen format, switch to one they can.
  useEffect(() => {
    const group = GROUPS.find((g) => g.formats.some((f) => f.value === format));
    if (group && !usable(group.accepts)) {
      const first = GROUPS.find((g) => usable(g.accepts));
      if (first) setFormat(first.formats[0].value);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [items.length, [...kinds].join()]);

  useEffect(() => {
    const unProgress = listen<{ id: string; status: QueueItem["status"]; progress: number; output?: string; error?: string }>(
      "convert-progress",
      (e) => {
        const p = e.payload;
        setItems((list) =>
          list.map((it) =>
            it.id === p.id ? { ...it, status: p.status, progress: p.progress, output: p.output ?? it.output, error: p.error ?? undefined } : it,
          ),
        );
      },
    );
    const unDone = listen("convert-finished", () => setRunning(false));
    return () => {
      unProgress.then((f) => f());
      unDone.then((f) => f());
    };
  }, []);

  async function addPaths(paths: string[]) {
    for (const path of paths) {
      try {
        const info = await api.probe(path);
        setItems((list) =>
          list.some((x) => x.path === path)
            ? list
            : [
                ...list,
                {
                  id: String(nextId++),
                  path,
                  name: info.name,
                  kind: info.kind,
                  size: info.size,
                  input: info.isImage ? "image" : info.hasVideo ? "video" : "audio",
                  status: "ready",
                  progress: 0,
                },
              ],
        );
      } catch (e) {
        toast(`${path.split(/[\\/]/).pop()}: ${errorText(e)}`);
      }
    }
  }

  const hovering = useFileDrop(active && !running, addPaths);

  async function addFiles() {
    const picked = await open({ multiple: true, title: "Add files to convert" });
    if (!picked) return;
    addPaths(Array.isArray(picked) ? picked : [picked]);
  }

  async function run() {
    const jobs = items.filter((i) => i.status !== "converting").map((i) => ({ id: i.id, path: i.path }));
    if (!jobs.length) return;
    setItems((list) => list.map((i) => ({ ...i, status: "ready", progress: 0, error: undefined, output: undefined })));
    setRunning(true);
    try {
      await api.convert(jobs, format, limitApplies && limit ? limit : null);
    } catch (e) {
      setRunning(false);
      toast(errorText(e));
    }
  }

  const doneCount = items.filter((i) => i.status === "done").length;
  useEffect(() => {
    if (!running && doneCount > 0 && doneCount === items.length) {
      toast(`Converted ${doneCount} file${doneCount === 1 ? "" : "s"}`);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [running]);

  return (
    <main className="flex-1 flex min-h-0">
      <div className="flex-1 flex flex-col bg-base min-w-0">
        <div className="h-10 px-4 border-b border-line flex items-center justify-between bg-panel/60 shrink-0">
          <span className="text-xs font-medium text-zinc-300">Files to Convert</span>
          <div className="flex items-center gap-2">
            {items.length > 0 && !running && (
              <button onClick={() => setItems([])} className="px-2 py-1 text-xs text-zinc-500 hover:text-zinc-300 cursor-pointer">
                Clear
              </button>
            )}
            <button
              onClick={addFiles}
              disabled={running}
              className="px-3 py-1 rounded-md bg-zinc-800 hover:bg-zinc-700 text-xs text-zinc-200 font-medium cursor-pointer"
            >
              + Add File
            </button>
          </div>
        </div>

        <div className={`flex-1 overflow-auto ${hovering ? "bg-indigo-500/5 outline outline-1 -outline-offset-8 outline-dashed outline-indigo-400" : ""}`}>
          <table className="w-full text-left border-collapse">
            <thead>
              <tr className="border-b border-line text-[11px] text-zinc-500 bg-panel/30">
                <th className="py-2.5 px-4 font-medium">File Name</th>
                <th className="py-2.5 px-3 font-medium">Type</th>
                <th className="py-2.5 px-3 font-medium">Size</th>
                <th className="py-2.5 px-4 font-medium text-right">Status</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line text-xs">
              {items.map((f) => (
                <tr key={f.id} className="group hover:bg-zinc-900/50">
                  <td className="py-2.5 px-4 font-medium text-zinc-200 max-w-[360px] truncate" title={f.path}>
                    {f.name}
                  </td>
                  <td className="py-2.5 px-3 text-zinc-400">{f.kind}</td>
                  <td className="py-2.5 px-3 font-mono text-zinc-500">{formatSize(f.size)}</td>
                  <td className="py-2.5 px-4 text-right font-mono">
                    {f.status === "converting" && <span className="text-zinc-200">{Math.round(f.progress)}%</span>}
                    {f.status === "done" && (
                      <button
                        onClick={() => f.output && revealItemInDir(f.output)}
                        className="text-zinc-300 hover:text-white cursor-pointer"
                        title={f.output}
                      >
                        Done · Show
                      </button>
                    )}
                    {f.status === "error" && (
                      <span className="text-rose-400" title={f.error}>
                        Failed
                      </span>
                    )}
                    {f.status === "ready" && (
                      <span className="text-zinc-500">
                        Ready
                        {!running && (
                          <button
                            onClick={() => setItems((l) => l.filter((x) => x.id !== f.id))}
                            className="ml-3 text-zinc-600 hover:text-zinc-300 cursor-pointer"
                            title="Remove"
                          >
                            ✕
                          </button>
                        )}
                      </span>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {items.length === 0 && (
            <div className="p-10 text-center text-xs text-zinc-500">Drop files here or click + Add File.</div>
          )}
          {items.some((i) => i.status === "error") && (
            <div className="px-4 py-3 text-xs text-rose-300/80 space-y-1 border-t border-line">
              {items
                .filter((i) => i.status === "error")
                .map((i) => (
                  <div key={i.id} className="selectable">
                    {i.name}: {i.error}
                  </div>
                ))}
            </div>
          )}
        </div>
      </div>

      <SideRail
        footer={
          running ? (
            <SecondaryButton onClick={() => api.convertCancel()}>Cancel</SecondaryButton>
          ) : (
            <PrimaryButton onClick={run} disabled={items.length === 0}>
              Convert
            </PrimaryButton>
          )
        }
      >
        <div className="p-4 space-y-2.5">
          <label className="block text-xs font-medium text-zinc-300">Convert To</label>
          <select
            value={format}
            onChange={(e) => setFormat(e.target.value)}
            disabled={running}
            className="w-full bg-well border border-line rounded-md px-3 py-2 text-xs text-zinc-100 font-medium outline-none"
          >
            {GROUPS.map((g) => (
              <optgroup key={g.label} label={g.label}>
                {g.formats.map((f) => (
                  <option key={f.value} value={f.value} disabled={!usable(g.accepts)}>
                    {f.label}
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        </div>

        <div className="p-4 space-y-3">
          <div>
            <label className="block text-xs text-zinc-300 mb-1.5">File Size Limit</label>
            <select
              value={limitApplies ? limit : 0}
              onChange={(e) => setLimit(Number(e.target.value))}
              disabled={running || !limitApplies}
              className="w-full bg-well border border-line rounded-md px-3 py-2 text-xs text-zinc-200 outline-none disabled:opacity-50"
            >
              {SIZE_LIMITS.map((s) => (
                <option key={s.value} value={s.value}>
                  {s.label}
                </option>
              ))}
            </select>
          </div>
          <div className="text-xs text-zinc-500 leading-relaxed">
            Video, audio and pictures (including iPhone HEIC photos). New files are saved next to the originals.
          </div>
        </div>
      </SideRail>
    </main>
  );
}
