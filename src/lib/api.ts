// Typed wrappers around the Rust commands in src-tauri/src/commands.
import { invoke } from "@tauri-apps/api/core";

export const CATEGORIES = [
  "All",
  "Minecraft / Gaming",
  "SFX",
  "Music",
  "Transitions",
  "UI & Clicks",
  "Ambience",
] as const;

export const MOOD_TAGS = ["Whoosh", "Impact", "Pop", "Chill", "Tension", "Retro", "Sub Bass", "Foley"] as const;

export type License = "CC0" | "CC-BY" | "Own";

export interface Track {
  id: string;
  title: string;
  category: string;
  tags: string[];
  license: License;
  author: string;
  /** "Starter Pack", "Your Folder", "Open Index", or the online source (Freesound, Jamendo...). */
  source: string;
  duration: number;
  path: string | null;
  url: string | null;
  sourceUrl: string | null;
  credit: string | null;
}

/** Position in the endless online feed: which query of the chain, which page of it. */
export interface FeedCursor {
  stream: number;
  page: number;
}

export interface Folder {
  id: number;
  path: string;
  count: number;
}

export interface Waveform {
  duration: number;
  peaks: number[];
}

export interface FileInfo {
  path: string;
  name: string;
  kind: string;
  size: number;
  duration: number;
  hasVideo: boolean;
  hasAudio: boolean;
  width: number;
  height: number;
  fpsNum: number;
  fpsDen: number;
  isImage: boolean;
}

export interface Word {
  text: string;
  start: number;
  end: number;
  speaker: number;
}

export interface PauseParams {
  thresholdDb: number;
  minPause: number;
  keepSpace: number;
}

export const api = {
  localTracks: () => invoke<Track[]>("library_local_tracks"),
  folders: () => invoke<Folder[]>("library_folders"),
  addFolder: (path: string) => invoke<number>("library_add_folder", { path }),
  removeFolder: (id: number) => invoke<void>("library_remove_folder", { id }),
  openIndex: () => invoke<Track[]>("library_open_index"),
  onlinePage: (query: string, category: string, cc0Only: boolean, cursor: FeedCursor) =>
    invoke<{ tracks: Track[]; next: FeedCursor | null }>("online_page", { query, category, cc0Only, cursor }),
  ensureLocal: (track: Track) => invoke<string>("library_ensure_local", { track }),
  waveform: (path: string, buckets: number) => invoke<Waveform>("waveform_peaks", { path, buckets }),
  renderRegion: (path: string, title: string, start: number, end: number, duration: number) =>
    invoke<string>("render_region", { path, title, start, end, duration }),
  saveClip: (from: string, to: string) => invoke<void>("save_clip", { from, to }),
  dragIcon: () => invoke<string>("drag_icon"),

  probe: (path: string) => invoke<FileInfo>("probe_file", { path }),
  convert: (jobs: { id: string; path: string }[], format: string, sizeLimitMb: number | null) =>
    invoke<void>("convert_files", { jobs, format, sizeLimitMb }),
  convertCancel: () => invoke<void>("convert_cancel"),

  pacingAnalyze: (path: string) =>
    invoke<{ duration: number; hasVideo: boolean; envelope: number[] }>("pacing_analyze", { path }),
  pacingDetect: (path: string, params: PauseParams) =>
    invoke<{ cuts: [number, number][]; keptDuration: number }>("pacing_detect", { path, params }),
  pacingExportTimeline: (path: string, params: PauseParams, flavor: "fcpxml" | "xmeml", dest: string) =>
    invoke<void>("pacing_export_timeline", { path, params, flavor, dest }),
  pacingExportMedia: (path: string, params: PauseParams, dest: string) =>
    invoke<void>("pacing_export_media", { path, params, dest }),

  captionsEngine: () => invoke<{ engine: string | null; model: string | null }>("captions_engine"),
  setWhisperModel: (path: string) => invoke<void>("set_whisper_model", { path }),
  allowMedia: (path: string) => invoke<void>("allow_media", { path }),
  transcribe: (path: string) => invoke<Word[]>("transcribe", { path }),
  mcHead: (username: string) => invoke<string>("mc_head", { username }),
  exportCaptions: (job: unknown) => invoke<void>("export_captions", { job }),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}
