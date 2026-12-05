import { useEffect, useState } from "react";

const KEY_STORAGE = "dropcut.anthropicKey";

/** The optional Anthropic API key, shared by every panel that can use Claude. */
export function useClaudeKey() {
  const [apiKey, setApiKey] = useState("");
  const [remember, setRemember] = useState(false);

  useEffect(() => {
    try {
      const k = localStorage.getItem(KEY_STORAGE);
      if (k) {
        setApiKey(k);
        setRemember(true);
      }
    } catch {
      /* storage unavailable */
    }
  }, []);

  useEffect(() => {
    try {
      if (remember && apiKey.trim()) localStorage.setItem(KEY_STORAGE, apiKey.trim());
      else localStorage.removeItem(KEY_STORAGE);
    } catch {
      /* storage unavailable */
    }
  }, [apiKey, remember]);

  return { apiKey, setApiKey, remember, setRemember };
}

export type ClaudeKey = ReturnType<typeof useClaudeKey>;

export function ClaudeKeyField({ claude, what }: { claude: ClaudeKey; what: string }) {
  return (
    <>
      <label className="row stacked">
        <span>Anthropic API key (optional)</span>
        <input
          type="password"
          autoComplete="off"
          value={claude.apiKey}
          placeholder="Blank = free offline method"
          onChange={(e) => claude.setApiKey(e.target.value)}
        />
        <small className="muted">
          With a key, the transcript text is sent to Anthropic {what}. Nothing else leaves your computer.
        </small>
      </label>
      <label className="check">
        <input type="checkbox" checked={claude.remember} onChange={(e) => claude.setRemember(e.target.checked)} />
        Remember the key on this computer (stored unencrypted)
      </label>
    </>
  );
}
