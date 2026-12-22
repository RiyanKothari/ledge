import { useEffect, useLayoutEffect, useRef } from "react";

/** Where the liquid starts: the icon always sits in it, even at 0%. */
const HEAD = 46;
const clamp = (v: number) => Math.max(0, Math.min(100, v));

/**
 * A glass tube of liquid (volume, brightness). `value` is 0–100.
 *
 * Dragging never goes through React: the level is written straight to the
 * element, so it stays under the pointer whatever else is updating. The
 * surface bends with speed and settles like water.
 */
export function Tube({
  value,
  onChange,
  icon,
  label,
  end,
  name,
  disabled,
  quiet,
}: {
  value: number;
  onChange: (v: number) => void;
  icon: React.ReactNode;
  label: React.ReactNode;
  /** Shown instead of the percentage. */
  end?: React.ReactNode;
  /** For screen readers. */
  name: string;
  disabled?: boolean;
  /** Drained of colour (muted). */
  quiet?: boolean;
}) {
  const el = useRef<HTMLDivElement>(null);
  const num = useRef<HTMLSpanElement>(null);
  const now = useRef(value);
  /** Until then, what you set wins over what Windows last reported. */
  const mine = useRef(0);
  const wave = useRef({ x: 0, v: 0, raf: 0, last: 0 });

  const paint = (v: number) => {
    now.current = v;
    el.current?.style.setProperty("--v", String(v / 100));
    el.current?.setAttribute("aria-valuenow", String(Math.round(v)));
    if (num.current) num.current.textContent = `${Math.round(v)}%`;
  };

  // The surface is a spring: a moving level drags it along, then it wobbles to rest.
  const nudge = (by: number) => {
    const w = wave.current;
    w.v += by * 16;
    if (w.raf || document.documentElement.dataset.motion === "reduced") return;
    w.last = performance.now();
    const tick = (t: number) => {
      const dt = Math.min(0.033, (t - w.last) / 1000);
      w.last = t;
      w.v += (-320 * w.x - 13 * w.v) * dt;
      w.x = Math.max(-9, Math.min(13, w.x + w.v * dt));
      el.current?.style.setProperty("--bend", `${Math.max(2, 11 + w.x).toFixed(2)}px`);
      if (Math.abs(w.x) < 0.05 && Math.abs(w.v) < 0.5) {
        w.x = w.v = w.raf = 0;
        el.current?.style.removeProperty("--bend");
      } else w.raf = requestAnimationFrame(tick);
    };
    w.raf = requestAnimationFrame(tick);
  };
  useEffect(() => () => cancelAnimationFrame(wave.current.raf), []);

  const set = (v: number) => {
    v = clamp(v);
    mine.current = performance.now() + 700;
    nudge(v - now.current);
    paint(v);
    onChange(v);
  };

  // Changes from elsewhere (volume keys, another app) flow in once you've let go.
  useLayoutEffect(() => {
    const wait = mine.current - performance.now();
    if (wait <= 0) {
      if (Math.abs(value - now.current) > 0.4) nudge((value - now.current) / 2);
      return paint(value);
    }
    const t = setTimeout(() => paint(value), wait);
    return () => clearTimeout(t);
  }, [value]);

  const at = (x: number) => {
    const r = el.current!.getBoundingClientRect();
    return ((x - r.left - HEAD) / (r.width - HEAD)) * 100;
  };
  return (
    <div
      ref={el}
      className={`tube ${disabled ? "disabled" : ""} ${quiet ? "quiet" : ""}`}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={name}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-disabled={disabled}
      onPointerDown={(e) => {
        if (disabled || e.button !== 0 || (e.target as Element).closest("button")) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        set(at(e.clientX));
      }}
      onPointerMove={(e) => {
        if (!disabled && e.buttons & 1 && e.currentTarget.hasPointerCapture(e.pointerId)) set(at(e.clientX));
      }}
      onWheel={(e) => !disabled && set(Math.round(now.current) + (e.deltaY < 0 ? 2 : -2))}
      onKeyDown={(e) => {
        const by = { ArrowRight: 5, ArrowUp: 5, ArrowLeft: -5, ArrowDown: -5 }[e.key];
        if (by && !disabled) {
          e.preventDefault();
          set(now.current + by);
        }
      }}
    >
      <i className="tube-fill" />
      <span className="tube-icon">{icon}</span>
      <span className="tube-label">{label}</span>
      {end ? <span className="tube-num">{end}</span> : <span className="tube-num" ref={num} />}
    </div>
  );
}
