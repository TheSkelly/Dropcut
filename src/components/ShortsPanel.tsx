import { useEffect, useState } from "react";
import { api, fileName, joinPath, pickFolder } from "../api";
import { formatTime } from "../timeline";
import { ClaudeKeyField, usePexelsKey, type ClaudeKey } from "./ClaudeKeyField";
import type { MediaInfo, Progress, Settings, ShortCandidate, Span, Word } from "../types";

type Run = <T>(task: Progress["task"], message: string, fn: () => Promise<T>) => Promise<T | undefined>;

interface Props {
  info: MediaInfo;
  words: Word[];
  settings: Settings;
  /** Ranges deleted by hand in the transcript editor; they carry over to each short. */
  userCuts: Span[];
  claude: ClaudeKey;
  busy: boolean;
  run: Run;
  onSeek: (t: number) => void;
  onDone: (folder: string, count: number, sampleFile: string, notes: string[]) => void;
}

function slug(s: string): string {
  return s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40) || "short";
}

export function ShortsPanel({ info, words, settings, userCuts, claude, busy, run, onSeek, onDone }: Props) {
  const [count, setCount] = useState(5);
  const [minLen, setMinLen] = useState(20);
  const [maxLen, setMaxLen] = useState(75);
  const [focusX, setFocusX] = useState(0.5);
  const [follow, setFollow] = useState(true);
  const [brief, setBrief] = useState("");
  const [titleCard, setTitleCard] = useState(true);
  const [split, setSplit] = useState(true);
  const [cleanTakes, setCleanTakes] = useState(true);
  const [broll, setBroll] = useState(false);
  const pexels = usePexelsKey();
  const [tighten, setTighten] = useState(true);
  const [picks, setPicks] = useState<ShortCandidate[]>([]);
  const [chosen, setChosen] = useState<Set<number>>(new Set());
  const [note, setNote] = useState<string | null>(null);
  const [usedLlm, setUsedLlm] = useState<boolean | null>(null);

  // A different file or transcript invalidates the old suggestions.
  useEffect(() => {
    setPicks([]);
    setChosen(new Set());
    setNote(null);
    setUsedLlm(null);
  }, [info.path, words]);

  const find = async () => {
    const r = await run("export", "Finding the best moments", () =>
      api.findShorts({
        words,
        duration: info.duration,
        settings: { count, min_seconds: minLen, max_seconds: Math.max(maxLen, minLen + 5), prompt: brief.trim() },
        api_key: claude.apiKey.trim() || null,
        llm_model: null,
      }),
    );
    if (!r) return;
    setPicks(r.shorts);
    setChosen(new Set(r.shorts.map((_, i) => i)));
    setNote(r.note);
    setUsedLlm(r.used_llm);
  };

  const exportChosen = async () => {
    const folder = await pickFolder();
    if (!folder) return;
    const stem = fileName(info.path).replace(/\.[^.]+$/, "");
    const todo = picks.map((p, i) => ({ p, i })).filter(({ i }) => chosen.has(i));
    let done = 0;
    let sample = "";
    const notes = new Set<string>();
    for (const { p, i } of todo) {
      const name = `${stem}_${String(i + 1).padStart(2, "0")}_${slug(p.title)}.mp4`;
      const r = await run("export", `Exporting short ${done + 1} of ${todo.length}`, () =>
        api.exportShort({
          output: joinPath(folder, name),
          pick: p,
          words,
          render: { ...settings.render, censor_mode: settings.profanity.mode },
          burn: { ...settings.burn, enabled: true },
          silence: settings.silence,
          profanity: settings.profanity,
          tighten,
          focus_x: focusX,
          follow_face: follow,
          title_card: titleCard,
          split_screen: split,
          cuts: userCuts,
          clean_takes: cleanTakes,
          broll,
          pexels_key: pexels.apiKey.trim() || null,
          api_key: claude.apiKey.trim() || null,
        }),
      );
      if (!r) return; // cancelled or failed; the error banner explains
      done += 1;
      sample = r.output;
      if (r.note) notes.add(r.note);
    }
    onDone(folder, done, sample, [...notes]);
  };

  const noVideo = !info.has_video;
  const noWords = words.length === 0;

  return (
    <section className="panel">
      <div className="panel-head">
        <h2>Shorts</h2>
        {usedLlm !== null && <span className="badge">{usedLlm ? "picked by Claude" : "offline picker"}</span>}
      </div>
      {noVideo && <p className="muted">Shorts need a video file.</p>}
      {!noVideo && noWords && <p className="muted">Transcribe the video first; moments are picked from what is said.</p>}
      {!noVideo && !noWords && (
        <>
          <label className="row stacked">
            <span>What do you want? (optional)</span>
            <input
              type="text"
              maxLength={500}
              value={brief}
              placeholder='e.g. "every time pricing comes up"'
              onChange={(e) => setBrief(e.target.value)}
            />
            <small className="muted">
              Claude matches by meaning. Without a key, only moments that use those words are found.
            </small>
          </label>
          <label className="row">
            <span>Clips</span>
            <input type="number" min={1} max={20} value={count} onChange={(e) => setCount(Math.max(1, Math.min(20, Number(e.target.value) || 1)))} />
          </label>
          <label className="row">
            <span>Length (seconds)</span>
            <span className="inline">
              <input type="number" min={5} max={170} value={minLen} onChange={(e) => setMinLen(Number(e.target.value) || 20)} />
              to
              <input type="number" min={10} max={180} value={maxLen} onChange={(e) => setMaxLen(Number(e.target.value) || 75)} />
            </span>
          </label>
          <label className="check">
            <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />
            Follow the speaker's face
          </label>
          <label className="check" title="When two people are on camera, stack them top and bottom, each followed in their own half.">
            <input type="checkbox" checked={split} disabled={!follow} onChange={(e) => setSplit(e.target.checked)} />
            Split screen when two people are on camera
          </label>
          <label className="slider">
            <span className="slider-head">
              <span>{follow ? "Fallback crop position" : "Crop position"}</span>
              <output>{focusX < 0.4 ? "left" : focusX > 0.6 ? "right" : "centre"}</output>
            </span>
            <input type="range" min={0} max={1} step={0.05} value={focusX} onChange={(e) => setFocusX(Number(e.target.value))} />
            <small className="muted">
              {follow
                ? "Used only when no face is found."
                : "Where the 9:16 frame sits on a wide video. Put the speaker in it."}
            </small>
          </label>
          <label className="check">
            <input type="checkbox" checked={titleCard} onChange={(e) => setTitleCard(e.target.checked)} />
            Title card for the first 3 seconds (not in split-screen)
          </label>
          <label className="check">
            <input type="checkbox" checked={cleanTakes} onChange={(e) => setCleanTakes(e.target.checked)} />
            Cut false starts, stutters and fillers
          </label>
          <label className="check">
            <input type="checkbox" checked={tighten} onChange={(e) => setTighten(e.target.checked)} />
            Remove pauses inside each clip
          </label>
          <label className="check">
            <input type="checkbox" checked={broll} onChange={(e) => setBroll(e.target.checked)} />
            Add stock B-roll cutaways (Pexels)
          </label>
          {broll && (
            <>
              <label className="row stacked">
                <span>Pexels API key</span>
                <input
                  type="password"
                  autoComplete="off"
                  value={pexels.apiKey}
                  placeholder="Free at pexels.com/api"
                  onChange={(e) => pexels.setApiKey(e.target.value)}
                />
                <small className="muted">
                  Picks 2 to 3 moments per short and searches Pexels for matching footage. With a Claude key above, Claude
                  chooses the moments and search words; otherwise keywords are used. Creator credits are saved in the
                  manifest: add them to your post.
                </small>
              </label>
              <label className="check">
                <input type="checkbox" checked={pexels.remember} onChange={(e) => pexels.setRemember(e.target.checked)} />
                Remember the Pexels key on this computer (stored unencrypted)
              </label>
            </>
          )}
          <ClaudeKeyField claude={claude} what="to choose the best moments" />
          <button className="primary wide" disabled={busy} onClick={find}>
            {picks.length ? "Find again" : "Find the best moments"}
          </button>
          {note && <p className="muted">{note}</p>}

          {picks.length > 0 && (
            <>
              <ul className="shorts-list">
                {picks.map((p, i) => (
                  <li key={`${p.start}-${p.end}`}>
                    <label className="check">
                      <input
                        type="checkbox"
                        checked={chosen.has(i)}
                        onChange={(e) =>
                          setChosen((c) => {
                            const n = new Set(c);
                            if (e.target.checked) n.add(i);
                            else n.delete(i);
                            return n;
                          })
                        }
                      />
                      <span className="short-title">{p.title || "Untitled"}</span>
                      <span className="badge">{p.score}</span>
                    </label>
                    <div className="short-meta">
                      <button className="ghost" onClick={() => onSeek(p.start)} title="Jump to this moment in the player">
                        {formatTime(p.start)} to {formatTime(p.end)} ({Math.round(p.end - p.start)}s)
                      </button>
                      {p.hook && <small className="muted">"{p.hook}"</small>}
                    </div>
                  </li>
                ))}
              </ul>
              <button className="primary wide" disabled={busy || chosen.size === 0} onClick={exportChosen}>
                Export {chosen.size} vertical short{chosen.size === 1 ? "" : "s"}
              </button>
            </>
          )}
        </>
      )}
    </section>
  );
}
