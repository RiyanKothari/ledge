import { useEffect, useRef, useState } from "react";
import { batteryOf, connectedPhone, Ring } from "../components/DockWidgets";
import { Bolt } from "../components/glyphs";
import { call, fmtSpan, useChannel, type BatteryInfo, type Controls, type PanelInfo, type PhoneState, type SystemStats } from "../ipc";
import { Switch, useOptimistic } from "./controls";

const levelColor = (level: number, charging = false) => (charging || level > 30 ? "var(--green)" : level > 15 ? "var(--amber)" : "var(--red)");

/** The maker's own app, for laptops whose charge limit Ledge can't set. */
const LIMIT_APPS = /vantage|myasus|myhp|dell|acersense|predatorsense|nitrosense|msi center|samsung settings|galaxy book|surface|lg control/i;

const SAVER = [0, 10, 20, 30, 40, 50];
const SCREEN = [1, 2, 3, 5, 10, 15, 30, 0];
const SLEEP = [1, 2, 3, 5, 10, 15, 30, 60, 120, 0];

const minutes = (m: number) => (m === 0 ? "Never" : m < 60 ? `${m} min` : `${m / 60} h`.replace(".5", "½"));

/** − value +, along `steps`. Sent once the tapping stops. */
function Stepper({ name, hint, value, steps, show, onSet }: { name: string; hint?: string; value: number; steps: number[]; show: (v: number) => string; onSet: (v: number) => void }) {
  const [mine, setMine] = useState<number | null>(null);
  const timer = useRef(0);
  useEffect(() => setMine(null), [value]);
  const v = mine ?? value;
  // The PC's own value may sit between two of ours: go to the next one in that direction.
  const rank = (x: number) => (x === 0 && steps[0] !== 0 ? Infinity : x);
  const down = steps.filter((s) => rank(s) < rank(v)).pop();
  const up = steps.find((s) => rank(s) > rank(v));
  const go = (to: number | undefined) => {
    if (to === undefined) return;
    setMine(to);
    clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      onSet(to);
      // Refused or ignored: show what the PC really has again.
      timer.current = window.setTimeout(() => setMine(null), 4000);
    }, 450);
  };
  return (
    <div className="bp-row">
      <span className="row-text">
        <b>{name}</b>
        {hint && <small>{hint}</small>}
      </span>
      <span className="bp-step">
        <button onClick={() => go(down)} disabled={down === undefined} aria-label={`${name}: less`}>
          −
        </button>
        <b aria-live="polite">{show(v)}</b>
        <button onClick={() => go(up)} disabled={up === undefined} aria-label={`${name}: more`}>
          +
        </button>
      </span>
    </div>
  );
}

function Gauge({ level, color, charging, faded, name, note }: { level: number | null; color: string; charging?: boolean; faded?: boolean; name: string; note: string }) {
  return (
    <div className={`bp-gauge ${faded ? "faded" : ""}`}>
      <Ring pct={level ?? 0} size={92} stroke={8} color={color}>
        <span className="bp-pct">
          {charging && <Bolt size={13} />}
          {level != null ? `${level}%` : "—"}
        </span>
      </Ring>
      <b title={name}>{name}</b>
      <small>{note}</small>
    </div>
  );
}

function laptopNote(plugged: boolean, i: BatteryInfo | null, percent: number): string {
  if (i?.status === "charging") return i.minutes && i.charge !== "limit" ? `Full in ${fmtSpan(i.minutes * 60_000)}` : "Charging";
  if (!plugged) return i?.minutes ? `${fmtSpan(i.minutes * 60_000)} left` : "On battery";
  if (percent >= 99) return "Fully charged";
  return i?.charge === "limit" ? "Held at the limit" : "Plugged in";
}

