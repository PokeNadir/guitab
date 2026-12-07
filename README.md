# Guitab

Turn a song into a playable guitar tablature. Drop an audio or video file, or paste a YouTube
link; Guitab listens to it on your own computer and writes a tab you can read, play back,
correct and export.

[Français](README.fr.md)

## What it does

- **Solo guitar or piano recordings**: transcribes the notes actually played, with a dedicated
  model for each instrument.
- **Full songs** (band, orchestra, vocals): recognises the instruments, finds the main melody
  (the vocal line when there is one; otherwise the instrument that stands out in each passage),
  and rearranges melody, bass and chords for one guitar.
- **Fingering a guitarist would choose**: positions tuned on recordings where the string
  actually played is known, a check that the left hand has time for every position change,
  natural harmonics, rolled chords, slurs and percussive hits where they can be heard.
- **Three levels** (beginner, intermediate, advanced), 8 tunings (or automatic), capo, meter
  and tempo corrections, all applied instantly without analysing again.
- **Fix it by hand**: click a beat, change the frets on its six strings, undo and redo.
- **A library on your disk**: search, filter, rename, import Guitar Pro / MusicXML / alphaTex
  files, and move a transcription to another computer as a `.guitab` file.
- **Playback** with a moving cursor, speed from 25 to 200 %, volume, metronome and loop;
  export to Guitar Pro, PDF, MIDI, text, or print.
- Interface in English, French, Spanish, Portuguese, German and Japanese.

Everything runs locally. Nothing is uploaded; the Internet is only used for YouTube links and
to look for a newer version of Guitab.

## What it does not do

Automatic transcription is a starting point to correct by ear, and Guitab says so.

- Dense strummed chords are often placed in a different position, or with different voicings,
  than the guitarist used.
- Meters in three with a free tempo (a waltz played rubato) may be written in 4/4; set the
  meter by hand.
- Bends and vibrato are not notated. Slurs are detected only partly, and a slide cannot be told
  from a hammer-on by sound.
- Two guitars playing together are not separated from each other.
- Triplets inside a binary piece are rounded.

## Install

Guitab is a small program (under 3 MB) that installs its analysis engine on first launch.

1. Download the latest release for your system and unzip it anywhere.
2. Start `Guitab`. A setup screen lists what is missing and installs it: about 6 GB of models
   and libraries, 10 to 30 minutes, once.

Later versions install from inside the application: a button appears at the top when one is
published, and Help has “Check for updates”. Your tablatures, settings and the analysis engine
are kept.

You need **Python 3.11 to 3.13** and **FFmpeg**; on Windows the setup screen can install both
for you. **Git with Git LFS** is needed for instrument recognition (Guitab works without it,
less precisely).

| System | Status |
|---|---|
| Windows 10/11 | Supported. Opens in its own window. |
| macOS | Experimental, untested. Opens in its own window; Apple-silicon acceleration is written but has never been run. |
| Linux | Experimental, untested. Opens in your browser. |

### Graphics card

An NVIDIA card makes the analysis about five times faster (39 s against 3 min 13 s for a
2 min 50 s piece on the development machine). Apple silicon and Intel Arc are attempted. Any
other card, or none, means the analysis runs on the processor: slower, same tablature within a
note or two.

## Build from source

```
cargo build --release
```

produces `target/release/guitab`. Run it from the repository root (it looks for `web/` and
`engine/` next to itself or in a parent folder). Other commands:

```
guitab --browser      serve and open the browser instead of a window
guitab install        install the analysis engine from a terminal
guitab build --analysis analysis.json --options '{"level":"avance"}' --out DIR
```

## How it is put together

- `src/` — Rust: local web server, tablature construction (arrangement, fingering by dynamic
  programming, playability check, manual edits), ASCII / alphaTex / MIDI rendering, the
  installer, and the application window.
- `engine/` — Python, run as a subprocess: everything that needs the machine-learning
  libraries. It listens to the recording and writes what it heard to `analysis.json`; it
  never builds a tablature.
- `web/` — the interface: plain HTML, CSS and JavaScript, with
  [alphaTab](https://alphatab.net) for the score and its playback.

Changing a setting never re-runs the analysis: the Rust side rebuilds the tablature from
`analysis.json` in a few tens of milliseconds.

## Licenses

Guitab's code is under the MIT license. The models and libraries it downloads have their own
terms, listed in [THIRD-PARTY.md](THIRD-PARTY.md). One of them matters in practice: the stem
separation weights are restricted to non-commercial use, so do not sell Guitab's analysis as a
service.

Tablatures of copyrighted songs are for your personal use.
