import { useState } from "react";
import { ChevronLeft } from "../components/glyphs";

/** Round toggle with a caption underneath. */
export function Round({ icon, label, on, disabled, onToggle }: { icon: React.ReactNode; label: string; on: boolean; disabled?: boolean; onToggle: () => void }) {
  return (
    <div className={`qr ${on ? "on" : ""} ${disabled ? "disabled" : ""}`}>
      <button className="qr-btn" onClick={onToggle} disabled={disabled} aria-pressed={on} title={label}>
        {icon}
      </button>
      <span>{label}</span>
    </div>
  );
}

/** Runs an action, remembering the state we asked for until Windows reports it. */
export function useOptimistic() {
  const [pending, setPending] = useState<Record<string, boolean>>({});
  const [error, setError] = useState<string | null>(null);
  const run = async (key: string, want: boolean, fn: () => Promise<unknown>) => {
    setPending((p) => ({ ...p, [key]: want }));
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(String(e));
      setPending((p) => {
        const { [key]: _, ...rest } = p;
        return rest;
      });
    }
    setTimeout(
      () =>
        setPending((p) => {
          const { [key]: _, ...rest } = p;
          return rest;
        }),
      2500,
    );
  };
  return { pending, error, setError, run };
}

export function Header({ title, back, right }: { title: string; back: () => void; right?: React.ReactNode }) {
  return (
    <div className="sub-head">
      <button className="icon-round" onClick={back} aria-label="Back">
        <ChevronLeft size={16} />
      </button>
      <span>{title}</span>
      {right}
    </div>
  );
}

export function Switch({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label?: string }) {
  return <button className={`switch ${on ? "on" : ""}`} onClick={() => onChange(!on)} role="switch" aria-checked={on} aria-label={label} />;
}
