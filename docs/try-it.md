# Trying the short finder on your own videos

Everything below was verified on synthetic test videos and a synthesized talk
(real Whisper transcription, real rendering). What nobody has checked yet is how
the picks and framing feel on **your** footage. This takes about 15 minutes.

## Pick 3 to 5 videos

Include at least: one single person talking to camera, one two-person
conversation (side by side in one wide shot), and one that is not a talking head
(screen recording or a wide shot). Aim for 10 to 60 minutes each.

## For each one

1. Open it in DropCut, click **Transcribe**, then open **Shorts**.
2. Click **Find the best moments**. Without an API key you get the offline picker;
   run it again with a key to compare.
3. Click each pick's time to jump there and judge:
   - Does it start on a real hook and end on a finished thought?
   - Would you post it?
4. Try a request, such as the main topic of the video, and check every result is on topic.
5. Export all the picks into a folder and watch them on a phone:
   - Is the speaker centred and steady (no wobble)?
   - With two people, did it stack them? Are both fully in frame?
   - Is the title card readable and not covering a face? Are captions in sync?

## Also check (new)

- **Bad takes:** turn on *Keep ums and false starts*, transcribe with `large-v3-turbo`, and see what is
  marked in teal. Are they real false starts? Do the cuts sound natural (no clipped words)?
- **Chapters:** do the boundaries match where the topic really changes? Are the titles usable?
- **Podcast mode** (needs your own multi-camera recording): does it switch to the right speaker,
  and are the files in sync?
- **B-roll** (needs a free Pexels key): is the footage relevant? Does it cover a face or the hook?

## What to tell me

For each video: how many of the 5 picks you would post, and anything that looked
wrong (note the video, the clip and the time). The most useful reports are
"picked a boring section", "lost the face at 0:32", "split-screen when it should
not have", and "captions were late".

The same thing from a terminal, to share exact settings:

```bash
dropcut shorts my-video.mp4 -o shorts --count 5 --list      # picks only
dropcut shorts my-video.mp4 -o shorts --count 5             # render them
```
