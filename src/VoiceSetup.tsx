import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { useChannel } from "./ipc";

type Models = { state: "missing" | "downloading" | "ready" | "error"; done: number; total: number; error: string };

const mb = (n: number) => Math.round(n / 1_000_000);

/** The voice models' download, then teaching Ledge your voice (Settings and the
 *  welcome tour). Shown while voice is on. */
export default function VoiceSetup() {
  const m = useChannel<Models>("voice-models");
  const samples = useChannel<number>("voice-samples") ?? 0;
  const [problem, setProblem] = useState("");
  const was = useRef<string | undefined>(undefined);
  const known = samples >= 3;
  const teach = () => invoke("voice_teach").then(() => setProblem("")).catch((e) => setProblem(String(e)));

  // Straight on to your voice once a download you're watching has finished.
  useEffect(() => {
    if (was.current === "downloading" && m?.state === "ready" && !known) teach();
    was.current = m?.state;
  }, [m?.state, known]);

  if (!m) return null;
  if (m.state !== "ready") {
    const busy = m.state === "downloading";
    return (
      <div className="row">
        <span>
          Better hearing
          <small>
            {busy
              ? `Downloading the voice models: ${mb(m.done)} of ${mb(m.total)} MB. You can carry on, and use voice meanwhile.`
              : m.state === "error"
                ? `The download stopped: ${m.error}. It picks up where it left off.`
                : `A one-time ${mb(m.total)} MB download from Hugging Face. Ledge then understands everyday words and learns to recognise your voice. It all runs on this PC.`}
          </small>
          {busy && (
            <div className="vm-bar" role="progressbar" aria-valuenow={mb(m.done)} aria-valuemax={mb(m.total)}>
              <i style={{ width: `${(100 * m.done) / m.total}%` }} />
            </div>
          )}
        </span>
        <button className="ghost" onClick={() => invoke("voice_models", { on: !busy })}>
          {busy ? "Stop" : m.state === "error" ? "Try again" : "Download"}
        </button>
      </div>
    );
  }
  return (
    <div className="row">
      <span>
        {known ? "Ledge knows your voice" : "Teach Ledge your voice"}
        <small>
          {problem ||
            (known
              ? "It wakes for you, and ignores videos and most other voices. The recordings stay on this PC."
              : "Say “Hey Ledge” three times. After that it wakes for you, and ignores videos and most other voices.")}
        </small>
      </span>
      <div className="vm-btns">
        {known && (
          <button className="ghost" onClick={() => invoke("voice_forget")}>
            Forget
          </button>
        )}
        <button className="ghost" onClick={teach}>
          {known ? "Redo" : "Start"}
        </button>
      </div>
    </div>
  );
}
