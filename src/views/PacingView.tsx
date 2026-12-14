import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { api, errorText, type PauseParams } from "../lib/api";
import { baseName, formatDuration, stemOf } from "../lib/format";
import { useFileDrop } from "../lib/useFileDrop";
import { useToast } from "../lib/toast";
import { DropZone, PrimaryButton, ProgressBar, SecondaryButton, SideRail, Slider } from "../components/ui";

interface Loaded {
  path: string;
  duration: number;
  hasVideo: boolean;
  envelope: number[];
}

const DB_FLOOR = -70;

function PauseWaveform(props: { envelope: number[]; duration: number; cuts: [number, number][]; threshold: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const { envelope, duration, cuts, threshold } = props;

  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const draw = () => {
      const rect = canvas.getBoundingClientRect();
      if (rect.width === 0) return;
      const dpr = window.devicePixelRatio || 1;
      canvas.width = rect.width * dpr;
      canvas.height = rect.height * dpr;
      const ctx = canvas.getContext("2d")!;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      const w = rect.width;
      const h = rect.height;
      ctx.clearRect(0, 0, w, h);

      const level = (db: number) => Math.max(0, Math.min(1, (db - DB_FLOOR) / -DB_FLOOR));

      // Shade every cut region.
      ctx.fillStyle = "rgba(244, 63, 94, 0.14)";
      for (const [a, b] of cuts) {
        ctx.fillRect((a / duration) * w, 0, Math.max(1, ((b - a) / duration) * w), h);
      }

      // One bar per pixel column, coloured by whether its time falls in a cut.
      const cols = Math.max(1, Math.floor(w / 2));
      const per = envelope.length / cols;
      const mid = h / 2;
      let ci = 0;
      for (let c = 0; c < cols; c++) {
        const s = Math.floor(c * per);
        const e = Math.max(s + 1, Math.floor((c + 1) * per));
        let peak = DB_FLOOR;
        for (let i = s; i < e && i < envelope.length; i++) peak = Math.max(peak, envelope[i]);
        const t = ((c + 0.5) / cols) * duration;
        while (ci < cuts.length && cuts[ci][1] < t) ci++;
        const isCut = ci < cuts.length && cuts[ci][0] <= t && t <= cuts[ci][1];
        const bh = Math.max(2, level(peak) * h * 0.85);
        ctx.fillStyle = isCut ? "#e11d48" : "#d4d4d8";
        ctx.fillRect(c * 2, mid - bh / 2, 1.5, bh);
      }

      const ty = (level(threshold) * h * 0.85) / 2;
      ctx.strokeStyle = "rgba(161, 161, 170, 0.45)";
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(0, mid - ty);
      ctx.lineTo(w, mid - ty);
      ctx.moveTo(0, mid + ty);
      ctx.lineTo(w, mid + ty);
      ctx.stroke();
      ctx.setLineDash([]);
    };
    draw();
    const ro = new ResizeObserver(draw);
    ro.observe(canvas);
    return () => ro.disconnect();
  }, [envelope, duration, cuts, threshold]);

  return <canvas ref={ref} className="w-full h-full block" />;
}

