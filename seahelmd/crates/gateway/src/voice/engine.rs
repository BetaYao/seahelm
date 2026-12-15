//! whisper.cpp, loaded on first use and let go after a while unused: the
//! model holds about a GB of memory, and voice is used in bursts. One clip
//! at a time; callers run this off the async runtime.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
    transcribe_with(model, pcm, &Pass { language, prompt, ..Pass::default() }).map(|h| h.text)
}

/// Load the model and write down a second of quiet, so the Metal shaders
/// whisper.cpp compiles from source on its first use (seconds, the first
/// time after a whisper.cpp or macOS update; cached by the system after)
/// are compiled while nobody waits; then let the model go.
pub fn warm_up(model: &Path) -> Result<(), String> {
    // Already loaded: a clip came first and compiled them.
    if ENGINE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|l| l.path == model) {
        return Ok(());
    }
    let started = Instant::now();
    let quiet: Vec<f32> = (0..super::audio::RATE).map(|i| ((i * 7919) % 200) as f32 / 200.0 * 1e-3).collect();
    transcribe_with(model, &quiet, &Pass { max_tokens: Some(4), ..Pass::default() })?;
    unload_if_idle(Duration::ZERO);
    eprintln!("seahelm-gateway: voice: warmed up in {:.1}s", started.elapsed().as_secs_f32());
    Ok(())
}

/// How one pass listens.
#[derive(Default)]
pub struct Pass<'a> {
    /// None detects it, which costs whisper an encoder pass of its own.
    pub language: Option<&'a str>,
    pub prompt: &'a str,
    /// Greedy decoding, for the words shown while the user still speaks:
    /// quicker than the beam search the final words get.
    pub fast: bool,
    /// Set to stop the pass early: the final words cancel the provisional
    /// ones still being written down, so the user waits for one pass.
    pub abort: Option<Arc<AtomicBool>>,
    /// The warm-up's: a few tokens are enough to compile the decoder's shaders.
    pub max_tokens: Option<i32>,
}

/// What a pass heard, and the language whisper heard it in.
pub struct Heard {
    pub text: String,
    pub language: Option<String>,
}

pub fn transcribe_with(model: &Path, pcm: &[f32], pass: &Pass) -> Result<Heard, String> {
    let (language, prompt) = (pass.language, pass.prompt);
    let mut slot = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let loaded = load(&mut slot, model)?;
    let mut state = loaded.ctx.create_state().map_err(|e| e.to_string())?;
    let strategy = if pass.fast { SamplingStrategy::Greedy { best_of: 1 } } else { SamplingStrategy::BeamSearch { beam_size: 5, patience: -1.0 } };
    let mut params = FullParams::new(strategy);
    params.set_language(Some(language.unwrap_or("auto")));
    params.set_n_threads(std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4) as i32);
    if !prompt.is_empty() {
        params.set_initial_prompt(prompt);
    }
    if let Some(n) = pass.max_tokens {
        params.set_max_tokens(n);
    }
    // whisper-rs's `set_abort_callback_safe` reads its boxed closure back
    // as the wrong type (a `Box<dyn FnMut>` taken for the closure itself),
    // so every pass given one aborted at once: the flag goes in directly.
    if let Some(flag) = &pass.abort {
        unsafe extern "C" fn aborted(data: *mut std::ffi::c_void) -> bool {
            // SAFETY: `data` is the flag below, alive until `full` returns.
            unsafe { (*(data as *const AtomicBool)).load(Ordering::Relaxed) }
        }
        // SAFETY: the Arc in `pass` outlives `state.full`, the only caller.
        unsafe {
            params.set_abort_callback(Some(aborted));
            params.set_abort_callback_user_data(Arc::as_ptr(flag) as *mut std::ffi::c_void);
        }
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
    let heard_in = match language {
        Some(l) => Some(l.to_string()),
        None => whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_string),
    };
    // Words shown as they are said come every second or so, and the
    // warm-up logs its own line: neither is logged here.
    if !pass.fast && pass.max_tokens.is_none() {
        eprintln!("seahelm-gateway: voice: {:.1}s of audio in {:.1}s", pcm.len() as f32 / super::audio::RATE as f32, started.elapsed().as_secs_f32());
    }
    Ok(Heard { text, language: heard_in })
}

/// Load the model now, ahead of the words: on a press of the microphone, so
/// a load overlaps the user speaking rather than following it.
pub fn preload(model: &Path) -> Result<(), String> {
    let mut slot = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    load(&mut slot, model).map(|_| ())
}

/// The model at `model`, loaded into `slot` unless it is there already.
fn load<'a>(slot: &'a mut Option<Loaded>, model: &Path) -> Result<&'a mut Loaded, String> {
    // Without this whisper.cpp prints every layer it loads to stderr, which
    // is the gateway's log.
    whisper_rs::install_logging_hooks();
    if slot.as_ref().is_some_and(|l| l.path != model) {
        *slot = None;
    }
    if slot.is_none() {
        let started = Instant::now();
        let path = model.to_str().ok_or("model path is not UTF-8")?;
        // Flash attention: what whisper-cli runs with; whisper-rs leaves it
        // off. The same words, the encoder a little faster on the GPU.
        let mut cp = WhisperContextParameters::default();
        cp.flash_attn(true);
        let ctx = WhisperContext::new_with_params(path, cp).map_err(|e| format!("loading {}: {e}", model.display()))?;
        eprintln!("seahelm-gateway: voice: loaded {} in {:.1}s", model.display(), started.elapsed().as_secs_f32());
        *slot = Some(Loaded { path: model.to_path_buf(), ctx, used: Instant::now() });
    }
    let loaded = slot.as_mut().expect("loaded above");
    loaded.used = Instant::now();
    Ok(loaded)
}
