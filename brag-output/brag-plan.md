# Brag Plan: Agentic Tuneup Pro

## What is this app?

A safety-first Linux system cleaner, package manager and health monitor that quarantines everything it removes — with SHA-256 manifest verification and an instant Undo — and an AI agent that asks permission before changing anything.

## The angle

Every Linux cleaner treats deletion as one step. ATP treats it as two: nothing is removed on the first pass, it is *staged to quarantine*, and the user can always move it back. The video's whole job is to make that distinction feel like the obvious thing everyone else forgot — and to do it with the app's real screens rather than a diagram about the app.

The joke: the boring, responsible tool is the radical one.

## Hook (first 2-3 seconds)

A single line on near-black:

> **Every Linux cleaner `rm -rf`'s your files.**

For ~0.6s, `rm -rf` sits in mono type, slightly brighter than the rest. Then the turn:

> **This one doesn't.**

## Key moments (the middle)

- **The health ring reads 97/100.** The real dashboard, cyan on near-black, with live telemetry sparklines and the reclaimable-cache list totalling 4.2 GB (1.32 browser caches · 2.10 stale dev artifacts · 0.52 package caches · 0.26 journal/thumbnails).
- **46.87 GB selected across four cache categories.** The real cleaner screen: Discord, Slack, Spotify, VS Code, Brave, Chrome, Firefox — each with its own byte count and Tier 2 badge.
- **The clean is staged, not destroyed.** The Clean button is pressed, the selected mass moves *into a quarantine vault panel* instead of vanishing, and an Undo affordance appears with the session id.

## Outro / punchline

The project's own first safety invariant, set large:

> **Zero unquarantined deletions.**

Then the logo and the name. Nothing else.

## User flow worth showing

**Scan → Clean to quarantine → Undo.** This is the real flow from the codebase: `cleaner_scan` reports reclaimable bytes → `cleaner_execute_clean` stages them into a session with a manifest and SHA-256 per file → `cleaner_restore_quarantine` moves them back byte-for-byte. Scene 2 is the scan result, Scene 3 is the clean-and-stage with the undo affordance, and the punchline states the invariant that makes the flow safe.

## Tone

- **Preset:** `polished`
- **Creative direction:** a serious tool that treats deletion as a two-phase decision
- **Interpretation:** restraint is the creative choice — 4 scenes, longer holds, soft crossfades, light type weight, no shouting. The product's own seriousness is the personality; the humour is in the contrast with `rm -rf`, stated once and not repeated.

## Format: landscape — 1920x1080
## Duration: 16.5 seconds

## Visual identity (from the project)

- Background: `#1C1C1C` (dark theme `--bg-app`), sidebar and surfaces identical, raised surfaces `#292929`
- Accent: `#06B6D4` (dark `--primary`), primary text `#22D3EE`, tint `#193236`
- Status: amber `#F6940F`, red `#FC4232`, sky `#2FADFF`
- Text: `#FFFFFF` primary, `#B4B4B4` muted, `#939393` faint
- Display font: **Inter** (self-hosted, `@fontsource/inter`)
- Body font: **Inter**; monospace for `rm -rf`, rule ids and byte counts is the app's own `ui-monospace` convention
- Strongest visual element: the 97/100 health ring in cyan over near-black, and the per-rule byte-count rows in the cleaner — both real screenshots at `.github/assets/screenshot-dashboard.png` and `screenshot-cleaner.png`
- Project mark: `.github/assets/logo.png`

## Share copy (draft)

> Every other Linux cleaner `rm -rf`'s your files. This one stages 4.2 GB to a SHA-256 quarantine and hands you an Undo button.

## Audio direction

- **Role:** warm professional bed, restrained — this is a serious tool, not a party
- **Music:** `happy-beats-business-moves-vol-11-by-ende-dot-app.mp3` (CC BY 4.0, Sascha Ende), tempo 114.84 BPM. Chosen over the other volumes because its early strong cues (1.60s, 3.18s, 3.70s) land inside the hook and reveal, letting the scene boundaries ride the music instead of fighting it.
- **Music treatment:** start at 0, fade in over the first 0.4s; hold at ~-14 dB under the whole piece; duck to ~-18 dB under the punchline so the invariant line reads; fade out over the final 0.6s under the logo.
- **Music cue guidance:** bundled preset at `<skill-dir>/assets/music/cues/happy-beats-business-moves-vol-11-by-ende-dot-app.music-cues.json`. Strong-cue locks: **3.70s** for the dashboard reveal (Scene 2 entry), **8.96s** for the Clean button press (Scene 3 payoff), **14.22s** for the invariant line (Scene 4 entry). Beat grid for the four reclaimable-category rows: **4.75, 5.28, 5.80, 6.34** — revealed quickly on consecutive beats, then held as a full set until 7.5s so all four rows stay readable (four readable lines would otherwise outrun a 0.5s beat spacing).
- **Audio-reactive treatment:** subtle — let the RMS/bass energy of the bed breathe the cyan health ring's outer glow and give the quarantine vault panel a slight presence on bass. No waveform/equalizer visuals, no strobing.
- **SFX posture:** sparse and motion-matched — a soft card arrival for each category row, a single confident click for the Clean press, a short low confirmation when the mass lands in the vault, and one dry hit on the invariant line.
- **Audio-coupled moments:** category-row sequence (beat-aligned card arrivals), the simulated Clean press (click), the vault landing (low confirmation), the invariant line (single accent).
- **Restraint rule:** no SFX over the punchline beyond one; no sound on text that is not being typed or acted on; the bed must never draw attention to itself.

