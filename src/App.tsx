import { useState, type ReactElement } from "react";
import { Titlebar } from "./components/Titlebar";
import type { Tab } from "./components/TopNav";
import { ToastProvider } from "./lib/toast";
import AudioBrowserView from "./views/AudioBrowserView";
import CaptionsView from "./views/CaptionsView";
import ConvertView from "./views/ConvertView";
import PacingView from "./views/PacingView";

export default function App() {
  // Audio & SFX is the landing tab. Views stay mounted so switching tabs keeps their state.
  const [tab, setTab] = useState<Tab>("audio");
  const views: [Tab, ReactElement][] = [
    ["audio", <AudioBrowserView active={tab === "audio"} />],
    ["captions", <CaptionsView active={tab === "captions"} />],
    ["convert", <ConvertView active={tab === "convert"} />],
    ["pacing", <PacingView active={tab === "pacing"} />],
  ];
  return (
    <ToastProvider>
      <div className="h-full flex flex-col bg-base">
        <Titlebar tab={tab} onTab={setTab} />
        {views.map(([id, el]) => (
          <div key={id} className={tab === id ? "flex-1 flex min-h-0" : "hidden"}>
            {el}
          </div>
        ))}
      </div>
    </ToastProvider>
  );
}
