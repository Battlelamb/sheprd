use crate::{
    Error, Result,
    config::{SoundConfig, SoundTheme},
};
use rodio::{
    Decoder, DeviceSinkBuilder, DeviceTrait, MixerDeviceSink, Player, Source,
    cpal::{DeviceId, traits::HostTrait},
};
use sheprd_client::protocol::SemanticNotificationSound as Sound;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    borrow::Cow,
    io::{Cursor, Read},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAX_DURATION: Duration = Duration::from_secs(15);
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
type SoundDecoder = Decoder<Cursor<Cow<'static, [u8]>>>;

pub(super) fn muted() -> bool {
    std::env::var_os("HERDR_DISABLE_SOUND").is_some() || std::env::var_os("NEXTEST").is_some()
}

/// How long the audio output stays open after its last sound. Opening the
/// device takes about half a second, so a preview clicked right after another,
/// or after [`Speaker::warm`], starts at once.
const IDLE: Duration = Duration::from_secs(60);

/// Rodio implementation of `Service::start`'s worker-only, serial backend
/// contract. `play` blocks until completion or error, checking endpoint
/// `cancel` and service `stop`. The output stays open between sounds for
/// [`IDLE`], and is reopened when the default device changes or fails.
/// Typed errors retain their sources, and the service continues without replay.
#[derive(Default)]
pub(super) struct Speaker {
    output: Option<Output>,
}

struct Output {
    sink: MixerDeviceSink,
    errors: mpsc::Receiver<rodio::cpal::StreamError>,
    device: Option<DeviceId>,
    used: Instant,
}

impl Speaker {
    /// Opens the default output ahead of a sound, so it starts without delay.
    pub(super) fn warm(&mut self) {
        if muted() {
            return;
        }
        if let Err(error) = self.output() {
            tracing::debug!(%error, "Could not open audio output ahead of a sound");
        }
    }

    /// Closes the output once no sound used it for [`IDLE`].
    pub(super) fn idle(&mut self, now: Instant) {
        if self
            .output
            .as_ref()
            .is_some_and(|output| now.saturating_duration_since(output.used) >= IDLE)
        {
            self.output = None;
        }
    }

    pub(super) fn play(
        &mut self,
        sound: Sound,
        custom: Option<&Path>,
        config: SoundConfig,
        cancel: &[&AtomicBool],
        stop: &AtomicBool,
    ) -> Result<()> {
        if muted() || config.volume == 0 {
            return Ok(());
        }
        let deadline = Instant::now() + MAX_DURATION;
        check(deadline, cancel, stop, Instant::now())?;
        let source = decode(sound, custom, config.theme)?;
        check(deadline, cancel, stop, Instant::now())?;
        let output = self.output()?;
        let player = Player::connect_new(output.sink.mixer());
        player.set_volume(gain(config.volume));
        player.append(source.take_duration(MAX_DURATION));
        let result = wait(
            &player,
            &output.errors,
            deadline,
            cancel,
            stop,
            Instant::now,
            || {
                std::thread::sleep(Duration::from_millis(25));
            },
        );
        output.used = Instant::now();
        if matches!(result, Err(Error::Sound(crate::sound::Error::Stream(_)))) {
            self.output = None;
        }
        result
    }

