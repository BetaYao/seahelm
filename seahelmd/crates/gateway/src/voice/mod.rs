//! Voice input: speech to text on this machine, for seahelm-web's microphone
//! (`voice.transcribe`) and Telegram's voice notes. whisper.cpp does the
//! listening (`engine`, behind the `voice` feature); the text goes where
//! typed text would — the web composer for the user to read before sending,
//! Telegram's order path with the transcript shown back.
//!
//! Off until the user turns it on (`voice.enabled`), which fetches the model
//! (`model`); a build without the feature says so and offers nothing.

pub mod audio;
#[cfg(feature = "voice")]
mod engine;
pub mod model;
pub mod prompt;
pub mod stream;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::gateway::Gateway;
use crate::store::VoiceConfig;

/// Whether this build can listen at all.
pub const COMPILED: bool = cfg!(feature = "voice");

/// How long the model stays loaded unused.
const IDLE_UNLOAD: Duration = Duration::from_secs(10 * 60);
/// How long after the gateway starts before the model is warmed up: the app
/// that started it is still launching.
const WARM_UP_DELAY: Duration = Duration::from_secs(20);

/// Sound to transcribe, as it arrived.
#[cfg_attr(not(feature = "voice"), allow(dead_code))]
pub enum Audio {
    /// seahelm-web's recording, decoded in the page: 16-bit PCM WAV.
    Wav(Vec<u8>),
    /// A Telegram voice note.
    OggOpus(Vec<u8>),
}

#[derive(Default)]
struct Fetch {
    running: bool,
    got: u64,
    total: u64,
    error: Option<String>,
}

#[derive(Default)]
pub struct Voice {
    fetch: Mutex<Fetch>,
    /// One transcription at a time; the next waits its turn.
    busy: tokio::sync::Mutex<()>,
    /// The model this process has warmed up (`warm_up`), or is warming.
    warmed: Mutex<Option<std::path::PathBuf>>,
    /// Raised to cut a provisional pass short when final words are wanted.
    abort_partial: Arc<AtomicBool>,
}

/// Why a clip was not transcribed, said to the user as is.
pub type Refusal = String;

