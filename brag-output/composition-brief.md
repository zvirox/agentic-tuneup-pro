# Hyperframes Composition Brief: Agentic Tuneup Pro

## Objective

Create a short launch-style brag video for Agentic Tuneup Pro: a safety-first Linux system cleaner whose defining move is that it never deletes on the first pass — it stages everything to a SHA-256 quarantine and can undo it.

## Output

- Composition directory: `brag-output/composition/`
- Rendered video: `brag-output/brag.mp4`
- Format: landscape — 1920x1080
- Duration: 16.5 seconds (four scenes: 3.5 + 4.0 + 5.5 + 3.5)

## Source Material

- Project root: `/home/zvirox/Projects/Linux/agentic-tuneup-pro`
- Primary files read: `README.md`, `app/index.html`, `app/src/styles/linear-theme.css`, `app/src/styles/app-accent.css`, `.github/assets/screenshot-dashboard.png`, `.github/assets/screenshot-cleaner.png`, `.github/assets/logo.png`
- Product name: Agentic Tuneup Pro
- Tagline / strongest claim: **"Zero unquarantined deletions"** (the project's own first safety invariant, from README "Safety Principles"). Supporting copy from README: *"Reclaim disk space safely with a reversible SHA-256 quarantine, manage system packages in one view, and watch live system health without risky shell scripts."*
- Key UI moment to recreate: the two-phase quarantine move — Clean press → selected bytes transfer into a vault panel → Undo affordance with session id.
- Copy that must appear verbatim:
  - `Every Linux cleaner rm -rf's your files.`
  - `This one doesn't.`
  - `Zero unquarantined deletions.`
  - `Agentic Tuneup Pro`
  - (on-screen labels) `97 / 100 system health`, `4.2 GB reclaimable`, `1.0 Hz live telemetry`, `Undo`

## Creative Direction

- Tone preset: `polished`
- Creative direction: a serious tool that treats deletion as a two-phase decision
- Interpretation: 4 scenes, longer holds, light type weight, soft crossfades and a single clean wipe. Restraint is the personality. The contrast with `rm -rf` is stated once and never repeated; the humour is in how seriously it is delivered.
- Angle: every other Linux cleaner treats deletion as one irreversible step. ATP stages to quarantine and can undo. Show the real app doing the staging.
- Hook: `Every Linux cleaner rm -rf's your files.` with `rm -rf` in mono, then `This one doesn't.` in cyan.
- Outro: `Zero unquarantined deletions.` then the logo and name.
- Avoid:
  - Generic SaaS language ("streamline your workflow", "supercharge", "unlock")
  - Abstract filler visuals, colour washes, generic motion graphics
  - Redesigning the app's real screens — show them as they are
  - Any claim not grounded in the project's files

## Visual Identity

- Background: `#1C1C1C`
- Text: `#FFFFFF` primary, `#B4B4B4` muted, `#939393` faint
- Accent: `#06B6D4` (dark `--primary`), primary text `#22D3EE`, tint `#193236`
- Status: amber `#F6940F`, red `#FC4232`, sky `#2FADFF`
- Surfaces: raised `#292929`, active `#292929`, hairline `#2E2E2E`, strong border `#363636`
- Shadow: `0 12px 28px -6px rgba(0,0,0,0.5)` (the app's own `--shadow-card`)
- Display font: **Inter**, weight 400–500, `@fontsource/inter` is self-hosted in the project — if the composition environment cannot fetch it, use the closest system humanist sans and keep the weight light; do not substitute a decorative face
- Body font: **Inter**; monospace (`ui-monospace`) for `rm -rf`, rule ids, byte totals and session ids, all with `tabular-nums`
- Visual references from the project:
  - `.github/assets/screenshot-dashboard.png` (1024x659) — health ring 97/100, telemetry sparklines, reclaimable categories
  - `.github/assets/screenshot-cleaner.png` (1024x659) — four cache categories with byte counts, Tier 2 badges, `Clean 46.87 GB to Quarantine` button
  - `.github/assets/logo.png` (1024x1024) — the project mark for the outro

## Storyboard

Contract: `brag-output/brag-plan.md`. Scene summary:

1. **The one everyone forgot** — 3.5s — two centred lines on `#1C1C1C`; `rm -rf` in mono; the second line in `#22D3EE`. Soft crossfade between them.
2. **What it actually sees** — 4.0s — the real dashboard screenshot fills frame, three mono labels arriving on the beat grid at 4.75 / 5.28 / 6.34 then held together; the screenshot's own category rows stay visible. Entry beat-locked to 3.70s. Clean wipe out.
3. **Staged, not destroyed** — 5.5s — real cleaner screenshot right two-thirds; quarantine vault panel builds left; cursor moves to the Clean button and presses it at 8.96s; a cyan block transfers from button to vault; vault total counts `0 → 46.87 GB` in tabular mono; `Undo` and a `q_…` session id fade in. Clean crossfade out.
4. **The invariant** — 3.5s — clear to `#1C1C1C`; `Zero unquarantined deletions.` laid in on the 14.22s strong cue, `quarantined` in `#22D3EE`; after ~0.8s the logo fades up and the name sits beneath in `#B4B4B4`. Fade to black.

Reading-time floors honoured: every readable line holds ≥0.8s settled; sentences ≥0.3s/word. The four reclaimable rows are revealed fast on consecutive beats and then **held as a full set** so they never outrun reading.

## Audio

- Audio role: warm professional bed, restrained
- Audio arc: fade-in under the hook → open for the dashboard reveal → duck under the quarantine transfer → recede under the invariant and logo
- Music: `happy-beats-business-moves-vol-11-by-ende-dot-app.mp3` (copied into `brag-output/composition/assets/music/`)
- Music treatment: start at 0, fade in 0.4s; hold ~-14 dB; duck to ~-18 dB under the punchline; fade out over the final 0.6s
- Music cue guidance: bundled preset `happy-beats-business-moves-vol-11-by-ende-dot-app.music-cues.json` (tempo 114.84). Strong-cue locks: **3.70s** dashboard reveal, **8.96s** Clean press, **14.22s** invariant line. Beat grid for sequential reveals: **4.75, 5.28, 6.34**.
- Audio-reactive treatment: subtle — RMS/bass breathes the cyan health-ring glow in Scene 2 and gives the quarantine vault panel slight presence in Scene 3. No waveform/equalizer visuals, no strobing, no text scaling that hurts readability.
- Audio-coupled moments:
  - Scene 2 label sequence — card-arrival tick per label, quiet, on the beat
  - Scene 3 Clean press — click on the press
  - Scene 3 vault landing — low confirmation as the mass arrives
  - Scene 3 count-up — soft ticking with the total
  - Scene 4 invariant line — one dry accent, nothing more
- SFX selection guidance: motion-matched and sparse. Card-like arrivals for the labels, a confident click for a button press, a low confirmation for a mass landing, a single dry hit for a closing statement. Prefer the low high-frequency-risk files for the repeated label arrivals. SFX must land on the same timestamp as the visual.
- SFX analysis guidance: `<skill-dir>/assets/sfx/sfx-analysis.md` and `.json` pass through as selection guidance.
- Exact SFX choice: Hyperframes chooses filenames, timestamps, density and volume from the implemented animation.
- Audio files: music and all selected SFX live in `brag-output/composition/assets/`.

## Hyperframes Instructions

Load the composition-building Hyperframes skills — `hyperframes` (composition contract + `data-*` timing, `references/format.md`; motion, eases and seek-safe keyframes in `references/motion.md`; look in `references/look.md`), `hyperframes-registry` (ready-made effects, transitions, titles), `media-use` (music, SFX, audio-reactive data), and `hyperframes-cli` (lint/check/render). Skip the `hyperframes` storyline step: no `references/types/*`, no `references/story.md`, no `SPEC.md`, no storyline proposal. Also skip its `usage`, `history`, `feedback` and REVIEW.md steps; `check` is brag's gate. Do not route into its generic launch-video workflow. Prefer native Hyperframes conventions over anything in `/brag`.

Requirements:
- Show the two real screenshots above; do not redraw them.
- Keep all text readable in the final render (1920x1080, 30fps).
- Keep total duration to 16.5s.
- Include the planned music bed and sparse SFX.
- Lock the three strong-cue moments within ±0.15s and mark `// beat-locked`; snap the Scene 2 label sequence to the beat grid within ±0.10s and mark `// beat-grid`.
- Keep at least one visual element subtly audio-reactive (ring glow / vault presence), or document why extraction was unavailable.
- Copy the music into `brag-output/composition/assets/music/` and SFX into `brag-output/composition/assets/sfx/`.
- Run `npx hyperframes check` before rendering; it is the single gate.
- Keep creation and rendering local.

## LOOK

`polished` dark dev-tool: near-black `#1C1C1C` canvas, cyan `#22D3EE` accent used sparingly, Inter at 400–500 with mono for figures, soft neutral shadows over surfaces at `#292929`, hairline borders, slow crossfades and one clean wipe.