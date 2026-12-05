import { useEffect, useState } from "react";
import { api } from "../api";
import { ClaudeKeyField, type ClaudeKey } from "./ClaudeKeyField";
import type { MediaInfo, PlacedChapter, Progress, Timeline, Word } from "../types";

type Run = <T>(task: Progress["task"], message: string, fn: () => Promise<T>) => Promise<T | undefined>;

interface Props {
  info: MediaInfo;
  words: Word[];
  timeline: Timeline;
  claude: ClaudeKey;
  busy: boolean;
  run: Run;
  onSeek: (t: number) => void;
}

/** `1:05`, or `1:02:03` once past an hour (YouTube's format). */
export function youtubeTime(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`;
}

export function ChaptersPanel({ info, words, timeline, claude, busy, run, onSeek }: Props) {
  const [chapters, setChapters] = useState<PlacedChapter[]>([]);
  const [note, setNote] = useState<string | null>(null);
  const [usedLlm, setUsedLlm] = useState<boolean | null>(null);
  const [copied, setCopied] = useState(false);

  // A different file or transcript invalidates the old list.
  useEffect(() => {
    setChapters([]);
    setNote(null);
    setUsedLlm(null);
  }, [info.path, words]);

  const find = async () => {
    const r = await run("export", "Finding chapters", () =>
      api.findChapters({ words, timeline, api_key: claude.apiKey.trim() || null, llm_model: null }),
    );
    if (!r) return;
    setChapters(r.chapters);
    setNote(r.note);
    setUsedLlm(r.used_llm);
    setCopied(false);
  };

  const text = chapters.map((c) => `${youtubeTime(c.output_start)} ${c.title.trim() || "Chapter"}`).join("\n");

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      setNote("Couldn't copy automatically. Select the list and copy it by hand.");
    }
  };

  return (
    <section className="panel">
      <div className="panel-head">
        <h2>Chapters</h2>
        {usedLlm !== null && <span className="badge">{usedLlm ? "titled by Claude" : "offline"}</span>}
      </div>
      {words.length === 0 ? (
        <p className="muted">Transcribe the video first; chapters are found from what is said.</p>
      ) : (
        <>
          <p className="muted">
            Splits the video into topics and writes a timestamp list for a YouTube description. Times follow your edit.
          </p>
          <ClaudeKeyField claude={claude} what="to find and title the chapters" />
          <button className="primary wide" disabled={busy} onClick={find}>
            {chapters.length ? "Find again" : "Find chapters"}
          </button>
          {note && <p className="muted">{note}</p>}
          {chapters.length > 0 && (
            <>
              <ul className="chapter-list">
                {chapters.map((c, i) => (
                  <li key={`${c.source_start}-${i}`}>
                    <button className="ghost" onClick={() => onSeek(c.source_start)} title="Jump to this chapter in the player">
                      {youtubeTime(c.output_start)}
                    </button>
                    <input
                      type="text"
                      value={c.title}
                      maxLength={80}
                      aria-label={`Title of chapter ${i + 1}`}
                      onChange={(e) => {
                        setCopied(false);
                        setChapters((cs) => cs.map((x, j) => (j === i ? { ...x, title: e.target.value } : x)));
                      }}
                    />
                  </li>
                ))}
              </ul>
              <button className="primary wide" onClick={copy}>
                {copied ? "Copied" : "Copy for YouTube"}
              </button>
            </>
          )}
        </>
      )}
    </section>
  );
}
