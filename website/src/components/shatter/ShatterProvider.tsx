"use client";

import { createContext, useCallback, useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { generateGlassShards } from "./voronoi";

interface ShatterContextValue {
  triggerShatter: (originX: number, originY: number) => void;
}

const ShatterContext = createContext<ShatterContextValue>({
  triggerShatter: () => {},
});

export function useShatter() {
  return useContext(ShatterContext);
}

const DURATION_MS = 550;

const noopSubscribe = () => () => {};

export function ShatterProvider({ children }: { children: React.ReactNode }) {
  const [activeOrigin, setActiveOrigin] = useState<{ x: number; y: number } | null>(null);
  const mounted = useSyncExternalStore(noopSubscribe, () => true, () => false);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const triggerShatter = useCallback((originX: number, originY: number) => {
    setActiveOrigin({ x: originX, y: originY });
  }, []);

  useEffect(() => {
    if (!activeOrigin || !canvasRef.current) return;

    const canvas = canvasRef.current;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const width = window.innerWidth;
    const height = window.innerHeight;
    const dpr = Math.min(window.devicePixelRatio || 1, width < 640 ? 1.5 : 2);
    canvas.width = width * dpr;
    canvas.height = height * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const isDark = document.documentElement.getAttribute("data-theme") !== "light";
    const shards = generateGlassShards(width, height, activeOrigin.x, activeOrigin.y, isDark);
    const start = performance.now();
    let rafId = 0;

    const render = (now: number) => {
      const elapsedSec = (now - start) / 1000;
      const totalSec = DURATION_MS / 1000;

      ctx.clearRect(0, 0, width, height);

      for (const s of shards) {
        const localT = Math.max(0, Math.min((elapsedSec - s.delay) / (totalSec - s.delay), 1));
        const ease = 1 - Math.pow(1 - localT, 3);
        const alpha = 1 - Math.pow(localT, 1.7);
        if (alpha <= 0.01) continue;

        ctx.save();
        ctx.globalAlpha = alpha;
        ctx.translate(s.cx + s.vx * ease, s.cy + s.vy * ease);
        ctx.rotate(s.vr * ease);
        ctx.scale(1 - ease * 0.12, 1 - ease * 0.12);
        ctx.translate(-s.cx, -s.cy);

        ctx.beginPath();
        ctx.moveTo(s.points[0][0], s.points[0][1]);
        for (let i = 1; i < s.points.length; i++) {
          ctx.lineTo(s.points[i][0], s.points[i][1]);
        }
        ctx.closePath();

        ctx.fillStyle = s.tint;
        ctx.fill();
        ctx.strokeStyle = s.edge;
        ctx.lineWidth = 1.25;
        ctx.stroke();
        ctx.restore();
      }

      if (elapsedSec < totalSec) {
        rafId = requestAnimationFrame(render);
      } else {
        setActiveOrigin(null);
      }
    };

    rafId = requestAnimationFrame(render);
    return () => cancelAnimationFrame(rafId);
  }, [activeOrigin]);

  return (
    <ShatterContext.Provider value={{ triggerShatter }}>
      {children}
      {mounted &&
        activeOrigin &&
        createPortal(
          <canvas
            ref={canvasRef}
            aria-hidden="true"
            className="pointer-events-none fixed inset-0 z-[9999] h-screen w-screen"
          />,
          document.body,
        )}
    </ShatterContext.Provider>
  );
}
