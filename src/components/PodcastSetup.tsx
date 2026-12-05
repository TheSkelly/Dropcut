import { useState } from "react";
import { api, fileName, pickMedia } from "../api";
import type { Progress } from "../types";

type Run = <T>(task: Progress["task"], message: string, fn: () => Promise<T>) => Promise<T | undefined>;

interface Props {
  busy: boolean;
  run: Run;
  /** Called with the finished video so it can be opened in the editor. */
  onDone: (path: string) => void;
}

interface Speaker {
  camera: string;
  mic: string;
}

/** Start-screen setup for a podcast recorded with one camera and microphone per speaker. */
export function PodcastSetup({ busy, run, onDone }: Props) {
  const [open, setOpen] = useState(false);
  const [speakers, setSpeakers] = useState<Speaker[]>([
    { camera: "", mic: "" },
    { camera: "", mic: "" },
  ]);
  const [wide, setWide] = useState("");

  const choose = async (apply: (path: string) => void) => {
    const p = await pickMedia();
    if (p) apply(p);
  };
  const update = (i: number, patch: Partial<Speaker>) =>
    setSpeakers((s) => s.map((x, j) => (j === i ? { ...x, ...patch } : x)));

  const ready = speakers.every((s) => s.camera);

  const build = async () => {
    const path = await run("export", "Listening to each microphone", () =>
      api.composePodcast({ cameras: speakers.map((s) => s.camera), mics: speakers.map((s) => s.mic), wide: wide || null }),
    );
    if (path) onDone(path);
  };

  if (!open) {
    return (
      <div className="link-open">
        <button className="ghost" onClick={() => setOpen(true)}>
          Podcast with a camera and microphone per speaker...
        </button>
      </div>
    );
  }

  return (
    <div className="podcast-setup">
      <h3>Podcast: switch cameras by who is talking</h3>
      <p className="muted">
        Pick each speaker's camera, and their microphone if it is a separate file. All recordings must start at the same
        moment. The result is one video you can then cut, caption or turn into shorts.
      </p>
      {speakers.map((s, i) => (
        <div key={i} className="speaker-row">
          <b>Speaker {i + 1}</b>
          <button className="ghost" disabled={busy} onClick={() => choose((p) => update(i, { camera: p }))}>
            {s.camera ? fileName(s.camera) : "Choose camera..."}
          </button>
          <button className="ghost" disabled={busy} onClick={() => choose((p) => update(i, { mic: p }))}>
            {s.mic ? fileName(s.mic) : "Mic: use camera audio"}
          </button>
          {speakers.length > 2 && (
            <button className="ghost" aria-label={`Remove speaker ${i + 1}`} onClick={() => setSpeakers((x) => x.filter((_, j) => j !== i))}>
              Remove
            </button>
          )}
        </div>
      ))}
      <div className="speaker-row">
        <b>Wide shot</b>
        <button className="ghost" disabled={busy} onClick={() => choose(setWide)}>
          {wide ? fileName(wide) : "Optional: used when people talk over each other"}
        </button>
        {wide && (
          <button className="ghost" onClick={() => setWide("")}>
            Clear
          </button>
        )}
      </div>
      <div className="speaker-row">
        {speakers.length < 4 && (
          <button className="ghost" disabled={busy} onClick={() => setSpeakers((s) => [...s, { camera: "", mic: "" }])}>
            Add speaker
          </button>
        )}
        <button className="primary" disabled={busy || !ready} onClick={build}>
          Build podcast video
        </button>
        <button className="ghost" onClick={() => setOpen(false)}>
          Close
        </button>
      </div>
    </div>
  );
}