## Storyboard

### Scene 1 — "The one everyone forgot" — 3.5s
Near-black `#1C1C1C`. Centred Inter type, light weight, `#FFFFFF`:

> **Every Linux cleaner `rm -rf`'s your files.**

`rm -rf` renders in mono at `#939393`→`#FFFFFF` and holds ~0.6s before the line settles. Crossfade to the second line:

> **This one doesn't.**

At `#22D3EE`. The colour change carries the turn; no icon, no underline, no arrow.

Sequential/interaction: none — two lines, crossfaded.
Audio intent: the bed establishes; nothing else.
Audio-coupled idea: none.
Music: warm bed, fade-in.
Transition mood: soft crossfade → Scene 2.

### Scene 2 — "What it actually sees" — 4.0s
The real dashboard screenshot (`screenshot-dashboard.png`) scales up from 0.96 to fill the frame past the safe area, sitting on `#1C1C1C` with a soft neutral shadow. Beat-locked to the **3.70s** strong cue on entry.

Over/under it, three short labels fade in on the beat grid **4.75 / 5.28 / 6.34**, each `ui-monospace`, `#B4B4B4`:

- `97 / 100  system health`
- `4.2 GB  reclaimable`
- `1.0 Hz  live telemetry`

The four reclaimable-category rows inside the screenshot are the real thing and stay visible; no replication.
Sequential/interaction: yes — the three labels arrive one by one on the beat grid and are then held together as a set to 7.5s.
Audio intent: the bed opens up; the labels give it a pulse.
Audio-coupled idea: card-arrival tick on each label, quiet.
Music: bed at full, ring glow breathing subtly with RMS.
Transition mood: clean wipe → Scene 3.

### Scene 3 — "Staged, not destroyed" — 5.5s
The real cleaner screenshot (`screenshot-cleaner.png`) on the right two-thirds, showing the four categories with their byte counts and `46.87 GB` selected. On the left third, a **quarantine vault panel** builds in: `#292929` surface, `#FFFFFF` hairline border, cyan `#22D3EE` rule ids in mono, and a running byte total `0 → 46.87 GB` in tabular mono.

The cursor moves to the real **Clean 46.87 GB to Quarantine** button and presses it at the **8.96s** strong cue. On the press:

- the button dims to its pressed state,
- a low confirmation hits,
- a compact cyan block animates from the button into the vault panel and the vault's byte total counts up to 46.87 GB,
- an `Undo` affordance plus the session id `q_…` fades in beneath the vault total.

Sequential/interaction: yes — cursor moves, presses, the mass transfers, the total counts up, the Undo affordance appears. All five beats land in order.
Audio intent: the payoff. The bed ducks ~3 dB under the transfer.
Audio-coupled idea: click on press, low confirmation on the vault landing, count-up ticking softly with the total.
Music: bed ducked, bass energy gives the vault panel presence.
Transition mood: clean crossfade → Scene 4.

### Scene 4 — "The invariant" — 3.5s
Everything clears to `#1C1C1C`. One line, centred, Inter at 400 weight, `#FFFFFF`, laid in on the **14.22s** strong cue:

> **Zero unquarantined deletions.**

Beat-locked entry. The word `quarantined` picks up `#22D3EE`. Below it, after ~0.8s, the logo fades up at 64px and the name `Agentic Tuneup Pro` at `#B4B4B4`.

Sequential/interaction: none — one line, then the mark.
Audio intent: the bed ducks and recedes; one dry hit under the line.
Audio-coupled idea: single accent on the line.
Music: bed ducked to ~-18 dB, fading out over the final 0.6s.
Transition mood: fade to black under the logo.

**Music mood for this video:** warm, professional, restrained — a serious bed that supports rather than sells.
**Audio summary:** a warm business bed fades in under the `rm -rf` hook, opens for the dashboard reveal on a strong cue, ducks under the quarantine transfer, and recedes under the closing invariant and logo.