    /// The open output for the current default device, opened again when the
    /// default changed (unplug, sleep, a new headset) or the stream failed.
    fn output(&mut self) -> Result<&mut Output> {
        let device = rodio::cpal::default_host()
            .default_output_device()
            .ok_or(rodio::DeviceSinkError::NoDevice)?;
        let id = device.id().ok();
        if self.output.as_ref().is_some_and(|output| {
            output.device.is_none()
                || output.device != id
                || matches!(
                    output.errors.try_recv(),
                    Ok(_) | Err(mpsc::TryRecvError::Disconnected)
                )
        }) {
            self.output = None;
        }
        let output = match self.output.take() {
            Some(output) => output,
            None => {
                let (errors, receiver) = mpsc::sync_channel(1);
                let mut sink = DeviceSinkBuilder::from_device(device)?
                    .with_error_callback(move |error| {
                        let _ = errors.try_send(error);
                    })
                    .open_sink_or_fallback()?;
                sink.log_on_drop(false);
                Output {
                    sink,
                    errors: receiver,
                    device: id,
                    used: Instant::now(),
                }
            }
        };
        let output = self.output.insert(output);
        // A warm-up or a sound restarts the idle time, so the output never
        // closes between the pointer arriving and the click.
        output.used = Instant::now();
        Ok(output)
    }
}

/// The amplitude factor for a volume percent. Loudness follows amplitude
/// roughly as its square, so a linear factor would leave the lower half of
/// the range barely quieter than full: 50% plays at a quarter, about -12 dB.
fn gain(percent: u8) -> f32 {
    let level = f32::from(percent.min(SoundConfig::MAX_VOLUME)) / 100.;
    level * level
}

fn decode(sound: Sound, custom: Option<&Path>, theme: SoundTheme) -> Result<SoundDecoder> {
    if let Some(path) = custom {
        match decode_file(path) {
            Ok(source) => return Ok(source),
            Err(error) => tracing::debug!(%error, "Custom sound failed; using built-in sound"),
        }
    }
    macro_rules! pair {
        ($prefix:literal) => {
            match sound {
                Sound::Done => {
                    include_bytes!(concat!("../../../../assets/sounds/", $prefix, "done.mp3"))
                }
                Sound::Request => include_bytes!(concat!(
                    "../../../../assets/sounds/",
                    $prefix,
                    "request.mp3"
                )),
            }
        };
    }
    let bytes: &'static [u8] = match theme {
        SoundTheme::Classic => pair!(""),
        SoundTheme::Orc => pair!("orc-"),
        SoundTheme::Duck => pair!("duck-"),
        SoundTheme::Arcade => pair!("arcade-"),
    };
    Ok(Decoder::try_from(Cursor::new(Cow::Borrowed(bytes)))?)
}

fn decode_file(path: &Path) -> Result<SoundDecoder> {
    let read = || -> Result<Vec<u8>> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        // Do not let a configured FIFO block the sole sound worker on open.
        #[cfg(unix)]
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            return Err(Error::Sound(crate::sound::Error::FileSize));
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(Error::Sound(crate::sound::Error::FileSize));
        }
        Ok(bytes)
    };
    let bytes = read().map_err(|error| match error {
        Error::Io(source) => Error::Sound(crate::sound::Error::File {
            path: path.into(),
            source,
        }),
        error => error,
    })?;
    Ok(Decoder::try_from(Cursor::new(Cow::Owned(bytes)))?)
}

fn check(deadline: Instant, cancel: &[&AtomicBool], stop: &AtomicBool, now: Instant) -> Result<()> {
    if cancel.iter().any(|flag| flag.load(Ordering::Acquire)) || stop.load(Ordering::Acquire) {
        return Err(Error::Sound(crate::sound::Error::Cancelled));
    }
    if now >= deadline {
        return Err(Error::Sound(crate::sound::Error::Timeout));
    }
    Ok(())
}

fn wait(
    player: &Player,
    errors: &mpsc::Receiver<rodio::cpal::StreamError>,
    deadline: Instant,
    cancel: &[&AtomicBool],
    stop: &AtomicBool,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(),
) -> Result<()> {
    let result = loop {
        if let Err(error) = check(deadline, cancel, stop, now()) {
            break Err(error);
        }
        if let Ok(error) = errors.try_recv() {
            break Err(Error::Sound(crate::sound::Error::Stream(error)));
        }
        if player.empty() {
            break Ok(());
        }
        sleep();
    };
    // Stop also on errors, so the next sound does not mix with this one.
    player.stop();
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
