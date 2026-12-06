# Third-party components

Guitab's own code is MIT-licensed (see `LICENSE`). It relies on the components below, each
under its own terms. Models and Python libraries are **not** redistributed in this repository:
the installer downloads them from their original sources onto your machine.

## Shipped in this repository

| Component | Where | License |
|---|---|---|
| [alphaTab](https://alphatab.net) (score rendering and playback) | `web/vendor/alphatab/` | MPL-2.0 |
| Bravura music font | `web/vendor/alphatab/font/` | SIL OFL 1.1 |
| Sonivox sound bank | `web/vendor/alphatab/soundfont/` | Apache-2.0 |

## Downloaded at install time

| Component | Used for | License |
|---|---|---|
| [GeneralUser GS](https://www.schristiancollins.com) by S. Christian Collins | playback sound bank | GeneralUser GS License v2.0 |
| [MuseScore General](https://musescore.org) sound bank | playback sound bank | MIT |
| [Demucs](https://github.com/adefossez/demucs) | separating voice, bass and accompaniment | code MIT; **the pretrained weights were trained on data restricted to research and non-commercial use** |
| [Beat This!](https://github.com/CPJKU/beat_this) | beats and bars | MIT (code and weights) |
| [Basic Pitch](https://github.com/spotify/basic-pitch) | general note detection | Apache-2.0 |
| [YourMT3](https://github.com/mimbres/YourMT3) via [mt3-infer](https://github.com/openmirlab/mt3-infer) | instrument recognition, singing transcription | Apache-2.0 / MIT |
| [midi-transcription-models](https://huggingface.co/xavriley/midi-transcription-models) (guitar and piano) | solo guitar and piano note detection | MIT |
| [piano_transcription_inference](https://github.com/qiuqiangkong/piano_transcription_inference) | runtime for the two models above | MIT |
| [yt-dlp](https://github.com/yt-dlp/yt-dlp) | fetching audio from a video link | Unlicense |
| PyTorch, librosa, NumPy, SciPy, SoundFile, pretty_midi and their dependencies | numerical and audio processing | BSD / ISC / MIT |
| [FFmpeg](https://ffmpeg.org) (installed separately) | reading audio and video files | LGPL/GPL depending on the build |

## What this means for you

Using Guitab for yourself, for free, is covered by all of the above. Because of the Demucs
weights, **do not offer Guitab's analysis as a paid service** without replacing that model or
obtaining the rights. The position preferences of the fingering algorithm were tuned on
[GuitarSet](https://github.com/marl/GuitarSet) (CC BY 4.0); the dataset itself is not included.

Transcribing a recording does not give you rights over the music: tablatures of copyrighted
songs are for your personal use.
