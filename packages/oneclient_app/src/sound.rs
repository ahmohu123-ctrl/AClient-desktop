//! The launcher's own sound: four short cues, decoded once and mixed on a thread of
//! their own, so a cue never touches a frame.
//!
//! Two ways out. Normally the thread opens the default device and mixes into it. A
//! machine with no audio device is not an error: the thread says so once, drops the
//! cues and the launcher carries on in silence.
//!
//! With `ACLINTE_SOUND_RAW` set the thread writes the cues into a raw 44.1 kHz stereo
//! PCM file at the times they fired instead of playing them, so a headless capture can
//! have the real sound muxed onto its video. That is how the take gets a soundtrack on
//! a runner with no sound card.

use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};

use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source};

use crate::AppAssets;

/// The four cues Ahmed picked, each with the gain the set was levelled for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// The mark spins and flies into the header
    Intro,
    /// The home stops moving
    Settle,
    /// PLAY is pressed
    Play,
    /// A row or a button takes the pointer
    Hover,
}

impl Cue {
    fn asset(self) -> &'static str {
        match self {
            Cue::Intro => "aclinte/aclient-intro.wav",
            Cue::Settle => "aclinte/aclient-settle.wav",
            Cue::Play => "aclinte/aclient-play.wav",
            Cue::Hover => "aclinte/aclient-hover.wav",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Cue::Intro => "intro",
            Cue::Settle => "settle",
            Cue::Play => "play",
            Cue::Hover => "hover",
        }
    }

    fn index(self) -> usize {
        match self {
            Cue::Intro => 0,
            Cue::Settle => 1,
            Cue::Play => 2,
            Cue::Hover => 3,
        }
    }

    /// The mix levels the set was made for: intro and settle +4 dB, play +3, hover +2.
    fn gain(self) -> f32 {
        match self {
            Cue::Intro | Cue::Settle => 1.585,
            Cue::Play => 1.413,
            Cue::Hover => 1.259,
        }
    }
}

const CUES: [Cue; 4] = [Cue::Intro, Cue::Settle, Cue::Play, Cue::Hover];
/// The cues are all 44.1 kHz stereo, and so is the capture.
const RATE: u32 = 44_100;
const CHANNELS: u32 = 2;

/// The master switch and level, kept as atomics so the paint loop and the event
/// handlers can read them without touching settings.
static ENABLED: AtomicBool = AtomicBool::new(true);
/// 0.7f32, the default level, until the settings say otherwise.
static VOLUME: AtomicU32 = AtomicU32::new(0x3F33_3333);
/// The launcher's own clock, so a cue knows when it fired.
static NOW: AtomicU32 = AtomicU32::new(0);
static SENDER: OnceLock<Mutex<Option<Sender<(Cue, f32)>>>> = OnceLock::new();

/// Applies the settings' sound switch and level to every cue.
pub fn set_level(enabled: bool, volume: f32) {
    ENABLED.store(enabled, Ordering::Relaxed);
    VOLUME.store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
}

/// The frame loop's clock, in seconds since the first frame.
pub fn set_now(t: f32) {
    NOW.store(t.max(0.).to_bits(), Ordering::Relaxed);
}

fn now() -> f32 {
    f32::from_bits(NOW.load(Ordering::Relaxed))
}

fn volume() -> f32 {
    f32::from_bits(VOLUME.load(Ordering::Relaxed))
}

/// Plays a cue. Returns immediately: the audio thread does the work, and if there is
/// no device it does nothing at all.
pub fn play(cue: Cue) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    // one line per cue, so a build log can show each one really fired
    tracing::info!("cue: {}", cue.name());
    let slot = SENDER.get_or_init(|| Mutex::new(start_audio()));
    if let Ok(guard) = slot.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send((cue, now()));
    }
}

