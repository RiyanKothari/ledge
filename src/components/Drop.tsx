import { useEffect, useRef } from "react";

const SPOTS = ".app, .start, .mic, .card, .clock-tile";

/**
 * A drop of glass that glides to whatever the pointer is on, stretching as it
 * goes. It animates only while it's moving; at rest it costs nothing.
 */
export function Drop({ on }: { on: React.RefObject<HTMLDivElement | null> }) {
  const el = useRef<HTMLElement>(null);
  useEffect(() => {
    const dock = on.current;
    const drop = el.current;
    if (!dock || !drop) return;
    // Spring state: centre, width and height of the drop.
    const p = { x: 0, w: 42, h: 42, vx: 0, vw: 0 };
    let goal = { x: 0, y: 0, w: 42, h: 42, r: 11 };
    let spot: Element | null = null;
    let raf = 0;
    let last = 0;

    const draw = () => {
      const stretch = Math.min(0.28, Math.abs(p.vx) / 5200);
      drop.style.width = `${p.w.toFixed(1)}px`;
      drop.style.height = `${p.h.toFixed(1)}px`;
      drop.style.transform = `translate(${(p.x - p.w / 2).toFixed(2)}px, ${(goal.y - p.h / 2).toFixed(2)}px) scale(${1 + stretch}, ${1 - stretch * 0.7})`;
    };
    const tick = (t: number) => {
      const dt = Math.min(0.033, (t - last) / 1000);
      last = t;
      p.vx += ((goal.x - p.x) * 520 - p.vx * 33) * dt;
      p.vw += ((goal.w - p.w) * 520 - p.vw * 33) * dt;
      p.x += p.vx * dt;
      p.w = Math.max(20, p.w + p.vw * dt);
      p.h += (goal.h - p.h) * Math.min(1, dt * 18);
      const still = Math.abs(goal.x - p.x) + Math.abs(goal.w - p.w) + Math.abs(goal.h - p.h) < 0.3 && Math.abs(p.vx) + Math.abs(p.vw) < 4;
      if (still) Object.assign(p, { x: goal.x, w: goal.w, h: goal.h, vx: 0, vw: 0 });
      draw();
      raf = still ? 0 : requestAnimationFrame(tick);
    };

    const over = (e: PointerEvent) => {
      const next = (e.target as Element).closest?.(SPOTS) ?? null;
      if (next === spot) return;
      const fresh = !spot;
      spot = next;
      drop.classList.toggle("show", !!next);
      if (!next) return;
      const d = dock.getBoundingClientRect();
      const r = next.getBoundingClientRect();
      goal = { x: r.left - d.left + r.width / 2, y: r.top - d.top + r.height / 2, w: r.width, h: r.height, r: parseFloat(getComputedStyle(next).borderRadius) || 12 };
      drop.style.borderRadius = `${goal.r}px`;
      if (fresh || document.documentElement.dataset.motion === "reduced") {
        Object.assign(p, { x: goal.x, w: goal.w, h: goal.h, vx: 0, vw: 0 });
        draw();
      } else if (!raf) {
        last = performance.now();
        raf = requestAnimationFrame(tick);
      }
    };
    const out = () => {
      spot = null;
      drop.classList.remove("show");
    };
    dock.addEventListener("pointerover", over);
    dock.addEventListener("pointerleave", out);
    return () => {
      cancelAnimationFrame(raf);
      dock.removeEventListener("pointerover", over);
      dock.removeEventListener("pointerleave", out);
    };
  }, []);
  // The lane clips it, so a springy overshoot never makes the dock measure wider.
  return (
    <div className="drop-lane" aria-hidden>
      <i className="drop" ref={el} />
    </div>
  );
}
