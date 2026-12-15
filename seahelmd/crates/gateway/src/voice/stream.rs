//! A recording that arrives while the user speaks (`voice.stream_*`): the
//! page sends 16 kHz 16-bit PCM every half second, and whenever enough new
//! sound has come in, the words so far are written down quickly and sent
//! back as `voice.partial`, so the user sees them as they speak. Closing the
//! stream writes the whole of it down properly — those are the words that
//! stay. Pure state; `web::session` runs the passes.

use std::path::PathBuf;

use super::audio::RATE;

const SECOND: usize = RATE as usize;
/// No words before this much sound: whisper invents some for a breath.
pub const FIRST_PARTIAL: usize = SECOND * 8 / 10;
/// New sound that earns another provisional pass.
pub const PARTIAL_STEP: usize = SECOND * 7 / 10;
/// A provisional pass hears at most the last this much. whisper listens in
/// 30-second windows; past one, a pass over everything costs a window more
/// each time, and what is said now matters more than how it began.
pub const PARTIAL_WINDOW: usize = SECOND * 25;
/// The most a stream takes. The page stops at 2 minutes; this is its slack.
pub const MAX_SAMPLES: usize = SECOND * 130;
/// A language whisper detected over less than this is a guess.
const DETECT_MIN: usize = SECOND * 3 / 2;

/// One provisional pass to run.
#[derive(Debug, Clone, PartialEq)]
pub struct PartialJob {
    pub seq: u64,
    pub pcm: Vec<f32>,
    /// The start was left out (`PARTIAL_WINDOW`).
    pub clipped: bool,
    /// None: whisper is to detect it.
    pub language: Option<String>,
}

#[derive(Debug)]
pub struct Stream {
    pub model: PathBuf,
    pub prompt: String,
    /// The language the user fixed in settings.
    fixed: Option<String>,
    pcm: Vec<f32>,
    /// Sound covered by the last provisional pass started.
    partial_from: usize,
    running: bool,
    seq: u64,
    /// Languages detected by provisional passes over enough sound.
    detected: Vec<String>,
}

impl Stream {
    pub fn new(model: PathBuf, prompt: String, fixed: Option<String>) -> Stream {
        Stream { model, prompt, fixed, pcm: Vec::new(), partial_from: 0, running: false, seq: 0, detected: Vec::new() }
    }

    #[cfg(test)]
    fn samples(&self) -> usize {
        self.pcm.len()
    }

