// The Control Center's per-PC parts: tiles and a Display page built from what
// Windows reports on this PC (panels.rs). Whatever isn't there isn't drawn.

import { useEffect, useState } from "react";
import {
  Bars,
  Camera,
  Captions,
  Cast,
  Check,
  Contrast,
  Gauge,
  Hotspot,
  Keyboard,
  Leaf,
  Moon,
  Person,
  Plane,
  Project,
  Rotate,
  Shield,
  SunIcon,
} from "../components/glyphs";
import { Tube } from "../components/Tube";
import { call, sendBrightness, useChannel, useConfig, useIcon, type AppEntry, type Controls, type PanelInfo, type PanelScreen } from "../ipc";
import { Header, Round, Switch, useOptimistic } from "./controls";

/** Factory profile names, spelled the way people know them. */
const PROFILES: Record<string, string> = { adobergb: "Adobe RGB", dcip3: "DCI-P3", displayp3: "Display P3", rec709: "Rec. 709", srgb: "sRGB", default: "Factory default", native: "Native (most vivid)" };
export const profileLabel = (name: string) => PROFILES[name.toLowerCase().replace(/[^a-z0-9]/g, "")] ?? name;

const MODE = { efficient: "Efficient", balanced: "Balanced", performance: "Performance" } as const;
const NEXT_MODE = { efficient: "balanced", balanced: "performance", performance: "efficient" } as const;