export default function PacingView({ active }: { active: boolean }) {
  const toast = useToast();
  const [file, setFile] = useState<Loaded | null>(null);
  const [analyzing, setAnalyzing] = useState<string | null>(null);
  const [threshold, setThreshold] = useState(-38);
  const [minPause, setMinPause] = useState(0.45);
  const [keepMs, setKeepMs] = useState(140);
  const [cuts, setCuts] = useState<[number, number][]>([]);
  const [kept, setKept] = useState<number | null>(null);
  const [flavor, setFlavor] = useState<"fcpxml" | "xmeml">("fcpxml");
  const [exporting, setExporting] = useState<number | null>(null);

  const params: PauseParams = { thresholdDb: threshold, minPause, keepSpace: keepMs / 1000 };

  async function load(path: string) {
    setAnalyzing(baseName(path));
    setFile(null);
    setCuts([]);
    setKept(null);
    try {
      const r = await api.pacingAnalyze(path);
      setFile({ path, ...r });
    } catch (e) {
      toast(errorText(e));
    } finally {
      setAnalyzing(null);
    }
  }

  const hovering = useFileDrop(active && !analyzing && exporting === null, (paths) => load(paths[0]));

  async function choose() {
    const p = await open({
      multiple: false,
      title: "Choose a recording",
      filters: [{ name: "Audio or video", extensions: ["wav", "mp3", "m4a", "aac", "flac", "ogg", "mp4", "mov", "mkv", "webm", "aif", "aiff"] }],
    });
    if (typeof p === "string") load(p);
  }

  useEffect(() => {
    if (!file) return;
    const id = window.setTimeout(() => {
      api
        .pacingDetect(file.path, params)
        .then((r) => {
          setCuts(r.cuts);
          setKept(r.keptDuration);
        })
        .catch((e) => toast(errorText(e)));
    }, 80);
    return () => window.clearTimeout(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [file, threshold, minPause, keepMs]);

  useEffect(() => {
    const un = listen<{ progress: number }>("pacing-export-progress", (e) => setExporting((x) => (x === null ? x : e.payload.progress)));
    return () => {
      un.then((f) => f());
    };
  }, []);

  async function exportTimeline() {
    if (!file) return;
    const ext = flavor === "fcpxml" ? "fcpxml" : "xml";
    const dest = await save({
      defaultPath: `${stemOf(file.path)} (pauses cut).${ext}`,
      filters: [{ name: flavor === "fcpxml" ? "FCPXML timeline" : "Premiere Pro XML", extensions: [ext] }],
    });
    if (!dest) return;
    try {
      await api.pacingExportTimeline(file.path, params, flavor, dest);
      toast(`Saved ${baseName(dest)}`);
    } catch (e) {
      toast(errorText(e));
    }
  }

  async function exportMedia() {
    if (!file) return;
    const ext = file.hasVideo ? "mp4" : "wav";
    const dest = await save({ defaultPath: `${stemOf(file.path)} (trimmed).${ext}`, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] });
    if (!dest) return;
    setExporting(0);
    try {
      await api.pacingExportMedia(file.path, params, dest);
      toast(`Saved ${baseName(dest)}`);
    } catch (e) {
      toast(errorText(e));
    } finally {
      setExporting(null);
    }
  }

  const saved = file && kept !== null ? Math.round((1 - kept / file.duration) * 100) : null;

  return (
    <main className="flex-1 flex min-h-0">
      <div className="flex-1 flex flex-col bg-base min-w-0">
        <div className="grid grid-cols-3 border-b border-line bg-panel/40 shrink-0 divide-x divide-line">
          <div className="px-4 py-3">
            <div className="text-xs text-zinc-500">Before</div>
            <div className="font-mono text-sm text-zinc-200 mt-0.5">{file ? formatDuration(file.duration) : "–"}</div>
          </div>
          <div className="px-4 py-3">
            <div className="text-xs text-zinc-500">After</div>
            <div className="font-mono text-sm text-zinc-100 mt-0.5">{kept !== null ? formatDuration(kept) : "–"}</div>
          </div>
          <div className="px-4 py-3">
            <div className="text-xs text-zinc-500">Time Saved</div>
            <div className="font-mono text-sm text-zinc-300 mt-0.5">{saved !== null ? `${saved}%` : "–"}</div>
          </div>
        </div>

        {!file ? (
          analyzing ? (
            <div className="flex-1 flex items-center justify-center text-xs text-zinc-400">Reading {analyzing}...</div>
          ) : (
            <DropZone
              hovering={hovering}
              title="Drop a podcast or long recording"
              hint="Audio or video. Nothing is changed in the original file."
              onChoose={choose}
            />
          )
        ) : (
          <div className="flex-1 p-4 flex flex-col min-h-0">
            <div className="flex items-center justify-between mb-2 text-xs gap-4">
              <div className="flex items-center gap-3 min-w-0">
                <span className="text-zinc-300 font-medium truncate">{baseName(file.path)}</span>
                <button onClick={choose} className="text-zinc-500 hover:text-zinc-300 cursor-pointer shrink-0">
                  Change
                </button>
              </div>
              <div className="flex items-center gap-4 text-zinc-400 shrink-0">
                <span className="flex items-center gap-1.5">
                  <span className="w-2.5 h-2.5 rounded-sm bg-zinc-300 inline-block" /> Voice
                </span>
                <span className="flex items-center gap-1.5">
                  <span className="w-2.5 h-2.5 rounded-sm bg-rose-500/70 inline-block" /> Cut Pause
                </span>
              </div>
            </div>
            <div className={`relative flex-1 w-full min-h-[240px] bg-well border rounded overflow-hidden ${hovering ? "border-indigo-400" : "border-line"}`}>
              <PauseWaveform envelope={file.envelope} duration={file.duration} cuts={cuts} threshold={threshold} />
            </div>
            <div className="mt-2 text-[11px] font-mono text-zinc-500">{cuts.length} pauses cut</div>
          </div>
        )}
      </div>

      <SideRail
        footer={
          <>
            {exporting !== null && <ProgressBar label="Saving..." pct={exporting} />}
            <PrimaryButton onClick={exportTimeline} disabled={!file || exporting !== null}>
              Export Editor Timeline (.{flavor === "fcpxml" ? "fcpxml" : "xml"})
            </PrimaryButton>
            <SecondaryButton onClick={exportMedia} disabled={!file || exporting !== null}>
              Export Trimmed {file && !file.hasVideo ? "Audio (.wav)" : "Video (.mp4)"}
            </SecondaryButton>
          </>
        }
      >
        <div className="p-4 space-y-4">
          <Slider label="Quietness Level" value={threshold} display={`${threshold} dB`} min={-60} max={-15} onChange={setThreshold} />
          <Slider
            label="Shortest Pause to Cut"
            value={Math.round(minPause * 100)}
            display={`${minPause.toFixed(2)} s`}
            min={15}
            max={200}
            onChange={(v) => setMinPause(v / 100)}
          />
          <Slider label="Keep Breath Space" value={keepMs} display={`${keepMs} ms`} min={0} max={300} step={10} onChange={setKeepMs} />
        </div>

        <div className="p-4 space-y-2.5">
          <label className="block text-xs text-zinc-300">Timeline For</label>
          <select
            value={flavor}
            onChange={(e) => setFlavor(e.target.value as "fcpxml" | "xmeml")}
            className="w-full bg-well border border-line rounded-md px-3 py-2 text-xs text-zinc-200 outline-none"
          >
            <option value="fcpxml">DaVinci Resolve / Final Cut (.fcpxml)</option>
            <option value="xmeml">Premiere Pro (.xml)</option>
          </select>
          <div className="text-xs text-zinc-500 leading-relaxed">
            The timeline file points at your original recording, so you can adjust or undo any cut inside your editor.
          </div>
        </div>
      </SideRail>
    </main>
  );
}