    /// Add little-endian 16-bit samples.
    pub fn append_pcm16(&mut self, bytes: &[u8]) -> Result<(), String> {
        if !bytes.len().is_multiple_of(2) {
            return Err("PCM of an odd number of bytes".into());
        }
        if self.pcm.len() + bytes.len() / 2 > MAX_SAMPLES {
            return Err(format!("a recording is at most {} seconds", MAX_SAMPLES / SECOND));
        }
        self.pcm.extend(bytes.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0));
        Ok(())
    }

    /// The language to listen in: the user's, else one whisper detected the
    /// same twice running over enough sound. A single early guess is not
    /// trusted — whisper told it is English writes Chinese speech down in
    /// English translation.
    pub fn language(&self) -> Option<String> {
        if let Some(l) = &self.fixed {
            return Some(l.clone());
        }
        match self.detected.as_slice() {
            [.., a, b] if a == b => Some(b.clone()),
            _ => None,
        }
    }

    /// The next provisional pass, when one is due and none is running.
    pub fn next_partial(&mut self) -> Option<PartialJob> {
        let len = self.pcm.len();
        if self.running || len < FIRST_PARTIAL || len - self.partial_from < PARTIAL_STEP {
            return None;
        }
        self.running = true;
        self.partial_from = len;
        self.seq += 1;
        let from = len.saturating_sub(PARTIAL_WINDOW);
        Some(PartialJob { seq: self.seq, pcm: self.pcm[from..].to_vec(), clipped: from > 0, language: self.language() })
    }

    /// A provisional pass ended; `heard_in` is the language whisper heard
    /// when it was asked to detect one.
    pub fn partial_done(&mut self, job: &PartialJob, heard_in: Option<String>) {
        self.running = false;
        if job.language.is_none() && job.pcm.len() >= DETECT_MIN {
            if let Some(l) = heard_in {
                self.detected.push(l);
            }
        }
    }

    /// Everything said, for the final pass.
    pub fn take_pcm(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.pcm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(fixed: Option<&str>) -> Stream {
        Stream::new(PathBuf::from("/m.bin"), String::new(), fixed.map(str::to_string))
    }

    fn feed(s: &mut Stream, samples: usize) {
        s.append_pcm16(&vec![0u8; samples * 2]).unwrap();
    }

    #[test]
    fn pcm16_becomes_floats() {
        let mut s = stream(None);
        s.append_pcm16(&[0x00, 0x40, 0x00, 0x80]).unwrap();
        assert_eq!(s.take_pcm(), vec![0.5, -1.0]);
        assert!(s.append_pcm16(&[1, 2, 3]).is_err());
    }

    #[test]
    fn too_long_is_refused() {
        let mut s = stream(None);
        feed(&mut s, MAX_SAMPLES);
        assert!(s.append_pcm16(&[0, 0]).is_err());
        assert_eq!(s.samples(), MAX_SAMPLES);
    }

    #[test]
    fn partials_wait_for_sound_and_for_each_other() {
        let mut s = stream(None);
        feed(&mut s, FIRST_PARTIAL - 1);
        assert!(s.next_partial().is_none(), "too little yet");
        feed(&mut s, 1);
        let job = s.next_partial().unwrap();
        assert_eq!((job.seq, job.pcm.len(), job.clipped), (1, FIRST_PARTIAL, false));
        feed(&mut s, PARTIAL_STEP);
        assert!(s.next_partial().is_none(), "one at a time");
        s.partial_done(&job, None);
        let next = s.next_partial().unwrap();
        assert_eq!((next.seq, next.pcm.len()), (2, FIRST_PARTIAL + PARTIAL_STEP));
        s.partial_done(&next, None);
        feed(&mut s, PARTIAL_STEP - 1);
        assert!(s.next_partial().is_none(), "not enough new sound");
    }

    #[test]
    fn a_long_stream_hears_its_tail() {
        let mut s = stream(None);
        feed(&mut s, PARTIAL_WINDOW + SECOND);
        let job = s.next_partial().unwrap();
        assert!(job.clipped);
        assert_eq!(job.pcm.len(), PARTIAL_WINDOW);
    }

    #[test]
    fn a_language_is_trusted_once_heard_twice() {
        let mut s = stream(None);
        feed(&mut s, FIRST_PARTIAL);
        let early = s.next_partial().unwrap();
        s.partial_done(&early, Some("en".into()));
        assert_eq!(s.language(), None, "under a second and a half is a guess");
        feed(&mut s, SECOND);
        let a = s.next_partial().unwrap();
        s.partial_done(&a, Some("zh".into()));
        assert_eq!(s.language(), None, "once is not enough");
        feed(&mut s, SECOND);
        let b = s.next_partial().unwrap();
        assert_eq!(b.language, None);
        s.partial_done(&b, Some("zh".into()));
        assert_eq!(s.language().as_deref(), Some("zh"));
        feed(&mut s, SECOND);
        assert_eq!(s.next_partial().unwrap().language.as_deref(), Some("zh"));
    }

    #[test]
    fn disagreeing_guesses_settle_nothing() {
        let mut s = stream(None);
        for l in ["zh", "en"] {
            feed(&mut s, 2 * SECOND);
            let j = s.next_partial().unwrap();
            s.partial_done(&j, Some(l.into()));
        }
        assert_eq!(s.language(), None);
    }

    #[test]
    fn the_users_language_wins() {
        let mut s = stream(Some("en"));
        feed(&mut s, 2 * SECOND);
        let j = s.next_partial().unwrap();
        assert_eq!(j.language.as_deref(), Some("en"));
        s.partial_done(&j, Some("zh".into()));
        assert_eq!(s.language().as_deref(), Some("en"));
    }
}
