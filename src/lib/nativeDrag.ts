import { useRef } from "react";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import { api } from "./api";

let iconPath: Promise<string> | null = null;
const icon = () => (iconPath ??= api.dragIcon());

/**
 * Pointer handlers that start a native OS file drag (into Premiere, Resolve, Finder...)
 * once the pointer has moved a few pixels with the button held. Avoids HTML5 drag-and-drop,
 * which the webview reserves for files dropped *into* the app.
 */
export function useNativeDrag(getFile: () => string | null, onMissing?: () => void) {
  const origin = useRef<{ x: number; y: number } | null>(null);
  const started = useRef(false);
  return {
    onPointerDown: (e: React.PointerEvent) => {
      if (e.button !== 0) return;
      origin.current = { x: e.clientX, y: e.clientY };
      started.current = false;
    },
    onPointerMove: async (e: React.PointerEvent) => {
      const o = origin.current;
      if (!o || started.current || !(e.buttons & 1)) return;
      if (Math.hypot(e.clientX - o.x, e.clientY - o.y) < 5) return;
      started.current = true;
      origin.current = null;
      const file = getFile();
      if (!file) {
        onMissing?.();
        return;
      }
      await startDrag({ item: [file], icon: await icon(), mode: "copy" });
    },
    onPointerUp: () => {
      origin.current = null;
    },
    /** True right after a drag, so the click that follows can be ignored. */
    wasDrag: () => started.current,
  };
}
