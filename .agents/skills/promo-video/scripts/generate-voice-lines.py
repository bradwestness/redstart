#!/usr/bin/env python3
"""Synthesizes spoken lines for Redstart's Hands-Free Mode promo video.

- User lines ("you"): synthesized in Brad's cloned voice via the local `brad-voice` skill
  (`BradTTS`: Kokoro `brad.bin` + Kanade voice conversion against `ref_brad_clean.wav`).
- Assistant lines ("redstart"): synthesized via a crisp, distinct Kokoro neural voice
  (`af_heart`, fetched once via `huggingface_hub` from `hexgrad/Kokoro-82M` / ONNX voices,
  with clean macOS `say` fallback if offline).

Also computes a 25 Hz real RMS dB profile (`0.0..12.0`) directly from each WAV so Android's
`HandsFreeModeOscilloscope` (`DebugDemoVoiceHook`) pulses 1-to-1 with the real spoken syllables.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import subprocess
import sys
from pathlib import Path

BRAD_VOICE_DIR = Path(os.environ.get("BRAD_VOICE_DIR", Path.home() / ".omp" / "agent" / "skills" / "brad-voice"))

DEFAULT_LINES = [
    {
        "id": "user_prompt",
        "speaker": "you",
        "caption": "Add a remaining_tokens helper to rate_limit.rs and run cargo test.",
        "spoken": "Hey Redstart, add a remaining tokens helper to rate limit dot R S, and run cargo test.",
        "transcript": "Add remaining_tokens helper to rate_limit.rs and run cargo test",
    },
    {
        "id": "agent_perm",
        "speaker": "redstart",
        "caption": "Antigravity wants to run cargo test on workstation. Say allow once, or deny.",
        "spoken": "Antigravity wants to run cargo test workspace on workstation. Say allow once, or deny.",
    },
    {
        "id": "user_approve",
        "speaker": "you",
        "caption": "Allow once.",
        "spoken": "Allow once.",
        "transcript": "Allow once",
    },
    {
        "id": "agent_done",
        "speaker": "redstart",
        "caption": "Done. Added remaining_tokens to rate_limit.rs — all 14 tests passed.",
        "spoken": "Done. Added remaining tokens to rate limit dot R S, and all fourteen tests passed.",
    },
]

def compute_rms_csv(samples, sample_rate: int, fps: int = 25) -> str:
    """Compute a 25 Hz RMS envelope mapped into Android HandsFreeOscilloscope's 0..12 dB scale."""
    import numpy as np

    arr = np.asarray(samples, dtype=np.float32).reshape(-1)
    if arr.size == 0:
        return "0"
    peak = float(np.max(np.abs(arr))) or 1.0
    arr = arr / peak
    win = max(1, sample_rate // fps)
    values = []
    for start in range(0, arr.size, win):
        chunk = arr[start : start + win]
        rms = float(np.sqrt(np.mean(chunk * chunk)))
        # Map RMS (0.02..0.55) smoothly onto 0..11.5 dB for lively, natural oscilloscope motion.
        if rms < 0.025:
            db = 0.0
        else:
            norm = min(1.0, (rms - 0.025) / 0.36)
            db = round((norm ** 0.72) * 11.4, 1)
        values.append(f"{db:.1f}")
    return ",".join(values)


def synth_redstart_assistant(text: str, out_wav: Path, kokoro_model_path: str) -> tuple[object, int]:
    """Synthesize crisp female neural assistant voice (`af_heart`) via Kokoro ONNX, else macOS `say`."""
    import numpy as np
    import soundfile as sf
    from huggingface_hub import hf_hub_download
    from kokoro_onnx import Kokoro

    try:
        voices_path = hf_hub_download(
            repo_id="PatnaikAshish/kokoclone",
            filename="model/voices-v1.0.bin",
        )
    except Exception:
        voices_path = None

    if voices_path and os.path.exists(voices_path):
        import brad_tts as bt  # noqa: PLC0415

        kokoro = bt._patch_kokoro_compat(Kokoro(kokoro_model_path, voices_path))
        samples, sr = kokoro.create(text, voice="af_heart", speed=1.08, lang="en-us")
        arr = np.asarray(samples, dtype=np.float32)
        sf.write(str(out_wav), arr, sr)
        return arr, sr

    # Clean fallback: macOS Samantha -> 24 kHz mono WAV
    aiff = out_wav.with_suffix(".aiff")
    subprocess.run(["say", "-v", "Samantha", "-r", "195", "-o", str(aiff), text], check=True)
    subprocess.run(
        ["ffmpeg", "-y", "-loglevel", "error", "-i", str(aiff), "-ar", "24000", "-ac", "1", str(out_wav)],
        check=True,
    )
    aiff.unlink(missing_ok=True)
    arr, sr = sf.read(str(out_wav), dtype="float32")
    return arr, sr


def main() -> None:
    parser = argparse.ArgumentParser(description="Synthesize Hands-Free Mode promo dialogue with brad-voice.")
    parser.add_argument("--out-dir", required=True, help="Output directory for WAV clips and voice-manifest.json")
    parser.add_argument("--script-json", default="", help="Optional JSON array overriding default dialogue lines")
    args = parser.parse_args()

    out_dir = Path(args.out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    lines = DEFAULT_LINES
    if args.script_json:
        lines = json.loads(Path(args.script_json).read_text(encoding="utf-8"))

    sys.path.insert(0, str(BRAD_VOICE_DIR))
    import soundfile as sf
    from huggingface_hub import hf_hub_download
    import brad_tts as bt

    print("Loading BradTTS (Kokoro + Kanade VC)...")
    brad = bt.BradTTS()
    kokoro_model = hf_hub_download(repo_id="PatnaikAshish/kokoclone", filename="model/kokoro.onnx")

    manifest = []
    for item in lines:
        wav_path = out_dir / f"{item['id']}.wav"
        print(f"Synthesizing [{item['speaker']}] {item['id']}: {item['spoken']}")
        if item["speaker"] == "you":
            samples, sr = brad.synthesize(item["spoken"])
            sf.write(str(wav_path), samples, sr)
        else:
            samples, sr = synth_redstart_assistant(item["spoken"], wav_path, kokoro_model)

        dur_sec = float(len(samples)) / float(sr)
        rms_csv = compute_rms_csv(samples, sr, fps=25)
        manifest.append(
            {
                "id": item["id"],
                "speaker": item["speaker"],
                "caption": item["caption"],
                "spoken": item["spoken"],
                "transcript": item.get("transcript", ""),
                "wavPath": str(wav_path),
                "durationSec": round(dur_sec, 3),
                "durationMs": int(math.ceil(dur_sec * 1000.0)),
                "rmsCsv": rms_csv,
            }
        )

    manifest_path = out_dir / "voice-manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(f"Saved {manifest_path} ({len(manifest)} voice clips)")


if __name__ == "__main__":
    main()
