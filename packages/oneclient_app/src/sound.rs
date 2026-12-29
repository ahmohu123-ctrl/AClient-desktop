//! The launcher's own sound: four short cues, decoded once and mixed on a thread of
//! their own, so a cue never touches a frame.
//!
//! A machine with no audio device is not an error here. The thread finds no device,
//! says so once, drops the cues and the launcher carries on in silence.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};

use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Source};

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

/// The master switch and level, kept as atomics so the paint loop and the event
/// handlers can read them without touching settings.
static ENABLED: AtomicBool = AtomicBool::new(true);
/// 0.7f32, the default level, until the settings say otherwise.
static VOLUME: AtomicU32 = AtomicU32::new(0x3F33_3333);
static SENDER: OnceLock<Mutex<Option<Sender<Cue>>>> = OnceLock::new();

/// Applies the settings' sound switch and level to every cue.
pub fn set_level(enabled: bool, volume: f32) {
    ENABLED.store(enabled, Ordering::Relaxed);
    VOLUME.store(volume.clamp(0., 1.).to_bits(), Ordering::Relaxed);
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
        let _ = tx.send(cue);
    }
}

/// Opens the audio thread once. A machine that cannot give us a thread just stays
/// quiet: the cues are dropped from then on.
fn start_audio() -> Option<Sender<Cue>> {
    let (tx, rx) = channel::<Cue>();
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

fn audio_thread(rx: Receiver<Cue>) {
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
    let mut clips: [Option<Clip>; 4] = [None, None, None, None];
    for cue in CUES {
        clips[cue.index()] = decode(cue);
        if clips[cue.index()].is_none() {
            tracing::warn!("could not decode the {} cue", cue.name());
        }
    }
    loop {
        let Ok(cue) = rx.recv() else {
            break;
        };
        let Some(clip) = &clips[cue.index()] else {
            continue;
        };
        let source = SamplesBuffer::new(clip.channels, clip.rate, clip.samples.clone());
        match rodio::play(mixer, source) {
            Ok(player) => {
                player.set_volume(cue.gain() * volume());
                player.detach();
            }
            Err(err) => tracing::debug!("cue {} did not play: {err}", cue.name()),
        }
    }
}
