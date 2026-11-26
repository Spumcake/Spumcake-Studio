//! An Audio cell's player: a chain's sound step plays its sound, as the
//! reuse map has it, through `media`'s Player, the cell declaring its
//! transport with the workspace's clock and its waveform as a row, which
//! the host draws inside the card. Only one cell plays at a time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use protocol::{Action, Thumbnail, Transport, TransportClock, TransportRow};

/// The rate sounds are decoded and played at, and the frames a step moves.
const RATE: u32 = 48_000;
const FPS: (u32, u32) = (24, 1);
/// The waveform row's size, drawn as wide as a card's scrubber runs.
const WAVE: (u32, u32) = (800, 36);

/// One cell's sound, decoded, with its waveform and where it stands.
struct Heard {
    file: String,
    sound: Arc<media::Sound>,
    length: f64,
    wave: Option<Thumbnail>,
    time: f64,
}

#[derive(Default)]
pub struct Audio {
    player: Option<media::Player>,
    heard: HashMap<String, Heard>,
    /// The cell playing now.
    playing: Option<String>,
    revision: u64,
}

impl Audio {
    /// The Player, opened on first use: silent under test, so a test never
    /// plays sound on the computer.
    fn player(&mut self) -> &mut media::Player {
        self.player.get_or_insert_with(|| if cfg!(test) { media::Player::silent(RATE, FPS) } else { media::Player::open(RATE, FPS) })
    }

    /// Reads `file`, in `project`, as the sound of `cell`, once, and draws its
    /// waveform into `cache`. A file that cannot be read leaves the cell
    /// with no player.
    pub fn load(&mut self, project: &Path, cache: &Path, cell: &str, file: &str) {
        if self.heard.get(cell).is_some_and(|heard| heard.file == file) {
            return;
        }
        let Ok(sound) = media::Sound::open(&project.join(file), RATE) else {
            self.heard.remove(cell);
            return;
        };
        let length = sound.samples.len() as f64 / media::Sound::CHANNELS as f64 / f64::from(RATE);
        let peaks = media::waveform::peaks(&sound, WAVE.0 as usize);
        let image = media::waveform::draw(&peaks, WAVE.0, WAVE.1);
        self.revision += 1;
        let name = format!("wave-{}.rgba", self.revision);
        let wave = std::fs::create_dir_all(cache)
            .ok()
            .and_then(|()| media::write_frame(cache, &name, &image, WAVE).ok())
            .map(|path: PathBuf| Thumbnail { path: path.display().to_string(), width: WAVE.0, height: WAVE.1, revision: self.revision });
        self.heard.insert(cell.to_string(), Heard { file: file.to_string(), sound: Arc::new(sound), length, wave, time: 0.0 });
    }

    /// The cell's transport, when it has a sound.
    pub fn transport(&self, cell: &str) -> Option<Transport> {
        let heard = self.heard.get(cell)?;
        let at = serde_json::json!({ "cell": cell });
        Some(Transport {
            length: heard.length,
            fps: f64::from(FPS.0),
            time: heard.time,
            playing: self.playing.as_deref() == Some(cell),
            clock: TransportClock::Workspace,
            cues: Vec::new(),
            rows: heard.wave.clone().map(|image| TransportRow { label: String::from("Sound"), image }).into_iter().collect(),
            play: Action::with_arg("cell_play", at.clone()),
            step: Action::with_arg("cell_step", at),
        })
    }

    /// Plays `cell` from where it stands, or pauses it. Another cell playing
    /// stops first.
    pub fn play(&mut self, cell: &str, play: bool) {
        if !play {
            self.pause();
            return;
        }
        self.pause();
        let Some(heard) = self.heard.get(cell) else { return };
        let frames = (heard.length * f64::from(FPS.0)).ceil() as u32;
        let track = media::Track { pcm: heard.sound.clone(), at: 0, from: 0, length: frames, volume: 1.0 };
        let start = if heard.time >= heard.length { 0 } else { (heard.time * f64::from(FPS.0)) as u32 };
        let player = self.player();
        player.set_tracks(vec![track]);
        player.play_from(start);
        self.playing = Some(cell.to_string());
    }

    /// Pauses what plays, where it is heard.
    pub fn pause(&mut self) {
        let Some(cell) = self.playing.take() else { return };
        let time = self.player.as_ref().and_then(media::Player::clock);
        if let Some(player) = &self.player {
            player.pause();
        }
        if let (Some(time), Some(heard)) = (time, self.heard.get_mut(&cell)) {
            heard.time = time.min(heard.length);
        }
    }

    /// Moves `cell` to `time`, in seconds, or by `frames`.
    pub fn seek(&mut self, cell: &str, time: f64) {
        let playing = self.playing.as_deref() == Some(cell);
        if playing {
            self.pause();
        }
        if let Some(heard) = self.heard.get_mut(cell) {
            heard.time = time.clamp(0.0, heard.length);
        }
        if playing {
            self.play(cell, true);
        }
    }

    pub fn step(&mut self, cell: &str, frames: f64) {
        let Some(time) = self.heard.get(cell).map(|heard| heard.time) else { return };
        self.seek(cell, time + frames / f64::from(FPS.0));
    }

    /// The clock moved on while playing: the cell playing, its time read
    /// from the Player, stopped at its end. None when nothing plays.
    pub fn tick(&mut self) -> Option<String> {
        let cell = self.playing.clone()?;
        let time = self.player.as_ref().and_then(media::Player::clock)?;
        let heard = self.heard.get_mut(&cell)?;
        heard.time = time.min(heard.length);
        if time >= heard.length {
            self.pause();
            if let Some(heard) = self.heard.get_mut(&cell) {
                heard.time = heard.length;
            }
        }
        Some(cell)
    }
}
