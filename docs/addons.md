# DropCut inside Premiere Pro, Final Cut Pro and DaVinci Resolve

Status: a design, not built. This explains what each editor allows, what to
build first, and what it costs.

## The idea

DropCut's engine already does the editing *decisions*: where the silences, bad
takes, profanity, chapters and best clips are. A host-editor integration should
**ask the engine for those decisions and apply them to the editor's own
timeline**, instead of re-implementing DropCut inside each editor. That keeps one
engine for all three and one set of fixes.

The seam is the command line. `dropcut analyze <file> --bad-takes` already prints
the timeline as JSON (the cuts, with kinds and labels); `dropcut chapters` and
`dropcut shorts --list` print chapters and clip picks. A plugin only has to run the
binary, read JSON, and translate it into edits.

## What each editor offers

| | Plugin technology | Free version | Notes |
|---|---|---|---|
| **Premiere Pro** | UXP panels (CEP is being phased out: new CEP panels stop being accepted on the Marketplace in December 2027) | n/a (paid app) | Sandboxed JavaScript panels; can call the host's timeline API. Some CEP-era calls are missing or different in UXP, so check each API before relying on it. |
| **Final Cut Pro** | Workflow Extensions (an app extension built in Xcode, shown inside Final Cut) plus **FCPXML** import/export | n/a (paid app) | macOS only. FCPXML is the dependable way to hand an edit over. Developers report thin documentation for drag-and-drop XML. |
| **DaVinci Resolve** | Workflow Integration plugins (Electron panels using Resolve's scripting API) | **Studio only**: recent free releases restrict scripting | On the free version the practical route is importing a timeline file. |

Sources: [Adobe UXP for Premiere](https://developer.adobe.com/premiere-pro/uxp) and the
[CEP to UXP migration schedule](https://developer.adobe.com/uxp/migration-center/);
[Apple, building a workflow extension](https://developer.apple.com/documentation/professional-video-applications/building-a-workflow-extension.md) and the
[FCPXML reference](https://developer.apple.com/documentation/professional-video-applications/fcpxml-reference.md);
[Resolve Workflow Integrations](https://github.com/CommandPost/ResolveCafe/blob/main/docs/developers/workflowintegrations.md).
These are vendor docs and community notes; verify the details against each
vendor's current documentation before committing to a path.

## Recommended order

**Phase 1: export the edit as a timeline file (about 2 weeks, works in all three).**
Write the edit (cuts, markers for chapters and bad takes, caption track as SRT)
as:

- **FCPXML** for Final Cut Pro (and Resolve can read it too),
- **Premiere XML / FCP7 XML (xmeml)** for Premiere,
- **OpenTimelineIO** and **EDL** as neutral fallbacks.

The user clicks *Export for editor* in DropCut and opens the file in their
editor. The cuts stay editable and the original media is untouched. This is the
roadmap item "Premiere / Resolve XML export" and needs no plugin, no
signing, and no store review. It is also the only option that works on free
Resolve. It is one-way (DropCut to editor) and the editor re-links the media.

**Phase 2: a panel inside the editor (about 4 to 8 weeks per editor).**
A small panel with the buttons "Remove pauses", "Remove bad takes", "Find chapters",
"Make shorts" that runs the DropCut binary on the selected clip and applies the
result to the live timeline, so no file round trip.

- *Premiere:* a UXP panel. Highest demand, so start here.
- *Resolve:* a Workflow Integration plugin. Requires Studio, which limits the audience.
- *Final Cut:* a Workflow Extension. Needs a macOS app, signing and notarization
  (already set up for DropCut), and a Mac to build and test on.

**Phase 3: round trip.** Read the user's manual changes back and keep them when
re-running (for example, a bad take they chose to keep).

## What has to be built either way

1. **A stable engine interface.** Version the JSON output and keep `dropcut` as a
   bundled sidecar next to each plugin. Add `--json` to every command.
2. **Interchange writers** (`dropcut-core::export`): FCPXML, xmeml, OTIO, EDL. Test
   them by importing into the real editors; the formats have many dialects.
3. **Frame-accurate timing.** The engine works in seconds; editors use frames at a
   specific frame rate. Round to frames and keep audio and video cuts in step.
4. **Distribution.** Premiere: Adobe Exchange or a self-installed UXP package.
   Resolve: the plugin folder. Final Cut: ships with a signed, notarized app.
5. **Machines to test on.** Each editor needs the editor installed. Final Cut needs
   a Mac. Without them the plugin code cannot be verified.

## Risks

- Interchange formats differ between editor versions; expect bug reports after launch.
- Adobe is moving from CEP to UXP; target UXP only.
- Free Resolve cannot host plugins or be scripted externally in recent releases.
- Syncing back from the editor (Phase 3) is the hardest part and can wait.
