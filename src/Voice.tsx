import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { useAppearance, useConfig } from "./ipc";

type VoiceState = {
  state: "listening" | "thinking" | "ask" | "done" | "unknown" | "error" | "teach";
  heard: string;
  said: string;
  detail: string;
  icon: string;
  undo: boolean;
  takes: number;
};

const COLOURS = ["55,217,195", "63,157,255", "122,107,255", "199,98,242", "255,111,159"];
const TAKES = 3;

/** Light along the bottom edge of the card. It rises with your voice, sweeps
 *  along the edge while Ledge works out the words, and rests low once it has
 *  answered. */
function Edge({ state }: { state: VoiceState["state"] }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const mode = useRef(state);
  mode.current = state;
  const level = useRef(0);
  useEffect(() => {
    const off = listen<number>("voice-level", (e) => (level.current = e.payload));
    return () => {
      off.then((f) => f());
    };
  }, []);
  useEffect(() => {
    const c = ref.current;
    const g = c?.getContext("2d");
    if (!c || !g) return;
    const still = !!document.documentElement.dataset.motion && document.documentElement.dataset.motion !== "full";
    let frame = 0;
    let rise = 0;
    let glow = 0;
    let last = performance.now();
    const draw = (now: number) => {
      const dt = Math.min(0.05, (now - last) / 1000);
      last = now;
      const s = mode.current;
      const hearing = s === "listening" || s === "teach" || s === "ask";
      const dull = s === "unknown" || s === "error";
      const want = hearing ? 0.24 + level.current * 0.76 : s === "thinking" ? 0.3 : 0.14;
      // Quick to rise, slow to fall, like a level meter.
      rise += (want - rise) * (still ? 1 : 1 - Math.exp(-dt * (want > rise ? 16 : 5)));
      glow += ((dull ? 0.35 : 1) - glow) * (still ? 1 : 1 - Math.exp(-dt * 6));
      const k = window.devicePixelRatio || 1;
      const [w, h] = [c.clientWidth, c.clientHeight];
      if (c.width !== Math.round(w * k)) [c.width, c.height] = [Math.round(w * k), Math.round(h * k)];
      g.setTransform(k, 0, 0, k, 0, 0);
      g.clearRect(0, 0, w, h);
      g.globalCompositeOperation = "lighter";
      const t = still ? 0 : now / 1000;
      const sweep = s === "thinking" && !still ? (Math.sin(t * 3.2) + 1) / 2 : -1;
      COLOURS.forEach((rgb, i) => {
        const home = (i + 0.5) / COLOURS.length;
        const x = w * (sweep < 0 ? home + 0.05 * Math.sin(t * (0.5 + i * 0.13) + i * 1.9) : sweep * 0.86 + 0.07 + (home - 0.5) * 0.34);
        const r = h * rise * (0.86 + 0.24 * Math.sin(t * (1.1 + i * 0.27) + i * 2.3));
        const wide = w * (sweep < 0 ? 0.25 : 0.16);
        g.save();
        g.translate(x, h);
        g.scale(wide, Math.max(4, r));
        const p = g.createRadialGradient(0, 0, 0, 0, 0, 1);
        p.addColorStop(0, `rgba(${rgb},${0.62 * glow})`);
        p.addColorStop(0.45, `rgba(${rgb},${0.24 * glow})`);
        p.addColorStop(1, `rgba(${rgb},0)`);
        g.fillStyle = p;
        g.fillRect(-1, -1, 2, 1);
        g.restore();
      });
      const line = g.createLinearGradient(0, 0, w, 0);
      COLOURS.forEach((rgb, i) => line.addColorStop(i / (COLOURS.length - 1), `rgba(${rgb},${0.9 * glow})`));
      g.fillStyle = line;
      g.fillRect(0, h - 2.5, w, 2.5);
      if (!still) frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
    // `state` restarts it for people who turned motion off: one drawing per state.
  }, [state]);
  return <canvas ref={ref} className="vedge" aria-hidden="true" />;
}

/** The voice card above the dock: your words as you say them, then what Ledge did. */
export default function Voice() {
  const [cfg] = useConfig();
  useAppearance(cfg?.appearance);
  const [v, setV] = useState<VoiceState | null>(null);
  useEffect(() => {
    const offs = [
      listen<VoiceState | null>("voice", (e) => setV(e.payload)), // null: the card was hidden
      listen("voice-thinking", () => setV((p) => p && { ...p, state: "thinking" })),
    ];
    return () => offs.forEach((o) => o.then((f) => f()));
  }, []);
  if (!v) return null;
  const top =
    v.state === "listening" ? "Listening" : v.state === "thinking" ? "One moment" : v.state === "teach" ? (v.takes < TAKES ? v.heard : "Voice learned") : v.heard ? `“${v.heard}”` : "Ledge";
  // Words growing as you speak shouldn't blink; a new state fades in.
  const live = v.state === "listening" || v.state === "thinking" ? "live" : `${v.state}:${v.said}:${v.takes}`;
  return (
    <div className={`vcard ${v.state}`} role="status">
      <Edge state={v.state} />
      <div className="vtext" key={live}>
        <small>{top}</small>
        <b className={v.said === "Listening…" ? "hint" : undefined}>{v.said}</b>
        {v.detail && <span>{v.detail}</span>}
      </div>
      {v.state === "teach" && (
        <div className="vdots" aria-hidden="true">
          {Array.from({ length: TAKES }, (_, i) => (
            <i key={i} className={i < v.takes ? "on" : i === v.takes ? "now" : ""} />
          ))}
        </div>
      )}
      {v.state === "done" && v.undo && (
        <button className="vbtn" onClick={() => invoke("voice_undo")}>
          Undo
        </button>
      )}
      {v.state === "ask" && (
        <div className="vbtns">
          <button className="vbtn" onClick={() => invoke("voice_answer", { yes: false })}>
            No
          </button>
          <button className="vbtn yes" onClick={() => invoke("voice_answer", { yes: true })}>
            Yes
          </button>
        </div>
      )}
    </div>
  );
}
