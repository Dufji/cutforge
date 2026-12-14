import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, errorText, type FileInfo, type Word } from "../lib/api";
import { activeAt, chunkWords, motionTiming } from "../lib/captions";
import { baseName, formatTimecode, stemOf } from "../lib/format";
import { useFileDrop } from "../lib/useFileDrop";
import { useToast } from "../lib/toast";
import { DropZone, PrimaryButton, ProgressBar, SecondaryButton, SideRail } from "../components/ui";

interface Speaker {
  name: string;
  color: string;
  mcUser: string;
  headPath?: string;
  headError?: string;
}

const PALETTE = ["#38BDF8", "#F472B6", "#FACC15", "#4ADE80", "#FB923C", "#A78BFA"];
const SWATCHES: string[][] = [
  ["#38BDF8", "#FACC15", "#4ADE80", "#F472B6"],
  ["#F472B6", "#4ADE80", "#FB923C", "#A78BFA"],
  ["#FACC15", "#38BDF8", "#FB923C", "#4ADE80"],
  ["#A78BFA", "#F472B6", "#38BDF8", "#FACC15"],
];

const newSpeaker = (i: number): Speaker => ({ name: `Speaker ${i + 1}`, color: PALETTE[i % PALETTE.length], mcUser: "" });

function outlineShadow(r: number, drop: number) {
  const steps = 16;
  const parts: string[] = [];
  for (let i = 0; i < steps; i++) {
    const a = (i / steps) * Math.PI * 2;
    parts.push(`${(Math.cos(a) * r).toFixed(2)}px ${(Math.sin(a) * r).toFixed(2)}px 0 #000`);
  }
  parts.push(`0 ${drop.toFixed(1)}px ${(r * 0.6).toFixed(1)}px rgba(0,0,0,0.55)`);
  return parts.join(", ");
}

function HeadImage({ speaker, size }: { speaker?: Speaker; size: number }) {
  if (speaker?.headPath) {
    return <img src={convertFileSrc(speaker.headPath)} width={size} height={size} className="pixel-avatar rounded-sm shrink-0" alt="" draggable={false} />;
  }
  return <span className="rounded-sm bg-zinc-800 shrink-0 inline-block" style={{ width: size, height: size }} />;
}

