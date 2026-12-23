import { useEffect, useState } from "react";
import { ChatTile } from "./components/glyphs";
import { agoWords, call, useIcon, type Config, type NotifApp } from "./ipc";
import { Segmented } from "./Settings";

type Rules = Config["notifApps"];
type Rule = "on" | "quiet" | "off";

function AppRow({ a, rule, onChange }: { a: NotifApp; rule: Rule; onChange: (r: Rule) => void }) {
  const icon = useIcon(a.phone || a.key === "whatsapp" ? null : `shell:AppsFolder\\${a.aumid}`);
  const about = [a.phone && "From your phone", a.at > 0 && `Last one ${agoWords(a.at)}`].filter(Boolean).join(" · ");
  return (
    <div className={`row na-row ${rule === "off" ? "off" : ""}`}>
      {a.key === "whatsapp" ? <ChatTile size={28} /> : icon ? <img src={icon} alt="" /> : <span className="app-fallback">{a.name.charAt(0).toUpperCase()}</span>}
      <span>
        {a.name}
        {(about || a.offInWindows) && <small>{a.offInWindows ? "Turned off in Windows settings" : about}</small>}
      </span>
      {a.offInWindows ? (
        <button className="ghost" onClick={() => call.launch("ms-settings:notifications")}>
          Open Windows settings
        </button>
      ) : (
        <Segmented value={rule} options={[["on", "Banners"], ["quiet", "Quiet"], ["off", "Off"]]} onChange={onChange} />
      )}
    </div>
  );
}

/** Settings → Notifications: what each app may do. */
export default function NotifApps({ rules, onChange }: { rules: Rules; onChange: (r: Rules) => void }) {
  const [apps, setApps] = useState<NotifApp[] | null>(null);
  const [q, setQ] = useState("");
  useEffect(() => {
    call.notifApps().then(setApps, () => setApps([]));
  }, []);
  if (!apps) return <p className="hint">Looking for your apps…</p>;
  const find = q.trim().toLowerCase();
  // An app you silenced that Windows no longer lists: still here, so it can be turned back on.
  const known = new Set(apps.map((a) => a.key));
  const lost = Object.keys(rules).filter((k) => !known.has(k)).map((k): NotifApp => ({ key: k, name: k.charAt(0).toUpperCase() + k.slice(1), aumid: "", phone: false, offInWindows: false, at: 0 }));
  const list = [...apps, ...lost].filter((a) => a.key.includes(find));
  const put = (key: string, r: Rule) => {
    const { [key]: _, ...rest } = rules;
    onChange(r === "on" ? rest : { ...rest, [key]: r });
  };
  return (
    <>
      <p className="hint">Quiet apps are listed in the notification centre without a banner. Apps that are off show nowhere in Ledge. The WhatsApp widget has its own switch under Widgets.</p>
      <input className="na-find" value={q} onChange={(e) => setQ(e.target.value)} placeholder="Find an app" spellCheck={false} />
      <div className="card-group">
        {list.map((a) => (
          <AppRow key={a.key} a={a} rule={rules[a.key] ?? "on"} onChange={(r) => put(a.key, r)} />
        ))}
        {!list.length && <div className="row">No app by that name.</div>}
      </div>
    </>
  );
}
