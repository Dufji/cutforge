import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { convertFileSrc } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, CATEGORIES, MOOD_TAGS, errorText, type FeedCursor, type Folder, type Track, type Waveform } from "../lib/api";
import { formatLength, formatSeconds, shortPath } from "../lib/format";
import { useNativeDrag } from "../lib/nativeDrag";
import { useToast } from "../lib/toast";
import { RegionCanvas } from "../components/RegionCanvas";
import { SecondaryButton, SideRail } from "../components/ui";

/** Rows added to the table at a time as you scroll through a long local library. */
const RENDER_STEP = 200;
/** Start loading more this close (px) to the bottom, so new rows are there before you are. */
const PREFETCH_PX = 2500;

function usageLabel(t: Track) {
  if (t.license === "CC0") return "No Credit Needed";
  if (t.license === "CC-BY") return "Credit Required";
  return "Your File";
}

function TrackRow(props: { track: Track; selected: boolean; onSelect: () => void }) {
  const { track: t, selected } = props;
  const toast = useToast();
  const drag = useNativeDrag(
    () => t.path,
    () => toast("Select this sound first, then drag it from Drag to Timeline."),
  );
  return (
    <tr
      {...drag}
      onClick={() => !drag.wasDrag() && props.onSelect()}
      className={`cursor-pointer ${selected ? "bg-zinc-800/80 text-zinc-100" : "hover:bg-zinc-900/60 text-zinc-300"}`}
    >
      <td className="py-2.5 px-4 font-mono text-zinc-400 w-8">{selected ? "▸" : ""}</td>
      <td className="py-2.5 px-2 font-medium text-zinc-100 max-w-0 w-[45%]">
        <div className="truncate">
          {t.title}
          {t.source !== "Starter Pack" && <span className="ml-2 font-normal text-zinc-500">{t.source}</span>}
        </div>
      </td>
      <td className="py-2.5 px-2 text-zinc-400 whitespace-nowrap">{t.category}</td>
      <td className="py-2.5 px-2 text-zinc-400 whitespace-nowrap">{usageLabel(t)}</td>
      <td className="py-2.5 px-4 font-mono text-right text-zinc-400">{formatLength(t.duration)}</td>
    </tr>
  );
}

