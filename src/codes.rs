//! Message codes. The backend emits no human-language text: every user-facing message
//! is a code plus parameters, translated by the frontend. Each constant carries the
//! original French sentence of the reference implementation.

// A catalogue: some codes are only ever emitted by the analysis engine.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// A coded message: `{"code": "...", "params": {...}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub code: String,
    #[serde(default)]
    pub params: Map<String, Value>,
}

impl Message {
    pub fn new(code: &str) -> Self {
        Message {
            code: code.to_string(),
            params: Map::new(),
        }
    }

    pub fn with(code: &str, params: Value) -> Self {
        let params = match params {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        Message {
            code: code.to_string(),
            params,
        }
    }

    pub fn to_value(&self) -> Value {
        json!({ "code": self.code, "params": self.params })
    }
}

// ---------------------------------------------------------------- progress steps
// `step` of a queued or running job (`GET /api/jobs/{id}`).

/// « En attente… »
pub const STEP_QUEUED: &str = "queued";
/// « Téléchargement depuis YouTube… »
pub const STEP_DOWNLOAD: &str = "download";
/// « Lecture du fichier… »
pub const STEP_READ: &str = "read";
/// « Détection du tempo et des mesures… »
pub const STEP_TEMPO: &str = "tempo";
/// « Séparation des instruments (chant, basse, accompagnement)… »
pub const STEP_SEPARATION: &str = "separation";
/// « Détection de la mélodie chantée… »
pub const STEP_MELODY: &str = "melody";
/// « Détection de la ligne de basse… »
pub const STEP_BASS: &str = "bass";
/// « Détection des notes de l'accompagnement… »
pub const STEP_ACCOMPANIMENT: &str = "accompaniment";
/// « Détection de toutes les notes… »
pub const STEP_NOTES: &str = "notes";
/// « Reconnaissance des instruments et du chant… »
pub const STEP_INSTRUMENTS: &str = "instruments";
/// « Détection fine des notes (guitare, piano)… »
pub const STEP_FINE_NOTES: &str = "fine_notes";
/// « Écriture de la tablature… »
pub const STEP_WRITING: &str = "writing";
/// « Terminé »
pub const STEP_DONE: &str = "done";

/// Steps the analysis worker may report, in pipeline order.
pub const WORKER_STEPS: [&str; 10] = [
    STEP_DOWNLOAD,
    STEP_READ,
    STEP_TEMPO,
    STEP_SEPARATION,
    STEP_MELODY,
    STEP_BASS,
    STEP_ACCOMPANIMENT,
    STEP_NOTES,
    STEP_INSTRUMENTS,
    STEP_FINE_NOTES,
];

// ---------------------------------------------------------------- HTTP errors
// Body: `{"detail": {"code": "...", "params": {...}}}`.

/// 404 — « Transcription introuvable. »
pub const JOB_NOT_FOUND: &str = "job_not_found";
/// 404 — « Cette transcription n'existe plus. Relancez-la. »
pub const JOB_GONE: &str = "job_gone";
/// 500 — « Une erreur inattendue est survenue. Réessayez ; si elle revient, relancez Guitab. »
pub const SERVER_ERROR: &str = "server_error";
/// 400 — « Les temps de l'extrait doivent s'écrire en minutes:secondes, par exemple 1:30. »
pub const BAD_TIME: &str = "bad_time";
/// 400 — « L'extrait est vide : la fin doit être après le début. »
pub const EMPTY_EXCERPT: &str = "empty_excerpt";
/// 400 — « Choisissez un fichier ou collez un lien YouTube. »
pub const NO_INPUT: &str = "no_input";
/// 400 — « Ce lien n'est pas un lien YouTube valide. Il doit ressembler à
/// https://www.youtube.com/watch?v=… ou https://youtu.be/… »
pub const BAD_YOUTUBE_URL: &str = "bad_youtube_url";
/// 503 — « ffmpeg n'est pas installé : Guitab ne peut pas lire les fichiers. Installez
/// ffmpeg puis relancez Guitab. »
pub const FFMPEG_MISSING: &str = "ffmpeg_missing";
/// 503 — no sentence in the reference implementation (analysis ran in-process there):
/// the analysis engine (Python environment or `engine/` folder) is missing or cannot
/// start. Suggested: « Le moteur d'analyse est introuvable ou ne démarre pas.
/// Relancez l'installation de Guitab. »
pub const ENGINE_MISSING: &str = "engine_missing";
/// 507 — « Il reste moins de 500 Mo sur le disque. Libérez de la place puis réessayez. »
/// Params: `min_mb`.
pub const DISK_FULL: &str = "disk_full";
/// 413 — « Ce fichier dépasse 2 Go. Utilisez un fichier plus léger. » Params: `max_gb`.
pub const FILE_TOO_LARGE: &str = "file_too_large";
/// 400 — « Ce fichier est vide. »
pub const EMPTY_FILE: &str = "empty_file";
/// 400 — no sentence in the reference implementation (the framework rejected the
/// request itself): the upload or form could not be read.
pub const BAD_REQUEST: &str = "bad_request";
/// 409 — « Cette tablature a été créée avant l'arrivée des retouches. Changez un réglage
/// (par exemple le niveau, puis remettez-le) pour la reconstruire. »
pub const NO_EDIT_STATE: &str = "no_edit_state";
/// 400 — « Retouche illisible. »
pub const EDIT_UNREADABLE: &str = "edit_unreadable";
/// 404 — « Le fichier d'origine n'est plus disponible. Déposez-le de nouveau. »
pub const SOURCE_GONE: &str = "source_gone";
/// 409 — « Cette transcription est déjà en cours. »
pub const ALREADY_RUNNING: &str = "already_running";
/// 409 — « Cette transcription est en cours : annulez-la d'abord. »
pub const JOB_BUSY: &str = "job_busy";
/// 404 — « Fichier introuvable. »
pub const FILE_NOT_FOUND: &str = "file_not_found";

// ---------------------------------------------------------------- setup
// No sentence in the reference implementation: setup was a batch file.

/// Setup step: looking for a Python 3.11 to 3.13 on the machine (installing it with
/// winget when allowed).
pub const SETUP_PYTHON: &str = "python";
/// Setup step: creating the engine's own Python environment.
pub const SETUP_VENV: &str = "venv";
/// Setup step: installing the note detection and audio packages.
pub const SETUP_BASE: &str = "base";
/// Setup step: installing PyTorch (the large download).
pub const SETUP_TORCH: &str = "torch";
/// Setup step: installing instrument separation.
pub const SETUP_SEPARATION: &str = "separation";
/// Setup step: installing beat and bar detection.
pub const SETUP_BEATS: &str = "beats";
/// Setup step: installing the specialised models (solo guitar, vocals, instruments).
pub const SETUP_MODELS: &str = "models";
/// Model weights downloaded ahead of the first analysis.
pub const SETUP_WEIGHTS: &str = "weights";
/// Setup step: looking for ffmpeg (installing it with winget when allowed).
pub const SETUP_FFMPEG: &str = "ffmpeg";
/// Setup step: downloading the playback sound banks.
pub const SETUP_SOUNDFONTS: &str = "soundfonts";
/// Setup step: starting the engine to check what it can do.
pub const SETUP_VERIFY: &str = "verify";

/// Setup error — no Python 3.11 to 3.13 was found (and it was not, or could not be,
/// installed automatically): the user must install Python from python.org.
pub const PYTHON_MISSING: &str = "python_missing";
/// Setup warning — git-lfs is not installed: the instrument-recognition model cannot be
/// downloaded at first analysis; everything else works.
pub const GIT_LFS_MISSING: &str = "git_lfs_missing";
/// 409 — a setup is already running (also answered to a new analysis meanwhile).
pub const SETUP_RUNNING: &str = "setup_running";
/// Setup error (mandatory step) or warning (optional step) — the step failed; details
/// are in `install.log`. Params: `step`.
pub const SETUP_FAILED: &str = "setup_failed";
/// Setup error or warning — the step failed because the Internet could not be reached.
/// Params: `step`.
pub const NETWORK: &str = "network";

// ---------------------------------------------------------------- application update
// No sentence in the reference implementation: updating from inside came with this version.

/// 409 — an analysis, a setup or another update is running: the update waits for it.
pub const UPDATE_BUSY: &str = "update_busy";
/// 409 — this copy cannot replace itself (run from the source folder, or its folder cannot
/// be written): the new version has to be downloaded by hand.
pub const UPDATE_MANUAL: &str = "update_manual";
/// 500 — the update could not be read, unpacked or put in place; nothing was changed
/// that prevents the installed version from starting.
pub const UPDATE_FAILED: &str = "update_failed";

// ---------------------------------------------------------------- library
// No sentence in the reference implementation: the library came with this version.

/// 400 — renaming: the title must hold 1 to 200 characters once trimmed.
pub const BAD_TITLE: &str = "bad_title";
/// 413 — the imported file is larger than the limit. Params: `max_mb`.
pub const IMPORT_TOO_BIG: &str = "import_too_big";
/// 415 — the imported file is of a kind that cannot be opened. Params: `format` (its
/// extension, lower case).
pub const IMPORT_UNSUPPORTED: &str = "import_unsupported";
/// 400 — the imported `.guitab` bundle is not readable (not JSON, wrong shape, or no
/// tablature can be built from it).
pub const IMPORT_INVALID: &str = "import_invalid";
/// 409 — the action needs an analysis (settings, new analysis, manual edits) and the
/// job is an imported tablature, shown as it is.
pub const IMPORTED_TAB: &str = "imported_tab";

// ---------------------------------------------------------------- build errors
// HTTP 422 from the options and edit routes; job error after an analysis.

/// « Aucune note exploitable avec ces réglages. Essayez l'autre type de tablature ou
/// relancez l'analyse avec une sensibilité plus élevée. »
pub const NO_USABLE_NOTES: &str = "no_usable_notes";
/// « Aucune note jouable avec cet accordage. Essayez l'accordage standard. »
pub const NO_PLAYABLE_NOTES: &str = "no_playable_notes";
/// « Il faut une valeur par corde. »
pub const EDIT_STRING_COUNT: &str = "edit_string_count";
/// « Les cases vont de 0 à {max_fret} avec ces réglages. » Params: `max_fret`.
pub const EDIT_FRET_RANGE: &str = "edit_fret_range";
/// « Ce temps est hors de la partition. »
pub const EDIT_SLOT_RANGE: &str = "edit_slot_range";
/// « La tablature ne peut pas être vide : gardez au moins une note. »
pub const EDIT_EMPTY: &str = "edit_empty";

// ---------------------------------------------------------------- job errors
// `error` of a failed job. The analysis worker reports its own codes (unreadable
// file, silence, YouTube failures, ...): they are passed through unchanged.

/// « Une erreur inattendue a interrompu l'analyse. Réessayez ; si elle revient, essayez
/// un extrait plus court ou un autre fichier. (Détail technique : …) » — the worker
/// stopped without reporting an error. Params: `exit` (exit status, when known).
pub const INTERNAL: &str = "internal";

// ---------------------------------------------------------------- warnings
// `warnings` of a build result.

/// A sentence stored by an older analysis, kept verbatim. Params: `text`.
pub const WARN_LEGACY: &str = "legacy";
/// « La voix de ce morceau est difficile à suivre (chœurs, voix criée ou parlée) : la
/// mélodie est approximative. Pour des notes justes, transcrivez plutôt une reprise du
/// morceau à la guitare seule, avec « Notes exactes ». »
pub const WARN_SHAKY_MELODY: &str = "shaky_melody";
/// « Ce morceau descend plus bas que la corde grave de l'accordage choisi : il est sans
/// doute joué dans un autre accordage (Drop D, DADGAD, un ton plus bas…). Essayez-en un
/// autre dans « Accordage » : les doigtés seront plus simples. »
pub const WARN_BELOW_TUNING: &str = "below_tuning";
/// « Très peu de notes ont été trouvées : le résultat est sans doute incomplet. Essayez
/// d'augmenter la sensibilité. »
pub const WARN_FEW_NOTES: &str = "few_notes";
