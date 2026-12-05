# Atp Voice — Crate Notes

**Audio capture, VAD and the speech engine.**

Source: `crates/atp-voice/src/`

## Purpose
Powers the agent drawer's voice input. The waveform and VAD are real; the transcript is a clearly labelled preview until `whisper-rs` is compiled in.

## Module map
- **`capture.rs`** — `AudioCaptureSession`: the streaming loop that emits 16-band spectra and VAD state to the UI.
- **`vad.rs`** — `VadDetector`: RMS-based speech activity with configurable thresholds.
- **`engine.rs`** — `WhisperEngine`: model path resolution and status. `transcribe` refuses to invent text without a model; `preview_utterance_for_duration` is the explicitly named preview path.

## Invariants
- The engine fails loudly rather than inventing a command the user did not give.
- Preview text is only produced by a function whose name says it is preview text.

## Verify
```bash
cargo test -p atp-voice
cargo clippy -p atp-voice --all-targets
```