export function BatteryPanel() {
  const s = useChannel<SystemStats>("system");
  const i = useChannel<BatteryInfo>("battery");
  const c = useChannel<Controls>("controls");
  const phone = useChannel<PhoneState>("phone");
  const panels = useChannel<PanelInfo>("panels");
  const { pending, error, setError, run } = useOptimistic();
  const [mode, setMode] = useState<string | null>(null);
  useEffect(() => setMode(null), [i?.charge]);

  const b = s?.battery;
  const dev = connectedPhone(c);
  const paired = dev ?? c?.btDevices.find((d) => d.kind === "phone") ?? null;
  const phoneLevel = batteryOf(phone, paired?.name);
  const others = (phone?.batteries ?? []).filter((x) => x.name !== paired?.name && c?.btDevices.some((d) => d.connected && d.name === x.name));
  const maker = panels?.apps.find((a) => LIMIT_APPS.test(a.name));
  const charge = mode ?? i?.charge ?? null;
  const saver = pending.saver ?? c?.energySaver ?? false;

  const set = (what: string, value: string | number) => call.batterySet(what, String(value)).catch((e) => setError(String(e)));
  const setCharge = async (m: string) => {
    if (m === charge) return;
    setMode(m);
    setError(null);
    try {
      await call.batterySet("charge", m);
    } catch (e) {
      setError(String(e));
      setMode(null);
    }
  };

  return (
    <div className="bp">
      <div className="bp-top">
        {b && <Gauge level={b.percent} charging={b.charging} color={levelColor(b.percent, b.charging)} name="This laptop" note={laptopNote(b.charging, i, b.percent)} />}
        <Gauge
          level={phoneLevel}
          color={phoneLevel == null ? "var(--dim)" : levelColor(phoneLevel)}
          faded={!dev}
          name={paired?.name.replace(/^.*?['’]s\s+/, "") ?? "Your phone"}
          note={dev ? (phoneLevel != null ? "Connected" : "No reading yet") : paired ? (phoneLevel != null ? "Last reading · not connected" : "Not connected") : "Pair it in Bluetooth"}
        />
      </div>
      {!dev && (
        <button className="link center" onClick={() => call.launch("ms-settings:bluetooth")}>
          Connect your phone by Bluetooth…
        </button>
      )}
      {others.length > 0 && (
        <div className="pp-devs">
          {others.map((x) => (
            <div key={x.name} className="pp-dev">
              <Ring pct={x.level} size={30} stroke={3} color={levelColor(x.level)}>
                <span className="ring-num">{x.level}</span>
              </Ring>
              <span>{x.name}</span>
            </div>
          ))}
        </div>
      )}
      {error && <div className="cc-error">{error}</div>}

      <div className="dv-h">Charge up to</div>
      {charge ? (
        <>
          <div className="dv-rates bp-modes">
            {[["limit", "About 80%"], ["full", "100%"], ...(i?.canRapid ? [["rapid", "100%, fast"]] : [])].map(([m, text]) => (
              <button key={m} className={`chip ${charge === m ? "on" : ""}`} aria-pressed={charge === m} onClick={() => setCharge(m)}>
                {text}
              </button>
            ))}
          </div>
          <p className="bp-note">
            {charge === "limit"
              ? `The laptop stops itself near 80% (60% on some models), so the battery ages slower.${b && b.percent > 85 ? " It drops to the limit as you use it unplugged." : ""}`
              : charge === "rapid"
                ? "Fills quickest. Harder on the battery if you do it every day."
                : "Fills all the way at normal speed."}
          </p>
        </>
      ) : maker ? (
        <button className="chip bp-maker" onClick={() => (call.launch(maker.id), call.flyoutClose())}>
          Set it in {maker.name}
        </button>
      ) : (
        <p className="bp-note">This laptop only lets its maker's own app or BIOS set a charge limit.</p>
      )}

      <div className="dv-h">On battery</div>
      <div className="bp-card">
        <div className="bp-row">
          <span className="row-text">
            <b>Energy saver</b>
            <small>Dims the screen and slows background apps</small>
          </span>
          <Switch on={saver} label="Energy saver" onChange={(v) => run("saver", v, () => call.energySaver(v))} />
        </div>
        {i?.saverAt != null && <Stepper name="Turn it on at" value={i.saverAt} steps={SAVER} show={(v) => (v === 0 ? "Never" : `${v}%`)} onSet={(v) => set("saver-at", v)} />}
        {i?.screenOff != null && <Stepper name="Screen off after" value={i.screenOff} steps={SCREEN} show={minutes} onSet={(v) => set("screen-off", v)} />}
        {i?.sleep != null && <Stepper name="Sleep after" value={i.sleep} steps={SLEEP} show={minutes} onSet={(v) => set("sleep", v)} />}
      </div>

      <div className="bp-foot">
        <span>{[i?.health != null && `Battery health ${i.health}%`, i?.watts != null && `${i.watts} W ${i.status === "charging" ? "in" : "out"}`].filter(Boolean).join(" · ")}</span>
        <button className="link" onClick={() => call.launch("ms-settings:powersleep")}>
          More…
        </button>
      </div>
    </div>
  );
}