/// Opens the audio thread once. A machine that cannot give us a thread just stays
/// quiet: the cues are dropped from then on.
fn start_audio() -> Option<Sender<(Cue, f32)>> {
    let (tx, rx) = channel::<(Cue, f32)>();
    match std::thread::Builder::new()
        .name("aclinte-sound".to_string())
        .spawn(move || audio_thread(rx))
    {
        Ok(_) => Some(tx),
        Err(err) => {
            tracing::warn!("no sound thread: {err}");
            None
        }
    }
}

struct Clip {
    samples: Vec<f32>,
    channels: rodio::ChannelCount,
    rate: rodio::SampleRate,
}

fn decode(cue: Cue) -> Option<Clip> {
    let bytes = AppAssets::get_bytes(cue.asset())?;
    let decoder = rodio::Decoder::new(Cursor::new(bytes.to_vec())).ok()?;
    let channels = decoder.channels();
    let rate = decoder.sample_rate();
    let samples: Vec<f32> = decoder.collect();
    if samples.is_empty() {
        return None;
    }
    Some(Clip {
        samples,
        channels,
        rate,
    })
}

fn decode_all() -> [Option<Clip>; 4] {
    let mut clips: [Option<Clip>; 4] = [None, None, None, None];
    for cue in CUES {
        clips[cue.index()] = decode(cue);
        if clips[cue.index()].is_none() {
            tracing::warn!("could not decode the {} cue", cue.name());
        }
    }
    clips
}

fn audio_thread(rx: Receiver<(Cue, f32)>) {
    // a capture asks for the sound as a file, because the machine it runs on has no
    // sound card to listen to
    if let Ok(path) = std::env::var("ACLINTE_SOUND_RAW") {
        record(rx, &path);
        return;
    }
    let sink: MixerDeviceSink = match DeviceSinkBuilder::open_default_sink() {
        Ok(sink) => sink,
        Err(err) => {
            // silence is the right answer on a machine with no sound card, and the
            // cues have to keep draining or the senders would pile up
            tracing::info!("no audio device, the launcher stays quiet: {err}");
            while rx.recv().is_ok() {}
            return;
        }
    };
    let mixer = sink.mixer();
    let clips = decode_all();
    loop {
        let Ok((cue, _)) = rx.recv() else {
            break;
        };
        let Some(clip) = &clips[cue.index()] else {
            continue;
        };
        let source = SamplesBuffer::new(clip.channels, clip.rate, clip.samples.clone());
        // the mixer's own player: the clip is already decoded, so it goes straight in
        // and the player mixes it with whatever else is sounding
        let player = Player::connect_new(mixer);
        player.set_volume(cue.gain() * volume());
        player.append(source);
        player.detach();
    }
}

/// Writes every cue into one raw PCM stream at the time it fired, silence in between,
/// so the take can carry the sound the launcher really makes.
fn record(rx: Receiver<(Cue, f32)>, path: &str) {
    let Ok(mut file) = std::fs::File::create(path) else {
        tracing::warn!("could not open {path} for the take's sound");
        while rx.recv().is_ok() {}
        return;
    };
    let clips = decode_all();
    let mut written: u64 = 0; // frames, per channel
    loop {
        let Ok((cue, at)) = rx.recv() else {
            break;
        };
        let Some(clip) = &clips[cue.index()] else {
            continue;
        };
        let start = (at.max(0.) as f64 * RATE as f64) as u64;
        if start > written {
            let gap = (start - written) * CHANNELS as u64;
            let silence = vec![0u8; (gap * 2) as usize];
            let _ = file.write_all(&silence);
            written = start;
        }
        let gain = cue.gain() * volume();
        let mut bytes = Vec::with_capacity(clip.samples.len() * 2);
        for sample in &clip.samples {
            let value = (sample * gain).clamp(-1., 1.);
            bytes.extend_from_slice(&((value * 32767.) as i16).to_le_bytes());
        }
        let _ = file.write_all(&bytes);
        written += clip.samples.len() as u64 / CHANNELS as u64;
    }
}