export default function AudioBrowserView({ active }: { active: boolean }) {
  const toast = useToast();

  // Library sources
  const [local, setLocal] = useState<Track[]>([]);
  const [indexTracks, setIndexTracks] = useState<Track[]>([]);
  const [onlineTracks, setOnlineTracks] = useState<Track[]>([]);
  const [onlineError, setOnlineError] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const [feedDone, setFeedDone] = useState(false);
  const [renderCount, setRenderCount] = useState(RENDER_STEP);
  const listRef = useRef<HTMLDivElement>(null);
  const feed = useRef<{ key: string; cursor: FeedCursor | null; seen: Set<string>; busy: boolean }>({
    key: "",
    cursor: null,
    seen: new Set(),
    busy: false,
  });
  const [folders, setFolders] = useState<Folder[]>([]);
  const [indexing, setIndexing] = useState<{ done: number; total: number } | null>(null);

  // Filters
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<string>("All");
  const [tags, setTags] = useState<string[]>([]);
  const [cc0Only, setCc0Only] = useState(false);

  // Selection, trimmer, playback
  const [selected, setSelected] = useState<Track | null>(null);
  const [localPath, setLocalPath] = useState<string | null>(null);
  const [wave, setWave] = useState<Waveform | null>(null);
  const [loading, setLoading] = useState<string | null>(null);
  const [region, setRegion] = useState<[number, number]>([0, 1]);
  const [clip, setClip] = useState<{ key: string; path: string } | null>(null);
  const [playing, setPlaying] = useState(false);
  const [playhead, setPlayhead] = useState<number | null>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const rafRef = useRef<number>(0);
  const selectToken = useRef(0);

  const reloadLocal = useCallback(async () => {
    try {
      const [t, f] = await Promise.all([api.localTracks(), api.folders()]);
      setLocal(t);
      setFolders(f);
    } catch (e) {
      toast(errorText(e));
    }
  }, [toast]);

  useEffect(() => {
    reloadLocal();
    api.openIndex().then(setIndexTracks).catch(() => {});
    const unChanged = listen("library-changed", () => reloadLocal());
    const unProgress = listen<{ done: number; total: number; finished: boolean }>("library-index-progress", (e) =>
      setIndexing(e.payload.finished || e.payload.total === 0 ? null : { done: e.payload.done, total: e.payload.total }),
    );
    return () => {
      unChanged.then((f) => f());
      unProgress.then((f) => f());
    };
  }, [reloadLocal]);

  // The online feed: endless pages from Openverse for the current search + category.
  const feedKey = `${query.trim().toLowerCase()}|${category}|${cc0Only}`;

  const loadMore = useCallback(async () => {
    const f = feed.current;
    if (f.busy || !f.cursor) return;
    const key = f.key;
    f.busy = true;
    setLoadingMore(true);
    try {
      // A page can be all duplicates of earlier queries; keep going a few times if so.
      for (let tries = 0; tries < 3 && f.cursor && key === feed.current.key; tries++) {
        const page = await api.onlinePage(query.trim(), category, cc0Only, f.cursor);
        if (key !== feed.current.key) return;
        f.cursor = page.next;
        const fresh = page.tracks.filter((t) => !f.seen.has(t.id));
        fresh.forEach((t) => f.seen.add(t.id));
        setOnlineError(null);
        if (fresh.length) {
          setOnlineTracks((prev) => [...prev, ...fresh]);
          break;
        }
      }
      if (key === feed.current.key && !f.cursor) setFeedDone(true);
    } catch (e) {
      if (key === feed.current.key) setOnlineError(errorText(e));
    } finally {
      if (key === feed.current.key) {
        f.busy = false;
        setLoadingMore(false);
      }
    }
  }, [query, category, cc0Only]);

  // New search or category: start a fresh feed (debounced while typing).
  useEffect(() => {
    feed.current = { key: feedKey, cursor: null, seen: new Set(), busy: false };
    setOnlineTracks([]);
    setOnlineError(null);
    setFeedDone(false);
    setLoadingMore(false);
    setRenderCount(RENDER_STEP);
    listRef.current?.scrollTo({ top: 0 });
    const id = window.setTimeout(() => {
      if (feed.current.key !== feedKey) return;
      feed.current.cursor = { stream: 0, page: 1 };
      loadMore();
    }, 400);
    return () => window.clearTimeout(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [feedKey]);

  const filtered = useMemo(() => {
    const words = query.toLowerCase().trim().split(/\s+/).filter(Boolean);
    return [...local, ...indexTracks, ...onlineTracks].filter((t) => {
      if (category !== "All" && t.category !== category) return false;
      if (cc0Only && t.license === "CC-BY") return false;
      if (tags.length && !tags.some((tag) => t.tags.includes(tag))) return false;
      // Online results already match the search; only local sounds are filtered by text here.
      if (words.length && t.id.startsWith("ov:") === false) {
        const hay = `${t.title} ${t.tags.join(" ")} ${t.category} ${t.author}`.toLowerCase();
        if (!words.every((w) => hay.includes(w))) return false;
      }
      return true;
    });
  }, [local, indexTracks, onlineTracks, query, category, cc0Only, tags]);

  // Infinite scroll: show more of what's loaded, and fetch more before the bottom is reached.
  const fillList = useCallback(() => {
    const el = listRef.current;
    if (!el) return;
    if (el.scrollHeight - el.scrollTop - el.clientHeight > PREFETCH_PX) return;
    if (renderCount < filtered.length) setRenderCount((n) => n + RENDER_STEP);
    else if (!onlineError) loadMore();
  }, [renderCount, filtered.length, onlineError, loadMore]);

  // Keep filling after each batch until the list reaches past the screen (tags can hide a lot).
  useEffect(() => {
    if (active) fillList();
  }, [active, fillList, onlineTracks.length]);

  const stopPlayback = useCallback(() => {
    audioRef.current?.pause();
    cancelAnimationFrame(rafRef.current);
    setPlaying(false);
    setPlayhead(null);
  }, []);

  const selectTrack = useCallback(
    async (t: Track) => {
      const token = ++selectToken.current;
      stopPlayback();
      setSelected(t);
      setWave(null);
      setClip(null);
      setLocalPath(null);
      setRegion([0, 1]);
      setLoading(t.path ? "Loading..." : "Preparing waveform...");
      try {
        const p = await api.ensureLocal(t);
        if (token !== selectToken.current) return;
        setLocalPath(p);
        const w = await api.waveform(p, 420);
        if (token !== selectToken.current) return;
        setWave(w);
        setLoading(null);
      } catch (e) {
        if (token !== selectToken.current) return;
        setLoading(null);
        toast(errorText(e));
      }
    },
    [stopPlayback, toast],
  );

  // Open on the first sound so the trimmer is never empty.
  useEffect(() => {
    if (!selected && local.length) selectTrack(local[0]);
  }, [local, selected, selectTrack]);

  const duration = wave?.duration ?? selected?.duration ?? 0;
  const startSec = region[0] * duration;
  const endSec = region[1] * duration;
  const clipKey = localPath ? `${localPath}|${startSec.toFixed(3)}|${endSec.toFixed(3)}` : "";

  // Keep a rendered WAV of the current selection ready, so dragging out is instant.
  useEffect(() => {
    if (!localPath || !wave || !selected) return;
    let stale = false;
    const id = window.setTimeout(async () => {
      try {
        const path = await api.renderRegion(localPath, selected.title, startSec, endSec, wave.duration);
        if (!stale) setClip({ key: clipKey, path });
      } catch (e) {
        if (!stale) toast(errorText(e));
      }
    }, 250);
    return () => {
      stale = true;
      window.clearTimeout(id);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clipKey, wave]);

  const readyClip = clip && clip.key === clipKey ? clip.path : null;

  const togglePlay = useCallback(() => {
    if (playing) return stopPlayback();
    // Online sounds play straight from their link while the download for the waveform runs.
    if ((!localPath || !wave) && selected?.url) {
      const a = audioRef.current ?? new Audio();
      audioRef.current = a;
      if (a.src !== selected.url) a.src = selected.url;
      a.currentTime = 0;
      a.play().catch(() => {
        toast("This sound can't be streamed. It will play once it has downloaded.");
        stopPlayback();
      });
      setPlaying(true);
      const tick = () => {
        if (a.paused || a.ended) {
          stopPlayback();
          return;
        }
        if (a.duration > 0) setPlayhead(a.currentTime / a.duration);
        rafRef.current = requestAnimationFrame(tick);
      };
      rafRef.current = requestAnimationFrame(tick);
      return;
    }
    if (!localPath || !wave) return;
    const a = audioRef.current ?? new Audio();
    audioRef.current = a;
    // The prepared WAV of the selection plays everywhere; the original file is only a
    // fallback while that clip is still being made (some formats, like Ogg, won't play).
    const [r0, r1] = region;
    const useClip = !!readyClip;
    const src = convertFileSrc(useClip ? readyClip! : localPath);
    if (a.src !== src) a.src = src;
    const startAt = useClip ? 0 : r0 * wave.duration;
    const stopAt = useClip ? Infinity : r1 * wave.duration;
    a.currentTime = startAt;
    a.play().catch(() => {
      toast("This file can't be previewed yet. Try again in a moment.");
      stopPlayback();
    });
    setPlaying(true);
    const tick = () => {
      if (a.paused || a.ended || a.currentTime >= stopAt - 0.01) {
        stopPlayback();
        return;
      }
      const frac = useClip && a.duration > 0 ? r0 + (a.currentTime / a.duration) * (r1 - r0) : a.currentTime / wave.duration;
      setPlayhead(frac);
      rafRef.current = requestAnimationFrame(tick);
    };
    rafRef.current = requestAnimationFrame(tick);
  }, [playing, localPath, wave, region, readyClip, selected, stopPlayback, toast]);

  // Space bar = Listen / Stop.
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement).tagName;
      if (e.code === "Space" && tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT") {
        e.preventDefault();
        togglePlay();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, togglePlay]);

  useEffect(() => {
    if (!active) stopPlayback();
  }, [active, stopPlayback]);

  const timelineDrag = useNativeDrag(
    () => readyClip,
    () => toast(loading ? "Still loading this sound." : "Preparing the clip, try again in a moment."),
  );

  async function saveWav() {
    if (!readyClip || !selected) return;
    const name = readyClip.split(/[\\/]/).pop() ?? `${selected.title}.wav`;
    const dest = await save({ defaultPath: name, filters: [{ name: "WAV audio", extensions: ["wav"] }] });
    if (!dest) return;
    try {
      await api.saveClip(readyClip, dest);
      toast(`Saved ${dest.split(/[\\/]/).pop()}`);
    } catch (e) {
      toast(errorText(e));
    }
  }

  async function addFolder() {
    const dir = await open({ directory: true, multiple: false, title: "Choose a folder with sounds or music" });
    if (typeof dir !== "string") return;
    try {
      await api.addFolder(dir);
      setIndexing({ done: 0, total: 0 });
      reloadLocal();
    } catch (e) {
      toast(errorText(e));
    }
  }

  async function removeFolder(id: number) {
    await api.removeFolder(id).catch((e) => toast(errorText(e)));
    reloadLocal();
  }

  function copyCredit(text: string) {
    navigator.clipboard?.writeText(text);
    toast("Copied credit text");
  }

  const credit =
    selected?.license === "CC-BY"
      ? selected.credit ?? `"${selected.title}" by ${selected.author} — CC BY`
      : selected?.license === "Own"
        ? "Your own file."
        : "No credit needed for YouTube or Twitch.";

  const toggleTag = (tag: string) => setTags((t) => (t.includes(tag) ? t.filter((x) => x !== tag) : [...t, tag]));

  return (
    <main className="flex-1 flex min-h-0">
      {/* Left: search, categories, list, trimmer */}
      <div className="flex-1 flex flex-col bg-base min-w-0 min-h-0">
        <div className="p-3.5 border-b border-line bg-panel/60 space-y-3 shrink-0">
          <div className="flex flex-wrap items-center gap-2.5">
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search sounds or music (e.g. pop, whoosh, retro, tension)..."
              className="flex-1 min-w-[220px] bg-well border border-line rounded-md px-3 py-2 text-xs text-zinc-100 placeholder-zinc-500 outline-none focus:border-zinc-500"
            />
            <label className="flex items-center gap-2 px-3 py-2 rounded-md bg-well border border-line text-xs text-zinc-200 cursor-pointer">
              <input
                type="checkbox"
                checked={cc0Only}
                onChange={(e) => setCc0Only(e.target.checked)}
                className="accent-indigo-500 w-3.5 h-3.5 rounded cursor-pointer"
              />
              <span>No Credit Needed (CC0)</span>
            </label>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {CATEGORIES.map((c) => (
              <button
                key={c}
                onClick={() => setCategory(c)}
                className={`px-3 py-1.5 rounded-md text-xs font-medium cursor-pointer ${
                  category === c ? "bg-zinc-800 text-white border border-zinc-800" : "bg-well border border-line text-zinc-400 hover:text-zinc-200"
                }`}
              >
                {c}
              </button>
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-1">
            {MOOD_TAGS.map((tag) => (
              <button
                key={tag}
                onClick={() => toggleTag(tag)}
                className={`px-2 py-0.5 rounded text-[11px] cursor-pointer ${
                  tags.includes(tag) ? "bg-indigo-500/20 text-indigo-200" : "text-zinc-500 hover:text-zinc-300"
                }`}
              >
                {tag}
              </button>
            ))}
            {tags.length > 0 && (
              <button onClick={() => setTags([])} className="px-2 py-0.5 text-[11px] text-zinc-600 hover:text-zinc-400 cursor-pointer">
                Clear
              </button>
            )}
          </div>
        </div>

        <div ref={listRef} onScroll={fillList} className="flex-1 overflow-y-auto min-h-0">
          <table className="w-full text-left border-collapse table-fixed">
            <thead className="sticky top-0 bg-base">
              <tr className="border-b border-line text-[11px] text-zinc-500 bg-panel/30">
                <th className="py-2.5 px-4 font-medium w-8"></th>
                <th className="py-2.5 px-2 font-medium w-[45%]">Name</th>
                <th className="py-2.5 px-2 font-medium">Category</th>
                <th className="py-2.5 px-2 font-medium">Usage Rule</th>
                <th className="py-2.5 px-4 font-medium text-right w-20">Length</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line text-xs">
              {filtered.slice(0, renderCount).map((t) => (
                <TrackRow key={t.id} track={t} selected={t.id === selected?.id} onSelect={() => selectTrack(t)} />
              ))}
            </tbody>
          </table>
          <div className="px-4 py-3 text-[11px] text-zinc-500 border-t border-line flex items-center gap-3">
            {onlineError ? (
              <>
                <span className="text-zinc-400">{onlineError}</span>
                <button
                  onClick={() => {
                    setOnlineError(null);
                    loadMore();
                  }}
                  className="text-indigo-400 hover:text-indigo-300 cursor-pointer"
                >
                  Try again
                </button>
              </>
            ) : loadingMore ? (
              <span>Loading more sounds...</span>
            ) : feedDone && filtered.length === 0 ? (
              <span>No sounds match. Try another word or category.</span>
            ) : feedDone ? (
              <span>That's everything for this search.</span>
            ) : (
              <span>{filtered.length.toLocaleString()} sounds so far. Keep scrolling for more.</span>
            )}
          </div>
        </div>

        {/* Trimmer */}
        <div className="border-t border-line bg-panel p-4 shrink-0 space-y-3">
          <div className="flex items-center justify-between gap-4">
            <div className="flex items-center gap-3 min-w-0">
              <button
                onClick={togglePlay}
                disabled={!wave && !selected?.url}
                className="px-3 py-1.5 rounded-md bg-zinc-800 hover:bg-zinc-700 text-zinc-100 text-xs font-medium cursor-pointer w-16 shrink-0"
              >
                {playing ? "Stop" : "Listen"}
              </button>
              <span className="font-medium text-xs text-zinc-100 truncate">{selected?.title ?? "Pick a sound"}</span>
              {loading && <span className="text-xs text-zinc-500 shrink-0">{loading}</span>}
            </div>
            <div className="font-mono text-xs text-zinc-400 shrink-0">
              Selected:{" "}
              <span className="text-zinc-100">
                {formatSeconds(startSec)} – {formatSeconds(endSec)} ({formatSeconds(Math.max(0, endSec - startSec))})
              </span>
            </div>
          </div>

          <div className="relative h-16 w-full bg-well border border-line rounded overflow-hidden">
            <RegionCanvas peaks={wave?.peaks ?? null} region={region} playhead={playhead} onRegion={setRegion} />
          </div>

          <div className="grid grid-cols-2 gap-6 text-xs">
            <div className="flex items-center gap-3">
              <span className="text-zinc-400 w-10">Start</span>
              <input
                type="range"
                className="simple-slider flex-1"
                min={0}
                max={1000}
                value={Math.round(region[0] * 1000)}
                disabled={!wave}
                onChange={(e) => setRegion(([, b]) => [Math.min(Number(e.target.value) / 1000, b - 0.005), b])}
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="text-zinc-400 w-10">End</span>
              <input
                type="range"
                className="simple-slider flex-1"
                min={0}
                max={1000}
                value={Math.round(region[1] * 1000)}
                disabled={!wave}
                onChange={(e) => setRegion(([a]) => [a, Math.max(Number(e.target.value) / 1000, a + 0.005)])}
              />
            </div>
          </div>
        </div>
      </div>

      {/* Right: details, credit, sources, primary action */}
      <SideRail
        footer={
          <>
            <div
              {...timelineDrag}
              className={`w-full py-2.5 px-3 rounded-md text-white font-semibold text-xs text-center transition ${
                readyClip ? "bg-accent hover:bg-indigo-500 cursor-grab active:cursor-grabbing" : "bg-accent/40 cursor-default"
              }`}
            >
              Drag to Timeline
            </div>
            <SecondaryButton onClick={saveWav} disabled={!readyClip}>
              Save File (.wav)
            </SecondaryButton>
          </>
        }
      >
        <div className="p-4 space-y-2.5">
          <div className="text-xs font-medium text-zinc-300">Sound Details</div>
          <div className="p-3 rounded-md bg-well border border-line space-y-2 text-xs">
            <div className="flex justify-between gap-3">
              <span className="text-zinc-500">Creator</span>
              <span className="text-zinc-200 truncate">{selected?.author ?? "–"}</span>
            </div>
            <div className="flex justify-between gap-3">
              <span className="text-zinc-500">Category</span>
              <span className="text-zinc-200">{selected?.category ?? "–"}</span>
            </div>
            <div className="flex justify-between gap-3">
              <span className="text-zinc-500">Usage</span>
              <span className="text-zinc-200">
                {selected?.license === "CC0"
                  ? "Free · No Credit Needed"
                  : selected?.license === "CC-BY"
                    ? "Free · Credit in Description"
                    : selected
                      ? "Your File"
                      : "–"}
              </span>
            </div>
            <div className="flex justify-between gap-3">
              <span className="text-zinc-500">Source</span>
              {selected?.sourceUrl ? (
                <button onClick={() => openUrl(selected.sourceUrl!)} className="text-indigo-400 hover:text-indigo-300 cursor-pointer">
                  {selected.source} ↗
                </button>
              ) : (
                <span className="text-zinc-200">{selected?.source ?? "–"}</span>
              )}
            </div>
          </div>
        </div>

        <div className="p-4 space-y-2">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-zinc-300">Video Description Credit</span>
            <button onClick={() => copyCredit(credit)} className="text-xs text-indigo-400 hover:text-indigo-300 cursor-pointer">
              Copy
            </button>
          </div>
          <div className="p-3 rounded-md bg-well border border-line font-mono text-[11px] text-zinc-400 leading-relaxed selectable break-words">
            {credit}
          </div>
        </div>

        <div className="p-4 space-y-2.5">
          <div className="text-xs font-medium text-zinc-300">Your Local Sounds</div>
          {folders.map((f) => (
            <div key={f.id} className="group p-2.5 rounded-md bg-well border border-line flex items-center justify-between gap-2 text-xs text-zinc-400">
              <span className="truncate font-mono text-[11px]" title={f.path}>
                {shortPath(f.path)}
              </span>
              <span className="flex items-center gap-2 shrink-0">
                <span className="text-zinc-500">{f.count.toLocaleString()}</span>
                <button
                  onClick={() => removeFolder(f.id)}
                  title="Remove folder from library"
                  className="text-zinc-600 hover:text-zinc-300 cursor-pointer"
                >
                  ✕
                </button>
              </span>
            </div>
          ))}
          {indexing && (
            <div className="text-[11px] font-mono text-zinc-500">
              Indexing {indexing.done.toLocaleString()} / {indexing.total.toLocaleString()}
            </div>
          )}
          <SecondaryButton onClick={addFolder}>+ Add Your Own Folder</SecondaryButton>
        </div>

        <div className="p-4 space-y-1.5">
          <div className="text-xs font-medium text-zinc-300">Online Sounds</div>
          <div className="text-xs text-zinc-500 leading-relaxed">
            The list keeps going as you scroll, with sounds and music from Freesound, Wikimedia Commons, Jamendo and more
            (through Openverse). No account needed. Only sounds you're allowed to use in videos are shown.
          </div>
        </div>
      </SideRail>
    </main>
  );
}