export default function CaptionsView({ active }: { active: boolean }) {
  const toast = useToast();
  const [file, setFile] = useState<FileInfo | null>(null);
  const [mediaFailed, setMediaFailed] = useState(false);
  const [engine, setEngine] = useState<{ engine: string | null; model: string | null }>({ engine: null, model: null });
  const [words, setWords] = useState<Word[]>([]);
  const [speakers, setSpeakers] = useState<Speaker[]>([newSpeaker(0), newSpeaker(1)]);
  const [motion, setMotion] = useState<"pop" | "slide" | "none">("pop");
  const [smoothness, setSmoothness] = useState(65);
  const [uppercase, setUppercase] = useState(false);
  const [showHeads, setShowHeads] = useState(true);
  const [bgMode, setBgMode] = useState<"video" | "alpha">("video");
  const [vertical, setVertical] = useState(false);
  const [t, setT] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [transcribing, setTranscribing] = useState<number | null>(null);
  const [exporting, setExporting] = useState<number | null>(null);
  const [selection, setSelection] = useState<[number, number] | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const [stageBox, setStageBox] = useState({ w: 640, h: 400 });

  const mediaRef = useRef<HTMLVideoElement>(null);
  const stageWrap = useRef<HTMLDivElement>(null);
  const rafRef = useRef(0);
  const anchor = useRef<number | null>(null);
  const pillRefs = useRef<(HTMLElement | null)[]>([]);

  const refreshEngine = useCallback(() => {
    api.captionsEngine().then(setEngine).catch(() => {});
  }, []);
  useEffect(refreshEngine, [refreshEngine]);

  useEffect(() => {
    const a = listen<{ progress: number }>("transcribe-progress", (e) => setTranscribing((x) => (x === null ? x : e.payload.progress)));
    const b = listen<{ progress: number }>("caption-export-progress", (e) => setExporting((x) => (x === null ? x : e.payload.progress)));
    return () => {
      a.then((f) => f());
      b.then((f) => f());
    };
  }, []);

  // Measure the preview area so the stage keeps the video's shape.
  useEffect(() => {
    const el = stageWrap.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setStageBox({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  }, [file]);

  async function load(path: string) {
    try {
      const info = await api.probe(path);
      if (!info.hasAudio) {
        toast("This file has no audio to caption.");
        return;
      }
      await api.allowMedia(path);
      pause();
      setFile(info);
      setMediaFailed(false);
      setWords([]);
      setSelection(null);
      setT(0);
      if (info.hasVideo) setVertical(info.height > info.width);
    } catch (e) {
      toast(errorText(e));
    }
  }

  const hovering = useFileDrop(active && transcribing === null && exporting === null, (p) => load(p[0]));

  async function choose() {
    const p = await open({ multiple: false, title: "Choose a video or audio file" });
    if (typeof p === "string") load(p);
  }

  async function chooseModel() {
    const p = await open({ multiple: false, title: "Choose a whisper.cpp model (ggml-*.bin)", filters: [{ name: "Model", extensions: ["bin"] }] });
    if (typeof p !== "string") return;
    try {
      await api.setWhisperModel(p);
      refreshEngine();
    } catch (e) {
      toast(errorText(e));
    }
  }

  async function runTranscribe() {
    if (!file) return;
    pause();
    setTranscribing(0);
    try {
      const w = await api.transcribe(file.path);
      setWords(w);
      setSelection(null);
      if (!w.length) toast("No speech found in this file.");
    } catch (e) {
      toast(errorText(e));
    } finally {
      setTranscribing(null);
    }
  }

  // ---- Playback clock -------------------------------------------------------
  const duration = file?.duration ?? 0;
  const clockStart = useRef<{ wall: number; media: number } | null>(null);

  const pause = useCallback(() => {
    mediaRef.current?.pause();
    cancelAnimationFrame(rafRef.current);
    clockStart.current = null;
    setPlaying(false);
  }, []);

  function play() {
    if (!file) return;
    const m = mediaRef.current;
    let from = t >= duration - 0.05 ? 0 : t;
    setPlaying(true);
    if (m && !mediaFailed) {
      m.currentTime = from;
      m.play().catch(() => setMediaFailed(true));
    }
    clockStart.current = { wall: performance.now(), media: from };
    const tick = () => {
      let now: number;
      if (mediaRef.current && !mediaFailed && !mediaRef.current.paused) now = mediaRef.current.currentTime;
      else {
        const c = clockStart.current;
        now = c ? c.media + (performance.now() - c.wall) / 1000 : from;
      }
      from = now;
      if (now >= duration) {
        setT(duration);
        pause();
        return;
      }
      setT(now);
      rafRef.current = requestAnimationFrame(tick);
    };
    rafRef.current = requestAnimationFrame(tick);
  }

  function seek(time: number) {
    const v = Math.max(0, Math.min(duration, time));
    setT(v);
    if (mediaRef.current && !mediaFailed) mediaRef.current.currentTime = v;
    if (clockStart.current) clockStart.current = { wall: performance.now(), media: v };
  }

  useEffect(() => {
    if (!active) pause();
  }, [active, pause]);

  // ---- Captions state at time t --------------------------------------------
  const chunks = useMemo(() => chunkWords(words), [words]);
  const shown = useMemo(() => activeAt(words, chunks, t), [words, chunks, t]);
  const currentIndex = shown?.current ?? null;

  useEffect(() => {
    if (playing && currentIndex !== null) pillRefs.current[currentIndex]?.scrollIntoView({ block: "nearest" });
  }, [playing, currentIndex]);

  // ---- Minecraft heads -------------------------------------------------------
  const headKey = speakers.map((s) => s.mcUser.trim().toLowerCase()).join("|");
  useEffect(() => {
    const id = window.setTimeout(() => {
      speakers.forEach((s, i) => {
        const name = s.mcUser.trim();
        if (!name) {
          if (s.headPath || s.headError) updateSpeaker(i, { headPath: undefined, headError: undefined });
          return;
        }
        api
          .mcHead(name)
          .then((p) => updateSpeaker(i, { headPath: p, headError: undefined }))
          .catch((e) => updateSpeaker(i, { headPath: undefined, headError: errorText(e) }));
      });
    }, 600);
    return () => window.clearTimeout(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [headKey]);

  function updateSpeaker(i: number, patch: Partial<Speaker>) {
    setSpeakers((list) => list.map((s, k) => (k === i ? { ...s, ...patch } : s)));
  }

  const usedSpeakers = useMemo(() => new Set(words.map((w) => w.speaker)), [words]);

  // ---- Transcript editing ------------------------------------------------------
  function onPillClick(i: number, e: React.MouseEvent) {
    if (e.shiftKey && anchor.current !== null) {
      setSelection([Math.min(anchor.current, i), Math.max(anchor.current, i)]);
      return;
    }
    anchor.current = i;
    setSelection([i, i]);
    seek(words[i].start + 0.001);
  }

  function assignSpeaker(sp: number) {
    if (!selection) return;
    setWords((ws) => ws.map((w, i) => (i >= selection[0] && i <= selection[1] ? { ...w, speaker: sp } : w)));
  }

  function commitEdit(i: number, text: string) {
    const v = text.trim();
    if (v) setWords((ws) => ws.map((w, k) => (k === i ? { ...w, text: v } : w)));
    setEditing(null);
  }

  // ---- Export ----------------------------------------------------------------
  async function exportCaptions(mode: "overlay" | "burn") {
    if (!file || !words.length) return;
    const ext = mode === "overlay" ? "mov" : "mp4";
    const dest = await save({
      defaultPath: `${stemOf(file.path)} ${mode === "overlay" ? "captions (transparent)" : "with captions"}.${ext}`,
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    if (!dest) return;
    pause();
    setExporting(0);
    try {
      await api.exportCaptions({
        source: file.hasVideo || mode === "burn" ? file.path : null,
        words,
        speakers: speakers.map((s) => ({ name: s.name, color: s.color, headPath: s.headPath ?? null })),
        motion,
        smoothness,
        uppercase,
        showHeads,
        vertical,
        mode,
        dest,
      });
      toast(`Saved ${baseName(dest)}`);
    } catch (e) {
      toast(errorText(e));
    } finally {
      setExporting(null);
    }
  }

  // ---- Stage geometry (matches caption_render.rs proportions) ----------------
  const aspect = file?.hasVideo && file.width && file.height ? file.width / file.height : vertical ? 9 / 16 : 16 / 9;
  const maxW = Math.max(120, stageBox.w - 32);
  const maxH = Math.max(120, stageBox.h - 32);
  const stageW = Math.min(maxW, maxH * aspect);
  const stageH = stageW / aspect;
  const fs = Math.min(stageH * 0.065, stageW * 0.075);
  const bottom = stageH > stageW ? stageH * 0.17 : stageH * 0.06;
  const timing = motionTiming(smoothness);
  const showVideo = bgMode === "video" && file?.hasVideo && !mediaFailed;

  const stage = shown && (() => {
    const [s, e] = shown.chunk;
    const sp = speakers[words[s].speaker] ?? speakers[0];
    const nfs = fs * 0.4;
    const head = showHeads && sp?.headPath;
    const showBadge = head || (speakers.length > 1 && sp?.name.trim());
    return (
      <div className="absolute left-0 right-0 flex flex-col items-center px-3" style={{ bottom, gap: fs * 0.25 }}>
        {showBadge && (
          <div className="flex items-center rounded bg-black/70" style={{ gap: nfs * 0.45, padding: `${nfs * 0.3}px ${nfs * 0.45}px` }}>
            {head && <HeadImage speaker={sp} size={Math.round(nfs * 1.4)} />}
            {sp.name.trim() && (
              <span className="font-bold tracking-tight" style={{ color: sp.color, fontSize: nfs }}>
                {sp.name}
              </span>
            )}
          </div>
        )}
        <div className="flex flex-wrap justify-center text-center leading-none" style={{ columnGap: fs * 0.3 }}>
          {words.slice(s, e).map((w, k) => {
            const gi = s + k;
            const isCur = gi === shown.current;
            const style: CSSProperties = {
              fontSize: fs,
              color: isCur ? sp.color : "#fff",
              textShadow: outlineShadow(Math.max(1, fs * 0.075), fs * 0.07),
            };
            if (isCur && motion !== "none") {
              Object.assign(style, {
                "--anim-dur": `${timing.ms}ms`,
                "--anim-ease": timing.ease,
                "--y-start": motion === "slide" ? `${fs * 0.1}px` : "0px",
                "--s-start": motion === "pop" ? "0.88" : "1",
              });
            }
            return (
              <span key={isCur ? `c${gi}` : `w${gi}`} className={`font-bold tracking-tight ${isCur && motion !== "none" ? "caption-animate" : "inline-block"}`} style={style}>
                {uppercase ? w.text.toUpperCase() : w.text}
              </span>
            );
          })}
        </div>
      </div>
    );
  })();

  const canTranscribe = !!engine.engine && !!engine.model;
  const fps = file?.fpsNum && file.fpsDen ? file.fpsNum / file.fpsDen : 30;

  return (
    <main className="flex-1 flex min-h-0">
      <div className="flex-1 flex flex-col bg-base min-w-0 min-h-0">
        <div className="h-10 px-4 border-b border-line flex items-center justify-between bg-panel/60 shrink-0">
          <div className="flex items-center gap-1.5">
            <button
              onClick={() => setBgMode("video")}
              className={`px-2.5 py-1 rounded text-xs font-medium cursor-pointer ${bgMode === "video" ? "bg-zinc-800 text-zinc-100" : "text-zinc-400 hover:text-zinc-200"}`}
            >
              Show Video
            </button>
            <button
              onClick={() => setBgMode("alpha")}
              className={`px-2.5 py-1 rounded text-xs font-medium cursor-pointer ${bgMode === "alpha" ? "bg-zinc-800 text-zinc-100" : "text-zinc-400 hover:text-zinc-200"}`}
            >
              Transparent Grid
            </button>
          </div>
          <div className="flex items-center gap-2">
            {file && (
              <button onClick={choose} className="px-2 py-1 text-xs text-zinc-500 hover:text-zinc-300 cursor-pointer">
                Change File
              </button>
            )}
            <button
              onClick={() => setVertical((v) => !v)}
              disabled={!!file?.hasVideo}
              title={file?.hasVideo ? "Follows the video's shape" : "Frame shape for the overlay export"}
              className="px-2.5 py-1 rounded text-xs font-mono text-zinc-400 hover:text-zinc-200 hover:bg-zinc-800/60 cursor-pointer"
            >
              {aspect < 1 ? "9:16" : "16:9"}
            </button>
          </div>
        </div>

        {!file ? (
          <DropZone hovering={hovering} title="Drop a video or voice recording" hint="Captions are made on this computer. Nothing is uploaded." onChoose={choose} />
        ) : (
          <>
            <div ref={stageWrap} className="flex-1 min-h-[260px] flex items-center justify-center bg-[#08080a] overflow-hidden">
              <div
                className={`relative border rounded overflow-hidden ${bgMode === "alpha" ? "alpha-grid" : "bg-zinc-900"} ${hovering ? "border-indigo-400" : "border-line"}`}
                style={{ width: stageW, height: stageH }}
              >
                <video
                  ref={mediaRef}
                  src={convertFileSrc(file.path)}
                  className={`absolute inset-0 w-full h-full object-contain ${showVideo ? "" : "invisible"}`}
                  onError={() => setMediaFailed(true)}
                  playsInline
                  preload="auto"
                />
                {!showVideo && bgMode === "video" && (
                  <div className="absolute inset-0 pointer-events-none">
                    <div className="absolute inset-0 opacity-20 studio-grid" />
                    <div className="absolute top-3 left-3 font-mono text-[11px] text-zinc-500">
                      {file.name}
                      {file.hasVideo && mediaFailed ? " · preview not supported for this format" : ""}
                    </div>
                  </div>
                )}
                {stage}
                {transcribing !== null && (
                  <div className="absolute inset-0 bg-black/60 flex items-center justify-center">
                    <div className="w-56">
                      <ProgressBar label="Listening..." pct={transcribing} />
                    </div>
                  </div>
                )}
              </div>
            </div>

            <div className="h-11 px-4 bg-panel border-t border-line flex items-center gap-3 shrink-0">
              <button
                onClick={() => (playing ? pause() : play())}
                className="px-2.5 py-1 rounded bg-zinc-800 hover:bg-zinc-700 text-xs text-zinc-200 font-medium cursor-pointer shrink-0 w-14"
              >
                {playing ? "Pause" : "Play"}
              </button>
              <span className="font-mono text-xs text-zinc-300 w-24 shrink-0">{formatTimecode(t, fps)}</span>
              <input
                type="range"
                className="simple-slider flex-1"
                min={0}
                max={Math.max(0.01, duration)}
                step={0.01}
                value={t}
                onChange={(e) => seek(Number(e.target.value))}
              />
            </div>

            <div className="p-4 bg-panel/40 border-t border-line shrink-0">
              <div className="flex items-center justify-between mb-2 gap-3">
                <span className="text-xs text-zinc-400">
                  {words.length
                    ? "Click a word to jump · Shift-click to select · Double-click to fix a typo"
                    : "Words appear here after Create Captions."}
                </span>
                {selection && words.length > 0 && (
                  <div className="flex items-center gap-1.5 text-xs shrink-0">
                    <span className="text-zinc-500">Set speaker</span>
                    {speakers.map((s, i) => (
                      <button
                        key={i}
                        onClick={() => assignSpeaker(i)}
                        className="px-2 py-0.5 rounded bg-zinc-900 hover:bg-zinc-800 cursor-pointer flex items-center gap-1.5"
                      >
                        <span className="w-1.5 h-1.5 rounded-full" style={{ backgroundColor: s.color }} />
                        <span className="text-zinc-300">{s.name || `Speaker ${i + 1}`}</span>
                      </button>
                    ))}
                  </div>
                )}
              </div>
              <div className="flex flex-wrap gap-1.5 p-2.5 rounded-md bg-well border border-line max-h-28 min-h-11 overflow-y-auto">
                {words.map((w, i) =>
                  editing === i ? (
                    <input
                      key={i}
                      autoFocus
                      defaultValue={w.text}
                      onBlur={(e) => commitEdit(i, e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") (e.target as HTMLInputElement).blur();
                        if (e.key === "Escape") setEditing(null);
                      }}
                      className="px-1.5 py-0.5 rounded bg-zinc-800 text-white font-mono text-xs w-24 border border-zinc-500 outline-none"
                    />
                  ) : (
                    <button
                      key={i}
                      ref={(el) => {
                        pillRefs.current[i] = el;
                      }}
                      onClick={(e) => onPillClick(i, e)}
                      onDoubleClick={() => setEditing(i)}
                      className={`px-2 py-0.5 rounded font-mono text-xs transition cursor-pointer flex items-center gap-1.5 ${
                        i === currentIndex
                          ? "bg-zinc-800 text-white font-medium ring-1 ring-zinc-600"
                          : selection && i >= selection[0] && i <= selection[1]
                            ? "bg-indigo-500/20 text-zinc-100"
                            : "bg-zinc-900 hover:bg-zinc-800 text-zinc-300"
                      }`}
                    >
                      <span className="w-1.5 h-1.5 rounded-full shrink-0" style={{ backgroundColor: speakers[w.speaker]?.color ?? "#71717a" }} />
                      <span>{w.text}</span>
                    </button>
                  ),
                )}
              </div>
            </div>
          </>
        )}
      </div>

      <SideRail
        footer={
          <>
            {exporting !== null && <ProgressBar label="Saving..." pct={exporting} />}
            {words.length === 0 ? (
              <PrimaryButton onClick={runTranscribe} disabled={!file || !canTranscribe || transcribing !== null}>
                {transcribing !== null ? "Creating Captions..." : "Create Captions"}
              </PrimaryButton>
            ) : (
              <>
                <PrimaryButton onClick={() => exportCaptions("overlay")} disabled={exporting !== null}>
                  Export Transparent Overlay (.mov)
                </PrimaryButton>
                <SecondaryButton onClick={() => exportCaptions("burn")} disabled={exporting !== null || !file?.hasVideo}>
                  Export Full Video (.mp4)
                </SecondaryButton>
              </>
            )}
          </>
        }
      >
        {(!engine.engine || !engine.model) && (
          <div className="p-4 space-y-2 text-xs">
            <div className="font-medium text-zinc-300">Speech-to-Text</div>
            {!engine.engine ? (
              <div className="text-zinc-500 leading-relaxed">
                Captions use whisper.cpp, which isn't installed yet. On macOS run{" "}
                <span className="font-mono text-zinc-300 selectable">brew install whisper-cpp</span>, then reopen CutForge.
              </div>
            ) : (
              <>
                <div className="text-zinc-500 leading-relaxed">
                  Choose a whisper model file (ggml-base.en.bin is a good start).{" "}
                  <button
                    onClick={() => openUrl("https://huggingface.co/ggerganov/whisper.cpp/tree/main")}
                    className="text-indigo-400 hover:text-indigo-300 cursor-pointer"
                  >
                    Download models
                  </button>
                </div>
                <SecondaryButton onClick={chooseModel}>Choose Model File</SecondaryButton>
              </>
            )}
          </div>
        )}

        <div className="p-4 space-y-3">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-zinc-300">Speakers</span>
            <label className="flex items-center gap-1.5 text-xs text-zinc-400 cursor-pointer">
              <input
                type="checkbox"
                checked={showHeads}
                onChange={(e) => setShowHeads(e.target.checked)}
                className="accent-indigo-500 w-3.5 h-3.5 rounded cursor-pointer"
              />
              <span>Show MC Heads</span>
            </label>
          </div>

          {speakers.map((s, i) => (
            <div key={i} className="p-3 rounded-md bg-well border border-line space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2 min-w-0">
                  <HeadImage speaker={s} size={20} />
                  <input
                    type="text"
                    value={s.name}
                    onChange={(e) => updateSpeaker(i, { name: e.target.value })}
                    className="bg-transparent text-xs font-medium text-zinc-100 w-24 outline-none border-b border-transparent focus:border-zinc-600"
                  />
                </div>
                <div className="flex items-center gap-1.5">
                  {SWATCHES[i % SWATCHES.length].map((c) => (
                    <button
                      key={c}
                      onClick={() => updateSpeaker(i, { color: c })}
                      className={`w-4 h-4 rounded cursor-pointer ${s.color === c ? "ring-1 ring-white/70 ring-offset-1 ring-offset-well" : ""}`}
                      style={{ backgroundColor: c }}
                    />
                  ))}
                  {i === speakers.length - 1 && i > 0 && !usedSpeakers.has(i) && (
                    <button
                      onClick={() => setSpeakers((l) => l.slice(0, -1))}
                      title="Remove speaker"
                      className="ml-1 text-zinc-600 hover:text-zinc-300 text-xs cursor-pointer"
                    >
                      ✕
                    </button>
                  )}
                </div>
              </div>
              <div className="flex items-center gap-2">
                <span className="text-xs text-zinc-500 shrink-0">MC Name</span>
                <input
                  type="text"
                  value={s.mcUser}
                  maxLength={16}
                  onChange={(e) => updateSpeaker(i, { mcUser: e.target.value.replace(/[^A-Za-z0-9_]/g, "") })}
                  placeholder="Username..."
                  className="flex-1 min-w-0 bg-panel border border-line rounded px-2.5 py-1 text-xs font-mono text-zinc-200 outline-none focus:border-zinc-500"
                />
              </div>
              {s.headError && <div className="text-[11px] text-zinc-500">{s.headError}</div>}
            </div>
          ))}
          {speakers.length < 4 && (
            <button onClick={() => setSpeakers((l) => [...l, newSpeaker(l.length)])} className="text-xs text-zinc-500 hover:text-zinc-300 cursor-pointer">
              + Add Speaker
            </button>
          )}
        </div>

        <div className="p-4 space-y-3.5">
          <div>
            <label className="block text-xs text-zinc-300 mb-1.5">Animation</label>
            <select
              value={motion}
              onChange={(e) => setMotion(e.target.value as "pop" | "slide" | "none")}
              className="w-full bg-well border border-line rounded-md px-2.5 py-2 text-xs text-zinc-200 outline-none"
            >
              <option value="pop">Pop</option>
              <option value="slide">Slide Up</option>
              <option value="none">Plain (No Animation)</option>
            </select>
          </div>
          <div>
            <div className="flex justify-between text-xs mb-1.5">
              <span className="text-zinc-300">Smoothness</span>
              <span className="font-mono text-zinc-400">{smoothness}%</span>
            </div>
            <input
              type="range"
              className="simple-slider"
              min={0}
              max={100}
              value={smoothness}
              disabled={motion === "none"}
              onChange={(e) => setSmoothness(Number(e.target.value))}
            />
          </div>
          <label className="flex items-center justify-between cursor-pointer pt-1">
            <span className="text-xs text-zinc-300">ALL CAPS</span>
            <input
              type="checkbox"
              checked={uppercase}
              onChange={(e) => setUppercase(e.target.checked)}
              className="accent-indigo-500 w-3.5 h-3.5 rounded cursor-pointer"
            />
          </label>
          {words.length > 0 && (
            <button onClick={runTranscribe} disabled={!canTranscribe || transcribing !== null} className="text-xs text-zinc-500 hover:text-zinc-300 cursor-pointer">
              Transcribe again
            </button>
          )}
        </div>
      </SideRail>
    </main>
  );
}
