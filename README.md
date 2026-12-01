# DropCut

A desktop video editor that does the boring parts for you: it removes pauses,
transcribes your speech on your own computer, makes captions you can edit,
and mutes or bleeps swear words. Built with Rust (Tauri) and React.

## Install

Grab the latest installer from the repo's **Releases** page.

**Windows:** run `DropCut_x.y.z_x64-setup.exe`. Because the app isn't
code-signed, Windows may say "Windows protected your PC": click **More info**,
then **Run anyway**. Speech recognition runs on your NVIDIA GPU through
Vulkan, which comes with the normal NVIDIA driver (keep it up to date).

**Mac (Apple Silicon):** open the `.dmg` and drag DropCut into Applications.
The first time, **right-click DropCut → Open** (double-clicking will refuse
because the app isn't notarized). If macOS says the app "is damaged", run this
once in Terminal: `xattr -cr /Applications/DropCut.app`.

## Using it

1. **Drop a video** onto the window (or press Ctrl/Cmd+O), or paste a video link
   (needs the free `yt-dlp` tool: `brew install yt-dlp` on Mac, `winget install yt-dlp.yt-dlp`
   on Windows; only use videos you own or have permission to use). Pauses are detected
   straight away and shown in orange on the waveform.
2. **Click any highlighted region** to keep it or cut it again. Tune detection
   on the right: *Shortest pause to cut* and *Breathing room*. With
   **Preview edits** on, playback skips the cuts just like the export will.
3. **Transcribe.** The first time, DropCut downloads the speech model you
   picked (Large v3 Turbo, about 550 MB, is the best choice with a GPU). After
   that everything runs offline.
4. **Edit by text.** In the transcript, click a word to jump there; shift-click
   to select a range and press **Delete** to cut it; double-click a word to fix
   a mistake in the captions.
5. **Profanity.** Swear words are found automatically, highlighted in yellow,
   and masked in captions (`f***`). Choose *Mute* or *Bleep*, add your own
   words, or allow ones you don't mind. Click a chip to leave one uncensored.
6. **Burned-in captions (optional).** Tick *Burn animated captions* and pick a
   style: *Clean*, *Highlight* (spoken word lights up), *Pop* (bold, word pops)
   or *Karaoke* (words fill as spoken). Choose position, size and colour; the
   preview shows the style live.
7. **Auto zoom (optional).** Punches in and out automatically, either at each
   cut or at sentence starts, so jump cuts look intentional. Set how far to
   zoom, how long to hold each framing, and where faces sit in your shots.
8. **Shorts (optional).** Open the **Shorts** panel after transcribing. It finds
   the best 20 to 75 second moments (strong hook, complete thought), you tick
   the ones you like, and it exports each as a 1080x1920 vertical video with
   burned-in captions, a title card for the first 3 seconds, and pauses tightened.
   - **Tell it what you want.** Type a request such as "every time pricing comes
     up". Claude matches by meaning; without a key, only moments that use those
     words are found, and each clip opens on a matching sentence.
   - **Moments are chosen** by a free offline scorer, or by Claude if you paste an
     Anthropic API key (only the transcript text is sent).
   - **Framing.** The 9:16 frame follows the speaker's face. When two people are
     on camera it stacks them top and bottom, each followed in their own half,
     with captions on the seam (the title card is skipped there so it never
     covers a face). With no steady face it uses *Crop position*.
   - **Open from a link.** Paste a video link on the start screen. This needs the
     free `yt-dlp` tool (`brew install yt-dlp` on Mac, `winget install yt-dlp.yt-dlp`
     on Windows). Only use videos you own or have permission to use.
   - **Command line:** `dropcut shorts input.mp4 -o shorts/ --count 5` (input may be
     a link). Options: `--prompt`, `--no-follow`, `--no-split`, `--no-title`,
     `--list` to preview picks. Set `ANTHROPIC_API_KEY` to use Claude.
   **Scheduling with Metricool.** Every exported short is also recorded in
   `dropcut-publish.json` in the same folder: a ready caption (the opening line
   plus hashtags taken from what was said), the length, and where it came from.
   Export into a folder that syncs with Google Drive or Dropbox, link that
   account in Metricool (Metricool imports media from there), then schedule the
   clips from the manifest in Metricool, or ask Claude to do it for you.
9. **Export.** You get an MP4 plus a matching `.srt` caption file (upload it to
   YouTube/TikTok, or drop it on your Premiere/Resolve timeline). Export uses
   the NVIDIA or Apple hardware encoder when available.

Your settings are remembered between sessions.

## Roadmap

| Phase | Features | Status |
|---|---|---|
| 1 | Silence removal, transcription + editable captions, profanity filter, installers | **Done** |
| 2 | Animated burned-in captions (4 styles), auto zoom / punch-ins | **Done** |
| 3 | Viral short finder: prompt-based picking, face-following reframe, two-person split-screen, title cards, link input | **Done** |
| 3b | Bad-take (repeat) removal, chapters, B-roll from Pexels | Planned |
| 4 | Podcast mode: multi-track speaker detection and automatic camera switching | Planned |
| + | Premiere / Resolve XML export so edits stay editable | Planned |

## Project layout

```
crates/dropcut-core   The engine: ffmpeg, silence detection, timeline, Whisper,
                      profanity, captions, shorts finder, rendering. Unit tested.
crates/dropcut-cli    `dropcut` command-line tool (same engine, handy for batches)
src-tauri             Desktop app backend (Tauri commands wrapping the engine)
src                   React interface
dev                   Browser preview harness with mocked backend (dev only)
.github/workflows     Builds the Windows and Mac installers
```

## Developing

Needs Rust (stable), Node 22, CMake and a C++ compiler; ffmpeg on `PATH`.

```sh
npm install
# ffmpeg sidecars for the app (named with your platform's target triple):
#   src-tauri/binaries/ffmpeg-<triple>[.exe] and ffprobe-<triple>[.exe]
npm run tauri dev                     # run the app (CPU speech recognition)
npm run tauri dev -- --features metal # Mac with GPU
cargo test -p dropcut-core            # engine tests
```

Command line:

```sh
cargo build --release -p dropcut-cli --features whisper
./target/release/dropcut cut input.mp4 -o output.mp4 --srt output.srt --bleep
./target/release/dropcut --help
```

### Releasing

Bump `version` in `src-tauri/tauri.conf.json`, `package.json` and the root
`Cargo.toml`, then:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

GitHub Actions builds both installers (about 20 to 30 minutes) and publishes
them as a release.

## Third-party components

Ultra-Light-Fast-Generic-Face-Detector-1MB (MIT, `crates/dropcut-core/models/`)
run through the pure-Rust `tract` engine for face tracking, ffmpeg (GPL build, bundled as a separate program), whisper.cpp via
`whisper-rs`, and OpenAI Whisper model weights (MIT, downloaded on first use).
DropCut is private software for personal use.
