import { useEffect, useRef } from "react";

/** Waveform with a draggable Start/End selection (fractions 0..1). */
export function RegionCanvas(props: {
  peaks: number[] | null;
  region: [number, number];
  playhead: number | null;
  onRegion: (r: [number, number]) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const drag = useRef<{ mode: "start" | "end" | "new"; anchor: number } | null>(null);
  const { peaks, region, playhead, onRegion } = props;

  useEffect(() => {
    const canvas = canvasRef.current;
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

      const [a, b] = region;
      const selX = a * w;
      const selW = (b - a) * w;
      ctx.fillStyle = "rgba(79, 70, 229, 0.16)";
      ctx.fillRect(selX, 0, selW, h);

      if (peaks && peaks.length) {
        const barW = w / peaks.length;
        const mid = h / 2;
        peaks.forEach((amp, i) => {
          const ratio = (i + 0.5) / peaks.length;
          const inside = ratio >= a && ratio <= b;
          const bh = Math.max(2, amp * h * 0.8);
          ctx.fillStyle = inside ? "#e4e4e7" : "#3f3f46";
          ctx.fillRect(i * barW + 0.5, mid - bh / 2, Math.max(1, barW - 1), bh);
        });
      }

      ctx.strokeStyle = "#6366f1";
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(selX, 0);
      ctx.lineTo(selX, h);
      ctx.moveTo(selX + selW, 0);
      ctx.lineTo(selX + selW, h);
      ctx.stroke();
      // Small grab tabs on the handles.
      ctx.fillStyle = "#6366f1";
      ctx.fillRect(selX - 3, 0, 6, 10);
      ctx.fillRect(selX + selW - 3, h - 10, 6, 10);

      if (playhead !== null) {
        ctx.strokeStyle = "#fafafa";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(playhead * w, 0);
        ctx.lineTo(playhead * w, h);
        ctx.stroke();
      }
    };
    draw();
    const ro = new ResizeObserver(draw);
    ro.observe(canvas);
    return () => ro.disconnect();
  }, [peaks, region, playhead]);

  function frac(e: React.PointerEvent) {
    const rect = canvasRef.current!.getBoundingClientRect();
    return Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
  }

  function onDown(e: React.PointerEvent) {
    if (!peaks) return;
    const rect = canvasRef.current!.getBoundingClientRect();
    const x = frac(e);
    const tol = 8 / rect.width;
    canvasRef.current!.setPointerCapture(e.pointerId);
    if (Math.abs(x - region[0]) <= tol) drag.current = { mode: "start", anchor: region[1] };
    else if (Math.abs(x - region[1]) <= tol) drag.current = { mode: "end", anchor: region[0] };
    else drag.current = { mode: "new", anchor: x };
  }

  function onMove(e: React.PointerEvent) {
    const d = drag.current;
    if (!d) return;
    const x = frac(e);
    const min = 0.005;
    if (d.mode === "start") onRegion([Math.min(x, d.anchor - min), d.anchor]);
    else if (d.mode === "end") onRegion([d.anchor, Math.max(x, d.anchor + min)]);
    else if (Math.abs(x - d.anchor) > min) onRegion([Math.min(x, d.anchor), Math.max(x, d.anchor)]);
  }

  return (
    <canvas
      ref={canvasRef}
      className="w-full h-full block cursor-col-resize"
      onPointerDown={onDown}
      onPointerMove={onMove}
      onPointerUp={() => (drag.current = null)}
    />
  );
}
