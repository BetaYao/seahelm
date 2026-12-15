//! whisper.cpp, loaded on first use and let go after a while unused: the
//! model holds about a GB of memory, and voice is used in bursts. One clip
//! at a time; callers run this off the async runtime.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

struct Loaded {
    path: PathBuf,
    ctx: WhisperContext,
    used: Instant,
}

static ENGINE: Mutex<Option<Loaded>> = Mutex::new(None);

/// Let the model go when nothing has used it for `idle`.
pub fn unload_if_idle(idle: Duration) {
    let mut slot = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|l| l.used.elapsed() >= idle) {
        *slot = None;
        if !idle.is_zero() {
            eprintln!("seahelm-gateway: voice: model unloaded after {} min idle", idle.as_secs() / 60);
        }
    }
}

/// `pcm` (16 kHz mono) as text. `language` None detects it.
pub fn transcribe(model: &Path, pcm: &[f32], language: Option<&str>, prompt: &str) -> Result<String, String> {
    // Without this whisper.cpp prints every layer it loads to stderr, which
    // is the gateway's log.
    whisper_rs::install_logging_hooks();
    let mut slot = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|l| l.path != model) {
        *slot = None;
    }
    if slot.is_none() {
        let started = Instant::now();
        let path = model.to_str().ok_or("model path is not UTF-8")?;
        let ctx = WhisperContext::new_with_params(path, WhisperContextParameters::default()).map_err(|e| format!("loading {}: {e}", model.display()))?;
        eprintln!("seahelm-gateway: voice: loaded {} in {:.1}s", model.display(), started.elapsed().as_secs_f32());
        *slot = Some(Loaded { path: model.to_path_buf(), ctx, used: Instant::now() });
    }
    let loaded = slot.as_mut().expect("loaded above");
    loaded.used = Instant::now();
    let mut state = loaded.ctx.create_state().map_err(|e| e.to_string())?;
    let mut params = FullParams::new(SamplingStrategy::BeamSearch { beam_size: 5, patience: -1.0 });
    params.set_language(Some(language.unwrap_or("auto")));
    params.set_n_threads(std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4) as i32);
    if !prompt.is_empty() {
        params.set_initial_prompt(prompt);
    }
    params.set_no_context(true);
    params.set_no_timestamps(true);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    let started = Instant::now();
    state.full(params, pcm).map_err(|e| e.to_string())?;
    let mut text = String::new();
    for segment in state.as_iter() {
        // A segment whisper itself thinks is not speech is the usual source
        // of invented text.
        if segment.no_speech_probability() > 0.8 {
            continue;
        }
        if let Ok(s) = segment.to_str_lossy() {
            text.push_str(&s);
        }
    }
    eprintln!("seahelm-gateway: voice: {:.1}s of audio in {:.1}s", pcm.len() as f32 / super::audio::RATE as f32, started.elapsed().as_secs_f32());
    Ok(text)
}
