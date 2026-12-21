use super::*;

/// What the worker asked of its backend, in order.
#[derive(Debug, PartialEq)]
enum Call {
    Warm,
    Idle,
    Play(Sound),
    Interrupted(Sound),
}

/// A backend that reports its calls and plays each sound until interrupted,
/// as long as `hold` stays set.
struct Fake {
    calls: mpsc::Sender<Call>,
    hold: Arc<AtomicBool>,
    idled: bool,
}

impl Backend for Fake {
    fn play(
        &mut self,
        sound: Sound,
        _: Option<&std::path::Path>,
        _: SoundConfig,
        cancel: &[&AtomicBool],
        _: &AtomicBool,
    ) -> crate::Result<()> {
        let _ = self.calls.send(Call::Play(sound));
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.hold.load(Ordering::Acquire) && Instant::now() < deadline {
            if cancel.iter().any(|flag| flag.load(Ordering::Acquire)) {
                let _ = self.calls.send(Call::Interrupted(sound));
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn warm(&mut self) {
        let _ = self.calls.send(Call::Warm);
    }

    fn idle(&mut self, _: Instant) {
        if !std::mem::replace(&mut self.idled, true) {
            let _ = self.calls.send(Call::Idle);
        }
    }
}

fn fake(hold: bool) -> (Service, mpsc::Receiver<Call>, Arc<AtomicBool>) {
    let (calls, receiver) = mpsc::channel();
    let hold = Arc::new(AtomicBool::new(hold));
    let service = Service::start_with(
        || Ok(Settings::default()),
        Fake {
            calls,
            hold: hold.clone(),
            idled: false,
        },
    );
    (service, receiver, hold)
}

fn next(calls: &mpsc::Receiver<Call>) -> Call {
    loop {
        match calls.recv_timeout(Duration::from_secs(3)).unwrap() {
            Call::Idle => continue,
            call => return call,
        }
    }
}

#[test]
fn hovering_previews_warms_the_output_once_per_interval() {
    let (service, calls, _) = fake(false);
    service.warm();
    service.warm();
    assert_eq!(next(&calls), Call::Warm);
    assert!(service.audition(Sound::Done, SoundTheme::Duck));
    // The second warm-up was deduplicated: the preview comes straight after.
    assert_eq!(next(&calls), Call::Play(Sound::Done));
}

#[test]
fn idle_worker_lets_the_backend_release_its_output() {
    let (_service, calls, _) = fake(false);
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(3)).unwrap(),
        Call::Idle
    );
}

#[test]
fn a_new_preview_cuts_the_playing_one_short() {
    let (service, calls, hold) = fake(true);
    assert!(service.audition(Sound::Done, SoundTheme::Orc));
    assert_eq!(next(&calls), Call::Play(Sound::Done));
    assert!(service.audition(Sound::Request, SoundTheme::Orc));
    assert_eq!(next(&calls), Call::Interrupted(Sound::Done));
    // The new sound itself is not interrupted by its own request.
    assert_eq!(next(&calls), Call::Play(Sound::Request));
    std::thread::sleep(Duration::from_millis(50));
    hold.store(false, Ordering::Release);
    // Nothing else plays or is interrupted.
    while let Ok(call) = calls.recv_timeout(Duration::from_millis(200)) {
        assert_eq!(call, Call::Idle);
    }
}

#[test]
fn the_newest_of_several_quick_previews_plays_in_full() {
    let (service, calls, hold) = fake(true);
    assert!(service.audition(Sound::Done, SoundTheme::Orc));
    assert_eq!(next(&calls), Call::Play(Sound::Done));
    // Two more clicks while the first sound plays: whichever older sound the
    // worker reaches is cut short or skipped, never the newest.
    assert!(service.audition(Sound::Done, SoundTheme::Duck));
    assert!(service.audition(Sound::Request, SoundTheme::Duck));
    let mut seen = Vec::new();
    while let Ok(call) = calls.recv_timeout(Duration::from_millis(300)) {
        if call != Call::Idle {
            seen.push(call);
        }
    }
    hold.store(false, Ordering::Release);
    assert_eq!(seen.last(), Some(&Call::Play(Sound::Request)), "{seen:?}");
    assert!(seen.len() <= 4, "{seen:?}");
}

#[test]
fn a_finished_preview_leaves_no_interrupt_for_the_next_sound() {
    let (service, calls, hold) = fake(true);
    assert!(service.audition(Sound::Done, SoundTheme::Orc));
    assert_eq!(next(&calls), Call::Play(Sound::Done));
    hold.store(false, Ordering::Release);
    std::thread::sleep(Duration::from_millis(100));
    hold.store(true, Ordering::Release);
    assert!(service.play(Sound::Request));
    assert_eq!(next(&calls), Call::Play(Sound::Request));
    // It holds until released rather than being cut short.
    while let Ok(call) = calls.recv_timeout(Duration::from_millis(200)) {
        assert_eq!(call, Call::Idle);
    }
    hold.store(false, Ordering::Release);
}