impl Voice {
    pub fn new() -> Arc<Voice> {
        Arc::new(Voice::default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Fetch> {
        self.fetch.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a clip sent now would be transcribed.
    pub fn ready(&self, cfg: &VoiceConfig) -> bool {
        COMPILED && cfg.enabled && model::path_for(&cfg.model, cfg.model_path.as_deref()).is_ok_and(|p| model::looks_like_model(&p))
    }

    /// For the settings page and `voice.status`: `state` is `unavailable`
    /// (not in this build), `off`, `absent`, `fetching`, `failed` or `ready`.
    pub fn status(&self, cfg: &VoiceConfig) -> Value {
        let path = model::path_for(&cfg.model, cfg.model_path.as_deref());
        let f = self.lock();
        let state = if !COMPILED {
            "unavailable"
        } else if !cfg.enabled {
            "off"
        } else if self.ready(cfg) {
            "ready"
        } else if f.running {
            "fetching"
        } else if f.error.is_some() || path.is_err() {
            "failed"
        } else {
            "absent"
        };
        let models: Vec<Value> = model::MODELS.iter().map(|m| json!({"name": m.name, "megabytes": m.megabytes, "note": m.note})).collect();
        json!({
            "compiled": COMPILED, "enabled": cfg.enabled, "state": state,
            "model": cfg.model, "model_path": cfg.model_path, "language": cfg.language,
            "path": path.as_ref().ok().map(|p| p.to_string_lossy().into_owned()),
            "got": f.got, "total": f.total,
            "error": f.error.clone().or_else(|| path.err()),
            "models": models,
        })
    }

    /// Start fetching the configured model unless it is here, fetching, or
    /// the user brought their own.
    pub fn fetch(self: &Arc<Self>, gw: &Arc<Gateway>) {
        let cfg = gw.store().config.voice.clone();
        if !COMPILED || !cfg.enabled || cfg.model_path.as_deref().is_some_and(|p| !p.trim().is_empty()) || self.ready(&cfg) {
            return;
        }
        let Some(m) = model::find(&cfg.model) else { return };
        {
            let mut f = self.lock();
            if f.running {
                return;
            }
            *f = Fetch { running: true, ..Fetch::default() };
        }
        gw.emit(json!({"type": "voice.changed"}));
        let (me, gw) = (self.clone(), gw.clone());
        gw.runtime.clone().spawn(async move {
            let progress = {
                let (me, gw) = (me.clone(), gw.clone());
                move |got: u64, total: u64| {
                    {
                        let mut f = me.lock();
                        f.got = got;
                        f.total = total;
                    }
                    gw.emit(json!({"type": "voice.changed"}));
                }
            };
            let result = model::fetch(m, &model::dir(), progress).await;
            {
                let mut f = me.lock();
                f.running = false;
                f.error = result.as_ref().err().cloned();
            }
            gw.emit(json!({"type": "voice.changed"}));
            match result {
                Ok(p) => {
                    eprintln!("seahelm-gateway: voice: model ready at {}", p.display());
                    me.warm_up(&gw, Duration::ZERO);
                    // Another model picked meanwhile: fetch that one now.
                    me.fetch(&gw);
                }
                Err(e) => eprintln!("seahelm-gateway: voice: model fetch failed: {e}"),
            }
        });
    }

    /// What was said in `audio`. `pane`, the pane the words are for, puts
    /// its worktree first among the names whisper is taught.
    pub async fn transcribe(&self, gw: &Arc<Gateway>, audio: Audio, pane: Option<&str>) -> Result<String, Refusal> {
        let cfg = gw.store().config.voice.clone();
        let path = self.usable(&cfg)?;
        let language = fixed_language(&cfg);
        let prompt = self.prompt(gw, language.as_deref(), pane).await;
        let _turn = self.busy.lock().await;
        let text = tokio::task::spawn_blocking(move || listen(&path, audio, language.as_deref(), &prompt).map(|t| prompt::clean(&t, &prompt)))
            .await
            .map_err(|e| e.to_string())??;
        if text.is_empty() {
            return Err("Heard nothing to write down.".into());
        }
        Ok(text)
    }

    /// A stream for words said live (`stream`), its prompt worked out now,
    /// and the model loaded meanwhile, so it is in memory by the time the
    /// user stops speaking.
    pub async fn open_stream(&self, gw: &Arc<Gateway>, pane: Option<&str>) -> Result<stream::Stream, Refusal> {
        let cfg = gw.store().config.voice.clone();
        let path = self.usable(&cfg)?;
        #[cfg(feature = "voice")]
        {
            let model = path.clone();
            tokio::task::spawn_blocking(move || {
                if let Err(e) = engine::preload(&model) {
                    eprintln!("seahelm-gateway: voice: {e}");
                }
            });
        }
        let language = fixed_language(&cfg);
        let prompt = self.prompt(gw, language.as_deref(), pane).await;
        Ok(stream::Stream::new(path, prompt, language))
    }

    /// The words so far, written down quickly; None when another pass holds
    /// the model (this one is skipped: the next half second brings another),
    /// or when there was nothing to hear. With the language whisper heard.
    pub async fn partial(&self, model: PathBuf, job: &stream::PartialJob, prompt: String) -> Option<(String, Option<String>)> {
        let _turn = self.busy.try_lock().ok()?;
        // Final words are waiting for the model: leave it to them. (`finish`
        // lowers the flag once it holds the model, so it never stays up.)
        if self.abort_partial.load(Ordering::Relaxed) {
            return None;
        }
        let (pcm, language, abort) = (job.pcm.clone(), job.language.clone(), self.abort_partial.clone());
        let heard = tokio::task::spawn_blocking(move || listen_pcm(&model, &pcm, language.as_deref(), &prompt, true, Some(abort)).map(|(t, l)| (prompt::clean(&t, &prompt), l)))
            .await
            .ok()?
            .ok()?;
        Some(heard)
    }

    /// The words that stay: the whole stream, the careful way. A provisional
    /// pass still running is cut short rather than waited out.
    pub async fn finish(&self, stream: &mut stream::Stream) -> Result<String, Refusal> {
        let (model, prompt, language) = (stream.model.clone(), stream.prompt.clone(), stream.language());
        let pcm = stream.take_pcm();
        self.abort_partial.store(true, Ordering::Relaxed);
        let _turn = self.busy.lock().await;
        self.abort_partial.store(false, Ordering::Relaxed);
        let text = tokio::task::spawn_blocking(move || listen_pcm(&model, &pcm, language.as_deref(), &prompt, false, None).map(|(t, _)| prompt::clean(&t, &prompt)))
            .await
            .map_err(|e| e.to_string())??;
        if text.is_empty() {
            return Err("Heard nothing to write down.".into());
        }
        Ok(text)
    }

    /// The model to listen with, or why there is none to use.
    fn usable(&self, cfg: &VoiceConfig) -> Result<PathBuf, Refusal> {
        if !COMPILED {
            return Err("This seahelm-gateway was built without voice input.".into());
        }
        if !cfg.enabled {
            return Err("Voice input is off. Turn it on in Seahelm Settings ▸ Pairing ▸ Voice input.".into());
        }
        if !self.ready(cfg) {
            let f = self.lock();
            return Err(if f.running && f.total > 0 {
                format!("The speech model is still downloading ({}%).", f.got * 100 / f.total)
            } else if f.running {
                "The speech model is still downloading.".into()
            } else {
                format!("The speech model is not on this Mac yet{}.", f.error.as_deref().map(|e| format!(" ({e})")).unwrap_or_default())
            });
        }
        model::path_for(&cfg.model, cfg.model_path.as_deref())
    }

    /// What whisper is told first: a line in the language the words are in
    /// — the user's fixed one, else the one First Mate speaks with them —
    /// and the fleet's names, `pane`'s worktree first.
    async fn prompt(&self, gw: &Arc<Gateway>, language: Option<&str>, pane: Option<&str>) -> String {
        let lang = match language {
            Some(l) => Some(l.to_string()),
            None => gw.core.call("autopilot.state", json!({})).await.ok().and_then(|s| s["language"].as_str().map(str::to_string)),
        };
        prompt::initial_prompt(lang.as_deref(), &self.terms(gw, pane).await)
    }

    /// Once per process and model, after `delay`: load the model and write
    /// down a moment of quiet, then let it go (`engine::warm_up`). whisper.cpp
    /// compiles its Metal shaders from source on first use, and the first
    /// clip after a whisper.cpp or macOS update waited seconds for that; the
    /// system keeps what it compiled, so this pays it while nobody waits.
    /// A clip that arrives meanwhile waits its turn, as behind any other.
    pub fn warm_up(self: &Arc<Self>, gw: &Arc<Gateway>, delay: Duration) {
        let cfg = gw.store().config.voice.clone();
        if !self.ready(&cfg) {
            return;
        }
        let Ok(path) = model::path_for(&cfg.model, cfg.model_path.as_deref()) else { return };
        {
            let mut warmed = self.warmed.lock().unwrap_or_else(|e| e.into_inner());
            if warmed.as_ref() == Some(&path) {
                return;
            }
            *warmed = Some(path.clone());
        }
        let me = self.clone();
        gw.runtime.clone().spawn(async move {
            tokio::time::sleep(delay).await;
            let _turn = me.busy.lock().await;
            match tokio::task::spawn_blocking(move || warm(&path)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("seahelm-gateway: voice: warm-up failed: {e}"),
                Err(e) => eprintln!("seahelm-gateway: voice: warm-up failed: {e}"),
            }
        });
    }

    /// The fleet's names, `pane`'s worktree first.
    async fn terms(&self, gw: &Arc<Gateway>, pane: Option<&str>) -> Vec<String> {
        let (wts, panes) = tokio::join!(gw.core.call("worktree.list", json!({})), gw.core.call("pane.list", json!({})));
        let paths: Vec<String> = wts.ok().and_then(|r| r["worktrees"].as_array().cloned()).unwrap_or_default().iter().filter_map(|w| w["worktree_path"].as_str().map(str::to_string)).collect();
        let first = pane.and_then(|key| {
            panes.ok()?["panes"].as_array()?.iter().find(|p| p["pane_session_key"].as_str() == Some(key) || p["pane_id"].as_str() == Some(key))?["worktree_path"].as_str().map(str::to_string)
        });
        prompt::fleet_terms(&paths, first.as_deref())
    }

    /// Let the model go while voice sits unused; run for as long as the
    /// gateway does.
    pub async fn unload_when_idle(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            #[cfg(feature = "voice")]
            tokio::task::spawn_blocking(|| engine::unload_if_idle(IDLE_UNLOAD));
            #[cfg(not(feature = "voice"))]
            let _ = IDLE_UNLOAD;
        }
    }
}

/// Let the model go now. Before a process returns from main: whisper's Metal
/// buffers must be freed before ggml's own exit-time teardown of the device,
/// which aborts on any still held.
pub fn unload() {
    #[cfg(feature = "voice")]
    engine::unload_if_idle(Duration::ZERO);
}

/// Decode `audio` and write it down with the model at `model`: the raw text,
/// before `prompt::clean`. Blocking.
#[cfg(feature = "voice")]
pub fn listen(model: &std::path::Path, audio: Audio, language: Option<&str>, prompt: &str) -> Result<String, Refusal> {
    let pcm = match audio {
        Audio::Wav(b) => audio::wav_to_pcm(&b)?,
        Audio::OggOpus(b) => audio::ogg_opus_to_pcm(&b)?,
    };
    if pcm.len() < (audio::RATE / 4) as usize || !audio::loud_enough(&pcm) {
        return Ok(String::new());
    }
    engine::transcribe(model, &pcm, language, prompt)
}

#[cfg(feature = "voice")]
fn warm(model: &std::path::Path) -> Result<(), Refusal> {
    engine::warm_up(model)
}

#[cfg(not(feature = "voice"))]
fn warm(_: &std::path::Path) -> Result<(), Refusal> {
    Ok(())
}

/// `pcm` (16 kHz mono) written down: the raw text and the language heard.
/// `fast` for words shown while the user still speaks. Blocking.
#[cfg(feature = "voice")]
fn listen_pcm(model: &std::path::Path, pcm: &[f32], language: Option<&str>, prompt: &str, fast: bool, abort: Option<Arc<AtomicBool>>) -> Result<(String, Option<String>), Refusal> {
    if pcm.len() < (audio::RATE / 4) as usize || !audio::loud_enough(pcm) {
        return Ok((String::new(), None));
    }
    let heard = engine::transcribe_with(model, pcm, &engine::Pass { language, prompt, fast, abort, max_tokens: None })?;
    Ok((heard.text, heard.language))
}

#[cfg(not(feature = "voice"))]
fn listen_pcm(_: &std::path::Path, _: &[f32], _: Option<&str>, _: &str, _: bool, _: Option<Arc<AtomicBool>>) -> Result<(String, Option<String>), Refusal> {
    Err("This seahelm-gateway was built without voice input.".into())
}

/// The language the user fixed in settings; None detects it.
fn fixed_language(cfg: &VoiceConfig) -> Option<String> {
    cfg.language.clone().filter(|l| !l.is_empty() && l != "auto")
}

#[cfg(not(feature = "voice"))]
pub fn listen(_: &std::path::Path, _: Audio, _: Option<&str>, _: &str) -> Result<String, Refusal> {
    Err("This seahelm-gateway was built without voice input.".into())
}

/// Turning voice on fetches its model; so does picking another one.
pub async fn follow_config(gw: Arc<Gateway>) {
    let mut config = gw.config();
    loop {
        let wants = {
            let c = &config.borrow_and_update().0.voice;
            c.enabled
        };
        if wants {
            gw.voice.fetch(&gw);
            gw.voice.warm_up(&gw, WARM_UP_DELAY);
        }
        if config.changed().await.is_err() {
            return;
        }
    }
}
