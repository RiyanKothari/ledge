import { useLayoutEffect, useRef } from "react";

const clamp = (v: number) => Math.max(0, Math.min(100, v));

/**
 * A level you push (volume, brightness): light filling a pane of glass, upright
 * (`tall`) or lying down. `value` is 0–100.
 *
 * Dragging never goes through React: the level is written straight to the
 * element, so it stays under the pointer whatever else is updating. Pushing
 * past either end stretches the pane a little; it springs back on release.
 */
export function Tube({
  value,
  onChange,
  icon,
  label,
  name,
  disabled,
  quiet,
  tall,
}: {
  value: number;
  onChange: (v: number) => void;
  icon: React.ReactNode;
  /** Above a lying one, with the percentage. */
  label?: React.ReactNode;
  /** For screen readers. */
  name: string;
  disabled?: boolean;
  /** Muted. */
  quiet?: boolean;
  tall?: boolean;
}) {
  const el = useRef<HTMLDivElement>(null);
  const num = useRef<HTMLSpanElement>(null);
  const now = useRef(value);
  /** Until then, what you set wins over what Windows last reported. */
  const mine = useRef(0);
  /** A press on the icon: a click until it moves. */
  const maybe = useRef<{ x: number; y: number } | null>(null);

  const paint = (v: number) => {
    now.current = v;
    const e = el.current;
    if (!e) return;
    e.style.setProperty("--v", String(v / 100));
    e.setAttribute("aria-valuenow", String(Math.round(v)));
    // What stands on the light turns dark.
    e.toggleAttribute("data-lit", v > 17);
    e.toggleAttribute("data-high", v > 88);
    if (num.current) num.current.textContent = `${Math.round(v)}%`;
  };

  const set = (raw: number) => {
    const v = clamp(raw);
    mine.current = performance.now() + 700;
    paint(v);
    onChange(v);
    const over = raw - v;
    const still = !over || document.documentElement.dataset.motion === "reduced";
    el.current?.style.setProperty("--pull", still ? "0" : (Math.sign(over) * (1 - 1 / (1 + Math.abs(over) / 60))).toFixed(3));
  };

  // Changes from elsewhere (volume keys, another app) flow in once you've let go.
  useLayoutEffect(() => {
    const wait = mine.current - performance.now();
    if (wait <= 0) return paint(value);
    const t = setTimeout(() => paint(value), wait);
    return () => clearTimeout(t);
  }, [value]);

  const at = (e: React.PointerEvent) => {
    const r = el.current!.getBoundingClientRect();
    return tall ? ((r.bottom - e.clientY) / r.height) * 100 : ((e.clientX - r.left) / r.width) * 100;
  };
  const grab = (e: React.PointerEvent<HTMLDivElement>) => {
    maybe.current = null;
    e.currentTarget.setPointerCapture(e.pointerId);
    e.currentTarget.toggleAttribute("data-held", true);
    set(at(e));
  };
  const release = () => {
    maybe.current = null;
    el.current?.toggleAttribute("data-held", false);
    el.current?.style.setProperty("--pull", "0");
  };

  const pane = (
    <div
      ref={el}
      className={`tube ${tall ? "tall" : ""} ${disabled ? "disabled" : ""} ${quiet ? "quiet" : ""}`}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={name}
      aria-orientation={tall ? "vertical" : "horizontal"}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-disabled={disabled}
      title={disabled ? `${name} can't be changed on this display` : undefined}
      onPointerDown={(e) => {
        if (disabled || e.button !== 0) return;
        if ((e.target as Element).closest("button")) maybe.current = { x: e.clientX, y: e.clientY };
        else grab(e);
      }}
      onPointerMove={(e) => {
        if (disabled || !(e.buttons & 1)) return;
        const m = maybe.current;
        if (m && Math.hypot(e.clientX - m.x, e.clientY - m.y) > 5) grab(e);
        else if (e.currentTarget.hasPointerCapture(e.pointerId)) set(at(e));
      }}
      onPointerUp={release}
      onLostPointerCapture={release}
      onWheel={(e) => !disabled && set(clamp(Math.round(now.current) + (e.deltaY < 0 ? 2 : -2)))}
      onKeyDown={(e) => {
        const by = { ArrowRight: 5, ArrowUp: 5, ArrowLeft: -5, ArrowDown: -5 }[e.key];
        if (by && !disabled) {
          e.preventDefault();
          set(clamp(now.current + by));
        }
      }}
    >
      <i className="tube-fill" />
      {tall && <span className="tube-num" ref={num} />}
      <span className="tube-icon">{icon}</span>
    </div>
  );
  if (tall) return pane;
  return (
    <div className="tube-box">
      <div className="tube-head">
        <span>{label}</span>
        <span ref={num} />
      </div>
      {pane}
    </div>
  );
}
