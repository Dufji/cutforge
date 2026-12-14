import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { TopNav, type Tab } from "./TopNav";
import { Modal, ProgressBar } from "./ui";
import { errorText } from "../lib/api";

const SUPPORT_URL = "https://gatekept.to/dufji";
const isMac = navigator.userAgent.includes("Mac");

export function Titlebar({ tab, onTab }: { tab: Tab; onTab: (t: Tab) => void }) {
  const [version, setVersion] = useState("");
  const [update, setUpdate] = useState<Update | null>(null);
  const [showUpdate, setShowUpdate] = useState(false);
  const [installing, setInstalling] = useState<number | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);

  useEffect(() => {
    getVersion().then(setVersion).catch(() => {});
    // Quietly ask GitHub Releases whether a newer signed build exists: on launch, then
    // every few hours for copies that stay open for days.
    const look = () =>
      check()
        .then((u) => u && setUpdate(u))
        .catch(() => {});
    look();
    const timer = window.setInterval(look, 4 * 60 * 60 * 1000);
    return () => window.clearInterval(timer);
  }, []);

  async function install() {
    if (!update) return;
    setUpdateError(null);
    let total = 0;
    let done = 0;
    setInstalling(0);
    try {
      await update.downloadAndInstall((e) => {
        if (e.event === "Started") total = e.data.contentLength ?? 0;
        if (e.event === "Progress") {
          done += e.data.chunkLength;
          setInstalling(total ? Math.min(99, (done / total) * 100) : 50);
        }
        if (e.event === "Finished") setInstalling(100);
      });
      await relaunch();
    } catch (e) {
      setInstalling(null);
      setUpdateError(errorText(e));
    }
  }

  return (
    <header
      data-tauri-drag-region
      className="h-11 bg-panel border-b border-line pr-4 flex items-center justify-between gap-3 shrink-0"
      style={{ paddingLeft: isMac ? 84 : 16 }}
    >
      <div data-tauri-drag-region className="flex items-center gap-2 min-w-[160px]">
        <span data-tauri-drag-region className="font-semibold tracking-tight text-sm text-zinc-100">
          CutForge
        </span>
        <span data-tauri-drag-region className="font-mono text-xs text-zinc-500">
          {version}
        </span>
      </div>

      <TopNav tab={tab} onChange={onTab} />

      <div className="flex items-center gap-2.5 min-w-[160px] justify-end">
        {update && (
          <>
            <button
              onClick={() => setShowUpdate(true)}
              className="px-2 py-1 rounded text-xs font-mono text-indigo-400 hover:text-indigo-300 hover:bg-zinc-800/70 transition cursor-pointer"
            >
              v{update.version} available
            </button>
            <div className="h-3.5 w-px bg-line" />
          </>
        )}
        <button
          onClick={() => openUrl(SUPPORT_URL)}
          className="flex items-center gap-1.5 px-2.5 py-1 rounded hover:bg-zinc-800/80 text-zinc-300 hover:text-white text-xs transition cursor-pointer"
        >
          <svg className="w-3.5 h-3.5 text-zinc-400" fill="none" stroke="currentColor" strokeWidth="1.8" viewBox="0 0 24 24">
            <path
              strokeLinecap="round"
              strokeLinejoin="round"
              d="M4.318 6.318a4.5 4.5 0 000 6.364L12 20.364l7.682-7.682a4.5 4.5 0 00-6.364-6.364L12 7.636l-1.318-1.318a4.5 4.5 0 00-6.364 0z"
            />
          </svg>
          <span>Support</span>
        </button>
      </div>

      {showUpdate && update && (
        <Modal title={`Update to CutForge ${update.version}`} onClose={() => installing === null && setShowUpdate(false)}>
          {update.body && (
            <div className="p-3 rounded bg-well border border-line text-xs text-zinc-400 space-y-1 whitespace-pre-line max-h-48 overflow-y-auto selectable">
              <div className="text-zinc-200 font-medium mb-1">What changed</div>
              {update.body}
            </div>
          )}
          {installing !== null && <ProgressBar label="Downloading update..." pct={installing} />}
          {updateError && <div className="text-xs text-rose-400">{updateError}</div>}
          <div className="flex items-center justify-end gap-2">
            <button
              onClick={() => setShowUpdate(false)}
              disabled={installing !== null}
              className="px-3 py-1.5 rounded bg-zinc-800 hover:bg-zinc-700 text-xs text-zinc-300 cursor-pointer"
            >
              Later
            </button>
            <button
              onClick={install}
              disabled={installing !== null}
              className="px-3.5 py-1.5 rounded bg-accent hover:bg-indigo-500 text-xs font-medium text-white cursor-pointer"
            >
              {installing !== null ? "Installing..." : "Update & Restart"}
            </button>
          </div>
        </Modal>
      )}
    </header>
  );
}