/** "120 Hz · HDR": what the Display button says. */
export function screenSummary(s: PanelScreen): string {
  const now = s.profiles.find((p) => p.id === s.profile);
  return [s.rate > 1 && `${s.rate} Hz`, s.hdr ? "HDR" : s.profiles.length > 1 && now && !/default/i.test(now.name) && profileLabel(now.name).replace(/ \(.*/, "")].filter(Boolean).join(" · ");
}

type Tile = { id: string; label: string; icon: React.ReactNode; on: boolean; disabled?: boolean; act: () => void };

/** Quick settings: the basics, then whatever else this PC has. */
export function Tiles({ c, editing }: { c: Controls; editing: boolean }) {
  const p = useChannel<PanelInfo>("panels");
  const [cfg, saveCfg] = useConfig();
  const { pending, error, run } = useOptimistic();
  const val = (k: string, real: boolean) => (k in pending ? pending[k] : real);
  const flip = (id: string, real: boolean, fn: (v: boolean) => Promise<unknown>) => ({ on: val(id, real), act: () => run(id, !val(id, real), () => fn(!val(id, real))) });
  const panel = (id: string, real: boolean) => flip(id, real, (v) => call.panelSet(id, v ? "on" : "off"));
  /** Windows' own picker opens in place of this panel. */
  const opens = (what: string) => ({ on: false, act: () => void call.flyoutClose().then(() => call.panelSet(what, "")) });
  const page = (uri: string) => ({ on: false, act: () => void call.launch(uri) });

  const tiles: Tile[] = [
    { id: "flight", label: "Flight", icon: <Plane size={18} />, ...flip("flight", c.flight, call.flight) },
    { id: "saver", label: "Saver", icon: <Leaf size={18} />, ...flip("saver", c.energySaver, call.energySaver) },
    { id: "night", label: "Night light", icon: <SunIcon size={18} />, disabled: c.nightLight == null, ...flip("night", !!c.nightLight, call.nightLight) },
    { id: "focus", label: "Focus", icon: <Moon size={18} />, on: !!cfg?.dnd, act: () => cfg && saveCfg({ ...cfg, dnd: !cfg.dnd }) },
    { id: "access", label: "Access", icon: <Person size={18} />, ...page("ms-settings:easeofaccess") },
  ];
  if (p) {
    const mode = p.powerMode;
    if (mode) tiles.push({ id: "power", label: MODE[mode], icon: <Gauge size={18} />, on: mode !== "balanced", act: () => run("power", true, () => call.panelSet("power", NEXT_MODE[mode])) });
    if (p.hotspot != null) tiles.push({ id: "hotspot", label: "Hotspot", icon: <Hotspot size={18} />, ...panel("hotspot", p.hotspot) });
    tiles.push({ id: "dark", label: "Dark mode", icon: <Contrast size={18} />, ...panel("dark", p.dark) });
    if (p.cast) tiles.push({ id: "cast", label: "Cast", icon: <Cast size={18} />, ...opens("cast") });
    tiles.push({ id: "project", label: "Project", icon: <Project size={18} />, ...opens("project") });
    if (p.captions != null) tiles.push({ id: "captions", label: "Captions", icon: <Captions size={18} />, ...panel("captions", p.captions) });
    if (p.keyboard) tiles.push({ id: "keyboard", label: p.keyboard, icon: <Keyboard size={18} />, ...opens("keyboard") });
    if (p.cameraEffects) tiles.push({ id: "camera", label: "Camera", icon: <Camera size={18} />, ...page("ms-settings:camera") });
    if (p.vpn) tiles.push({ id: "vpn", label: "VPN", icon: <Shield size={18} />, ...page("ms-settings:network-vpn") });
    if (p.rotation) tiles.push({ id: "rotation", label: "Rotation", icon: <Rotate size={18} />, ...page("ms-settings:display") });
  }

  const hidden = cfg?.controlHidden ?? [];
  const toggle = (id: string) => cfg && saveCfg({ ...cfg, controlHidden: hidden.includes(id) ? hidden.filter((x) => x !== id) : [...hidden, id] });
  const shown = tiles.filter((t) => editing || !hidden.includes(t.id));
  const apps = (p?.apps ?? []).filter((a) => editing || !hidden.includes(a.id));
  return (
    <>
      {error && <div className="cc-error">{error}</div>}
      {editing && <p className="cx-tip">Tap a tile to show or hide it. Only what this PC has is listed.</p>}
      {shown.length > 0 && (
        <div className={`cx-card cx-quick ${editing ? "editing" : ""}`}>
          {shown.map((t) => (
            <Round
              key={t.id}
              icon={t.icon}
              label={t.label}
              on={editing ? !hidden.includes(t.id) : t.on}
              disabled={!editing && t.disabled}
              onToggle={() => (editing ? toggle(t.id) : t.act())}
            />
          ))}
        </div>
      )}
      {apps.length > 0 && (
        <div className={`cx-card cx-quick cx-apps ${editing ? "editing" : ""}`}>
          {apps.map((a) => (
            <MakerApp key={a.id} a={a} faded={editing && hidden.includes(a.id)} onOpen={() => (editing ? toggle(a.id) : call.launch(`shell:AppsFolder\\${a.id}`).then(() => call.flyoutClose()))} />
          ))}
        </div>
      )}
    </>
  );
}

/** The PC maker's own control app, in its own icon. */
function MakerApp({ a, faded, onOpen }: { a: AppEntry; faded: boolean; onOpen: () => void }) {
  const src = useIcon(`shell:AppsFolder\\${a.id}`);
  return (
    <div className={`qr ${faded ? "disabled" : ""}`}>
      <button className="qr-btn" onClick={onOpen} title={a.name} aria-label={a.name}>
        {src ? <img src={src} alt="" draggable={false} /> : a.name.charAt(0)}
      </button>
      <span>{a.name}</span>
    </div>
  );
}

function ScreenCard({ s, busy, set }: { s: PanelScreen; busy: string | null; set: (what: "rate" | "hdr" | "auto-colour" | "profile", value: string) => void }) {
  return (
    <>
      {s.rates.length > 1 && (
        <>
          <h4 className="dv-h">Refresh rate</h4>
          <div className="dv-rates">
            {s.rates.map((r) => (
              <button key={r} className={`chip ${r === s.rate ? "on" : ""}`} disabled={!!busy} onClick={() => set("rate", String(r))}>
                {r} Hz
              </button>
            ))}
          </div>
        </>
      )}
      {(s.hdr != null || s.autoColour != null) && (
        <ul className="list dv-switches">
          {s.hdr != null && (
            <li className="row">
              <div className="row-main">
                <span className="row-text">
                  <b>HDR</b>
                  <small>Brighter highlights in HDR films and games. Uses more battery.</small>
                </span>
                <Switch label="HDR" on={busy === "hdr" ? !s.hdr : s.hdr} onChange={(v) => set("hdr", v ? "on" : "off")} />
              </div>
            </li>
          )}
          {s.autoColour != null && (
            <li className="row">
              <div className="row-main">
                <span className="row-text">
                  <b>Automatic colour</b>
                  <small>Windows keeps colours accurate in every app.</small>
                </span>
                <Switch label="Automatic colour" on={busy === "auto-colour" ? !s.autoColour : s.autoColour} onChange={(v) => set("auto-colour", v ? "on" : "off")} />
              </div>
            </li>
          )}
        </ul>
      )}
      {s.profiles.length > 1 && (
        <>
          <h4 className="dv-h">Colour profile</h4>
          {s.hdr ? (
            <p className="empty">HDR sets its own colours. Turn it off to choose a profile.</p>
          ) : (
            <ul className="list dv-profiles">
              {s.profiles.map((p) => (
                <li key={p.id} className={`row ${p.id === s.profile ? "active" : ""}`}>
                  <button className="row-main" disabled={!!busy} onClick={() => set("profile", p.id)}>
                    <span className="row-text">
                      <b>{profileLabel(p.name)}</b>
                    </span>
                    {p.id === s.profile && <Check size={15} />}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </>
  );
}

export function DisplayView({ c, back }: { c: Controls; back: () => void }) {
  const p = useChannel<PanelInfo>("panels");
  const bright = useChannel<number>("brightness") ?? c.brightness;
  const [pick, setPick] = useState(0);
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  // Windows has answered: whatever we were waiting for is on screen.
  useEffect(() => setBusy(null), [p]);
  const s = p?.screens[Math.min(pick, p.screens.length - 1)];
  const set = async (what: "rate" | "hdr" | "auto-colour" | "profile", value: string) => {
    if (!s) return;
    setBusy(what);
    setMsg(null);
    try {
      await call.screenSet(s.id, what, value);
    } catch (e) {
      setMsg(String(e));
      setBusy(null);
    }
    setTimeout(() => setBusy(null), 2500);
  };
  return (
    <div className="sub">
      <Header title="Display" back={back} />
      {p && p.screens.length > 1 && (
        <div className="dv-rates dv-pick">
          {p.screens.map((x, i) => (
            <button key={x.id} className={`chip ${x === s ? "on" : ""}`} onClick={() => setPick(i)}>
              {x.name}
            </button>
          ))}
        </div>
      )}
      {bright != null && (!s || s.builtIn) && <Tube name="Brightness" value={bright} icon={<SunIcon size={18} />} label="Brightness" onChange={sendBrightness} />}
      {msg && <div className="cc-error">{msg}</div>}
      {s && <ScreenCard s={s} busy={busy} set={set} />}
      <button className="link center" onClick={() => call.launch("ms-settings:display")}>
        More in Windows settings…
      </button>
    </div>
  );
}

export const DisplayIcon = Bars;
