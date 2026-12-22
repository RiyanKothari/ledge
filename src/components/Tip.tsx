import { invoke } from "@tauri-apps/api/core";
import { useLayoutEffect, useRef } from "react";
import { fmtRate, shortOutput, signalWord, useChannel, useVolume, type Controls, type PhoneState, type SystemStats } from "../ipc";
import { Bluetooth, Device, Ethernet, Gamepad, Headphones, Offline, Phone, Plane, Speaker, WifiLevel } from "./glyphs";

export type TipKind = "wifi" | "bt" | "volume";

const BT_ICON = { audio: Headphones, phone: Phone, input: Gamepad, computer: Device, other: Device };

function Row({ icon, title, sub, right }: { icon: React.ReactNode; title: string; sub?: string; right?: string }) {
  return (
    <div className="tip-row">
      <span className="tip-icon">{icon}</span>
      <span className="tip-text">
        <b>{title}</b>
        {sub && <small>{sub}</small>}
      </span>
      {right && <em>{right}</em>}
    </div>
  );
}

/** What the pointer is on in the dock's Wi-Fi / Bluetooth / volume cluster. */
export function Tip({ kind }: { kind: TipKind }) {
  const ref = useRef<HTMLDivElement>(null);
  const c = useChannel<Controls>("controls");
  const s = useChannel<SystemStats>("system");
  const phone = useChannel<PhoneState>("phone");
  const vol = useVolume();

  // Rust sizes the window to this, then shows it. Again whenever the size changes.
  const sent = useRef("");
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || (kind === "volume" ? !vol : !c)) return;
    const size = `${kind} ${el.offsetWidth} ${el.offsetHeight}`;
    if (size === sent.current) return;
    sent.current = size;
    invoke("tip_place", { width: el.offsetWidth, height: el.offsetHeight });
  });

  let body: React.ReactNode = null;
  if (kind === "volume" && vol) {
    const pct = Math.round(vol.level * 100);
    const out = c?.outputs.find((o) => o.default);
    body = (
      <>
        <Row icon={<Speaker size={18} level={vol.level} muted={vol.muted} />} title={vol.muted ? "Muted" : `Volume ${pct}%`} sub={out ? shortOutput(out.name) : undefined} />
        <div className="tip-bar">
          <i style={{ transform: `scaleX(${vol.muted ? 0 : vol.level})` }} />
        </div>
      </>
    );
  } else if (kind === "wifi" && c) {
    const speed = s ? `↓ ${fmtRate(s.netDown)}   ↑ ${fmtRate(s.netUp)}` : undefined;
    body = c.flight ? (
      <Row icon={<Plane size={18} />} title="Flight mode" sub="Wi-Fi and Bluetooth are off" />
    ) : c.wifi.connected ? (
      <Row icon={<WifiLevel signal={c.wifi.signal} size={18} />} title={c.wifi.ssid || "Wi-Fi"} sub={`${signalWord(c.wifi.signal)} · ${speed ?? "Connected"}`} />
    ) : s?.netKind === "ethernet" ? (
      <Row icon={<Ethernet size={18} />} title="Ethernet" sub={speed ?? "Connected"} />
    ) : (
      <Row icon={<Offline size={18} />} title={c.wifiOn ? "Not connected" : "Wi-Fi is off"} sub={c.wifiOn ? "Click to choose a network" : undefined} />
    );
  } else if (kind === "bt" && c) {
    const on = [...new Map(c.btDevices.filter((d) => d.connected).map((d) => [d.name, d])).values()];
    body = !c.bluetoothOn ? (
      <Row icon={<Bluetooth size={18} />} title="Bluetooth is off" />
    ) : on.length === 0 ? (
      <Row icon={<Bluetooth size={18} />} title="No devices connected" sub="Bluetooth is on" />
    ) : (
      on.map((d) => {
        const Icon = BT_ICON[d.kind] ?? Device;
        const level = phone?.batteries.find((b) => b.name === d.name)?.level;
        return <Row key={d.name} icon={<Icon size={18} />} title={d.name} sub="Connected" right={level != null ? `${level}%` : undefined} />;
      })
    );
  }
  return (
    <div className="tip" ref={ref} key={kind}>
      {body}
    </div>
  );
}
