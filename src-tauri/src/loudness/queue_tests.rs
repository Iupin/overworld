//! The queue with fake jobs.

use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

use super::super::job::Deferral;
use super::*;
use crate::types::Clip;

type Behaviour = dyn Fn(&Request, Option<Kept>, &AtomicBool, u32) -> Outcome + Send + Sync;

struct FakeRunner {
    behaviour: Box<Behaviour>,
    calls: AtomicU32,
    events: Mutex<Vec<ClipLoudnessEvent>>,
    /// (clip, started, ended) of every run.
    runs: Mutex<Vec<(i64, Instant, Instant)>>,
    /// How long handing over a `queued` event takes (a slow event delivery).
    queued_delay: Duration,
}

impl Runner for FakeRunner {
    fn run(&self, req: &Request, kept: Option<Kept>, cancel: &AtomicBool) -> Outcome {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let started = Instant::now();
        let outcome = (self.behaviour)(req, kept, cancel, n);
        self.runs.lock().unwrap().push((req.clip_id, started, Instant::now()));
        outcome
    }
    fn event(&self, event: ClipLoudnessEvent) {
        if event.phase == LoudnessPhase::Queued {
            std::thread::sleep(self.queued_delay);
        }
        self.events.lock().unwrap().push(event);
    }
}

fn runner(behaviour: impl Fn(&Request, Option<Kept>, &AtomicBool, u32) -> Outcome + Send + Sync + 'static) -> Arc<FakeRunner> {
    Arc::new(FakeRunner {
        behaviour: Box::new(behaviour),
        calls: AtomicU32::new(0),
        events: Mutex::new(Vec::new()),
        runs: Mutex::new(Vec::new()),
        queued_delay: Duration::ZERO,
    })
}

fn done() -> Outcome {
    Outcome::Done(Clip {
        id: 0,
        path: Default::default(),
        game_id: String::new(),
        game_name: String::new(),
        name: String::new(),
        created_at: 0,
        duration_ms: 0,
        size_bytes: 0,
        thumbnail_path: None,
        tags: vec![],
        tracks: vec![],
        origin: None,
        loudness: None,
        favourite: false,
    })
}

/// Sleeps `d` in small steps, returning early (cancelled) when `cancel` is raised.
fn work_for(d: Duration, cancel: &AtomicBool) -> Outcome {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if cancel.load(Ordering::SeqCst) {
            return Outcome::Cancelled;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    done()
}

fn req(clip_id: i64) -> Request {
    Request { clip_id, asked: false, released: false }
}

fn wait_for(limit: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    ok()
}

fn phases(r: &FakeRunner, clip_id: i64) -> Vec<LoudnessPhase> {
    r.events.lock().unwrap().iter().filter(|e| e.clip_id == clip_id).map(|e| e.phase).collect()
}

fn finished(r: &FakeRunner, clip_id: i64) -> bool {
    phases(r, clip_id).iter().any(|p| matches!(p, LoudnessPhase::Done | LoudnessPhase::Failed | LoudnessPhase::Dropped))
}

const LONG: Duration = Duration::from_secs(10);

#[test]
fn jobs_run_one_at_a_time_in_the_order_they_came() {
    let r = runner(|_, _, cancel, _| work_for(Duration::from_millis(60), cancel));
    let q = Queue::start(r.clone());
    for id in [1, 2, 3] {
        q.enqueue(req(id));
    }
    assert!(wait_for(LONG, || finished(&r, 3)));
    let runs = r.runs.lock().unwrap().clone();
    assert_eq!(runs.iter().map(|r| r.0).collect::<Vec<_>>(), [1, 2, 3]);
    for pair in runs.windows(2) {
        assert!(pair[1].1 >= pair[0].2, "two jobs overlapped");
    }
    assert_eq!(phases(&r, 2), [LoudnessPhase::Queued, LoudnessPhase::Running, LoudnessPhase::Done]);
    assert!(q.pending().is_empty());
    q.shutdown();
}

#[test]
fn a_clip_asked_for_twice_runs_once_and_counts_as_asked() {
    let r = runner(|_, _, cancel, n| work_for(Duration::from_millis(if n == 0 { 200 } else { 1 }), cancel));
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    q.enqueue(req(2));
    q.enqueue(Request { clip_id: 2, asked: true, released: false });
    assert_eq!(q.pending(), [1, 2]);
    assert!(wait_for(LONG, || finished(&r, 2)));
    assert_eq!(r.calls.load(Ordering::SeqCst), 2);
    let last = r.events.lock().unwrap().iter().rev().find(|e| e.clip_id == 2).cloned().unwrap();
    assert_eq!((last.phase, last.asked), (LoudnessPhase::Done, true));
    q.shutdown();
}

fn in_use() -> Outcome {
    Outcome::Deferred(Deferral::new(WaitKind::InUse, "the clip is open in another program"))
}

const QUICK: [Duration; MAX_ATTEMPTS as usize - 1] = [Duration::from_millis(10); MAX_ATTEMPTS as usize - 1];

fn messages(r: &FakeRunner, clip_id: i64) -> Vec<(LoudnessPhase, Option<String>)> {
    r.events.lock().unwrap().iter().filter(|e| e.clip_id == clip_id).map(|e| (e.phase, e.message.clone())).collect()
}

#[test]
fn a_deferred_job_is_retried_and_its_wait_says_why() {
    let r = runner(|_, _, _, n| if n == 0 { in_use() } else { done() });
    let q = Queue::start_with_pauses(r.clone(), QUICK);
    q.enqueue(req(5));
    assert!(wait_for(LONG, || finished(&r, 5)));
    assert_eq!(
        messages(&r, 5),
        [
            (LoudnessPhase::Queued, None),
            (LoudnessPhase::Running, None),
            (LoudnessPhase::Queued, Some(super::super::job::IN_USE_MESSAGE.to_string())),
            (LoudnessPhase::Running, None),
            (LoudnessPhase::Done, None),
        ]
    );
    q.shutdown();
}

#[test]
fn a_job_that_keeps_waiting_is_dropped_after_six_tries_in_about_an_hour() {
    assert_eq!(MAX_ATTEMPTS, 6);
    let total: Duration = RETRY_PAUSES.iter().sum();
    assert!(total >= Duration::from_secs(55 * 60) && total <= Duration::from_secs(65 * 60), "{total:?}");
    assert!(RETRY_PAUSES.windows(2).all(|w| w[0] < w[1]), "the pauses grow");
    let r = runner(|_, _, _, _| in_use());
    let q = Queue::start_with_pauses(r.clone(), QUICK);
    q.enqueue(Request { clip_id: 8, asked: true, released: false });
    assert!(wait_for(LONG, || finished(&r, 8)));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.calls.load(Ordering::SeqCst), 6, "tried more or less than six times");
    let last = r.events.lock().unwrap().last().cloned().unwrap();
    assert_eq!((last.phase, last.message.as_deref()), (LoudnessPhase::Dropped, Some(super::super::job::IN_USE_MESSAGE)));
    assert!(q.pending().is_empty());
    q.shutdown();
}

#[test]
fn a_nudge_does_not_hurry_a_counted_wait() {
    let r = runner(|_, _, _, n| if n == 0 { in_use() } else { done() });
    let q = Queue::start_with_pauses(r.clone(), [Duration::from_secs(60); MAX_ATTEMPTS as usize - 1]);
    q.enqueue(req(5));
    assert!(wait_for(LONG, || phases(&r, 5).len() >= 3));
    q.nudge();
    q.set_open(Some(99));
    q.set_open(None);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.calls.load(Ordering::SeqCst), 1, "a nudge retried a job waiting for another program");
    // Asking for it again does.
    q.enqueue(Request { clip_id: 5, asked: true, released: false });
    assert!(wait_for(LONG, || finished(&r, 5)));
    q.shutdown();
}

#[test]
fn waiting_for_the_app_is_not_counted_and_ends_with_a_nudge() {
    let busy = || Outcome::Deferred(Deferral::new(WaitKind::Busy, "the clip is being exported"));
    let r = runner(move |_, _, _, n| if n < 9 { busy() } else { done() });
    let q = Queue::start_with_pauses(r.clone(), QUICK);
    q.enqueue(req(2));
    assert!(wait_for(LONG, || {
        q.nudge();
        finished(&r, 2)
    }));
    assert_eq!(phases(&r, 2).last(), Some(&LoudnessPhase::Done));
    assert_eq!(r.calls.load(Ordering::SeqCst), 10);
    q.shutdown();
}

#[test]
fn waits_for_the_app_slow_down() {
    assert_eq!(retry_after(1), Duration::from_secs(2));
    assert_eq!(retry_after(2), Duration::from_secs(4));
    assert_eq!(retry_after(5), Duration::from_secs(32));
    assert_eq!(retry_after(9), Duration::from_secs(300));
    assert_eq!(retry_after(u32::MAX), Duration::from_secs(300));
}

#[test]
fn a_kept_result_goes_to_the_next_try_and_is_removed_when_the_job_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".overworld-loudness-1-0.tmp.mp4");
    let handed_back = Arc::new(AtomicU32::new(0));
    let seen = handed_back.clone();
    let path = file.clone();
    let r = runner(move |_, kept, _, _| {
        let kept = match kept {
            Some(k) => {
                assert_eq!(k.path(), path);
                seen.fetch_add(1, Ordering::SeqCst);
                k
            }
            None => {
                std::fs::write(&path, b"verified").unwrap();
                Kept::for_tests(path.clone())
            }
        };
        Outcome::Deferred(Deferral { kept: Some(kept), ..Deferral::new(WaitKind::InUse, "open elsewhere") })
    });
    let q = Queue::start_with_pauses(r.clone(), QUICK);
    q.enqueue(req(3));
    assert!(wait_for(LONG, || finished(&r, 3)));
    assert_eq!(handed_back.load(Ordering::SeqCst), 5, "every retry gets the kept result");
    assert!(!file.exists(), "the kept result of a dropped job is left behind");
    // Shutting down removes a kept result too.
    let q2 = Queue::start_with_pauses(r.clone(), [Duration::from_secs(60); MAX_ATTEMPTS as usize - 1]);
    let before = r.calls.load(Ordering::SeqCst);
    q2.enqueue(req(4));
    assert!(wait_for(LONG, || r.calls.load(Ordering::SeqCst) > before && phases(&r, 4).len() >= 3));
    assert!(file.exists());
    q2.shutdown();
    assert!(!file.exists(), "a shutdown leaves the kept result behind");
    q.shutdown();
}

#[test]
fn a_deferral_takes_back_the_players_release_and_waits_for_it_to_close() {
    let r = runner(|_, _, _, n| if n == 0 { in_use() } else { done() });
    let q = Queue::start_with_pauses(r.clone(), QUICK);
    q.set_open(Some(3));
    q.enqueue(Request { clip_id: 3, asked: true, released: true });
    assert!(wait_for(LONG, || phases(&r, 3).len() >= 3));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.calls.load(Ordering::SeqCst), 1, "retried while the player has the file again");
    q.set_open(None);
    assert!(wait_for(LONG, || finished(&r, 3)));
    q.shutdown();
}

#[test]
fn a_skipped_job_is_dropped() {
    let r = runner(|_, _, _, _| Outcome::Skipped);
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    assert!(wait_for(LONG, || finished(&r, 1)));
    assert_eq!(phases(&r, 1).last(), Some(&LoudnessPhase::Dropped));
    q.shutdown();
}

#[test]
fn a_failure_is_reported_with_its_message() {
    let r = runner(|_, _, _, _| Outcome::Failed(crate::error::AppError::Ffmpeg("[normalise-check] no".into())));
    let q = Queue::start(r.clone());
    q.enqueue(Request { clip_id: 4, asked: true, released: false });
    assert!(wait_for(LONG, || finished(&r, 4)));
    let last = r.events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.phase, LoudnessPhase::Failed);
    assert!(last.asked);
    assert_eq!(last.message.as_deref(), Some("[normalise-check] no"));
    q.shutdown();
}

#[test]
fn holding_a_clip_stops_its_job_and_it_runs_again_once_released() {
    let r = runner(|_, _, cancel, n| work_for(Duration::from_millis(if n == 0 { 5_000 } else { 1 }), cancel));
    let q = Queue::start(r.clone());
    q.enqueue(req(7));
    assert!(wait_for(LONG, || q.is_running()));
    assert_eq!(q.running_clip(), Some(7));
    let begun = Instant::now();
    let hold = q.hold_clip(7);
    assert!(begun.elapsed() < Duration::from_secs(1), "the hold waited for the whole job");
    assert!(!q.is_running());
    assert_eq!(q.running_clip(), None);
    // Held: it does not start again.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.calls.load(Ordering::SeqCst), 1);
    assert_eq!(q.pending(), [7]);
    drop(hold);
    assert!(wait_for(LONG, || finished(&r, 7)));
    assert_eq!(r.calls.load(Ordering::SeqCst), 2);
    q.shutdown();
}

#[test]
fn a_hold_on_another_clip_lets_the_running_job_finish() {
    let r = runner(|_, _, cancel, _| work_for(Duration::from_millis(150), cancel));
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    q.enqueue(req(2));
    assert!(wait_for(LONG, || q.is_running()));
    let hold = q.hold_clip(2);
    assert!(wait_for(LONG, || finished(&r, 1)));
    assert_eq!(phases(&r, 1).last(), Some(&LoudnessPhase::Done));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!finished(&r, 2), "a held clip started");
    drop(hold);
    assert!(wait_for(LONG, || finished(&r, 2)));
    q.shutdown();
}

#[test]
fn a_folder_move_pauses_everything() {
    let r = runner(|_, _, cancel, n| work_for(Duration::from_millis(if n == 0 { 5_000 } else { 1 }), cancel));
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    assert!(wait_for(LONG, || q.is_running()));
    let pause = q.pause();
    assert!(!q.is_running());
    q.enqueue(req(2));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.calls.load(Ordering::SeqCst), 1, "a job ran during the move");
    drop(pause);
    assert!(wait_for(LONG, || finished(&r, 1) && finished(&r, 2)));
    q.shutdown();
}

#[test]
fn the_clip_open_in_the_player_waits_unless_the_player_let_go() {
    let r = runner(|_, _, _, _| done());
    let q = Queue::start(r.clone());
    q.set_open(Some(3));
    q.enqueue(req(3));
    q.enqueue(req(4));
    assert!(wait_for(LONG, || finished(&r, 4)));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!finished(&r, 3), "the open clip was normalised");
    // The player lets go of the file for the "Normalise" action.
    q.enqueue(Request { clip_id: 3, asked: true, released: true });
    assert!(wait_for(LONG, || finished(&r, 3)));
    // Another open clip waits until the player closes.
    q.set_open(Some(6));
    q.enqueue(req(6));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!finished(&r, 6));
    q.set_open(None);
    assert!(wait_for(LONG, || finished(&r, 6)));
    q.shutdown();
}

#[test]
fn shutting_down_abandons_the_running_job_at_once() {
    let r = runner(|_, _, cancel, _| work_for(Duration::from_secs(30), cancel));
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    q.enqueue(req(2));
    assert!(wait_for(LONG, || q.is_running()));
    let begun = Instant::now();
    q.shutdown();
    assert!(begun.elapsed() < Duration::from_secs(1), "{:?}", begun.elapsed());
    assert!(!q.is_running());
    assert!(wait_for(LONG, || phases(&r, 1).last() == Some(&LoudnessPhase::Dropped)), "{:?}", phases(&r, 1));
    q.enqueue(req(3));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(r.calls.load(Ordering::SeqCst), 1, "nothing starts after a shutdown");
}

#[test]
fn a_crashing_job_fails_and_the_queue_goes_on() {
    let r = runner(|req, _, _, _| if req.clip_id == 1 { panic!("boom") } else { done() });
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    q.enqueue(req(2));
    assert!(wait_for(LONG, || finished(&r, 2)));
    assert_eq!(phases(&r, 1).last(), Some(&LoudnessPhase::Failed));
    q.shutdown();
}

/// The save path while a slow job runs: adding the saved clip to the library and queueing it
/// take as long as with no job at all. The job is the real one (`job::run`) with an FFmpeg
/// that takes 1.5 s per run, so a lock it held while FFmpeg runs would show here.
#[test]
fn a_save_during_a_running_job_is_as_fast_as_without_one() {
    use crate::library::db::tests::new_clip;
    use crate::library::Library;

    let dir = tempfile::tempdir().unwrap();
    let library = Arc::new(Library::open_in_memory().unwrap());
    let mut first = new_clip(dir.path(), "first", 1);
    first.tracks = vec![crate::types::ClipTrack { index: 1, label: "Game".into(), in_mix: true }];
    let first = library.add_clip(first).unwrap();

    let host_library = library.clone();
    let r = runner(move |req, kept, cancel, _| super::super::job::run(&slow::Host { library: &host_library }, req, kept, cancel));
    let save = |q: &Queue, stem: &str| {
        let begun = Instant::now();
        let clip = library.add_clip(new_clip(dir.path(), stem, 2)).unwrap();
        q.enqueue(req(clip.id));
        begun.elapsed()
    };

    // Without a job: a queue whose jobs finish at once (the first save warms up the database).
    let idle = Queue::start(runner(|_, _, _, _| done()));
    let _ = save(&idle, "warm-up");
    let quiet: Vec<Duration> = (0..5).map(|i| save(&idle, &format!("quiet {i}"))).collect();
    idle.shutdown();

    let q = Queue::start(r.clone());
    q.enqueue(req(first.id));
    assert!(wait_for(LONG, || q.is_running()));
    let busy: Vec<Duration> = (0..5).map(|i| save(&q, &format!("busy {i}"))).collect();
    assert!(q.is_running(), "the slow job should still be running");
    // A lock held across the job's FFmpeg run would make a save wait up to 1.5 s. The bounds
    // leave room for a loaded test machine (the full suite runs in parallel).
    let median = |d: &[Duration]| {
        let mut d = d.to_vec();
        d.sort();
        d[d.len() / 2]
    };
    let (quiet_median, busy_median) = (median(&quiet), median(&busy));
    let worst_busy = *busy.iter().max().unwrap();
    println!("save + enqueue: median {quiet_median:?} idle, {busy_median:?} during a job (worst {worst_busy:?})");
    assert!(
        busy_median < quiet_median + Duration::from_millis(100) && worst_busy < Duration::from_millis(500),
        "saves took {busy:?} while a job ran, {quiet:?} without"
    );
    q.shutdown();
}

/// A job host whose FFmpeg takes 1.5 s per run.
mod slow {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::Duration;

    use super::super::super::job::{self, JobTools};
    use super::super::super::Tools;
    use crate::editor::probe::{Fps, Probed};
    use crate::error::Result;
    use crate::library::Library;
    use crate::recorder::child::RunOutput;
    use crate::types::Clip;

    pub struct Host<'a> {
        pub library: &'a Library,
    }

    struct Slow;

    impl Tools for Slow {
        fn probe(&self, _file: &Path) -> Result<Probed> {
            Ok(Probed { duration_s: 30.0, video: Some((1280, 720, Fps { num: 30, den: 1 })), audio_titles: vec!["Mix".into(), "Game".into()] })
        }
        fn run(&self, _args: &[String], cancel: &AtomicBool) -> Result<RunOutput> {
            if let job::Outcome::Cancelled = super::work_for(Duration::from_millis(1500), cancel) {
                return Err(crate::error::AppError::InvalidInput(super::super::super::CANCELLED_MESSAGE.into()));
            }
            use std::os::windows::process::ExitStatusExt;
            Ok(RunOutput { status: std::process::ExitStatus::from_raw(0), stderr: "Summary:\n I: -23.1 LUFS\n Peak: -9.0 dBFS\n".into() })
        }
    }

    impl JobTools for Slow {
        fn replaceable(&self, _clip: &Path) -> std::io::Result<()> {
            Ok(())
        }
        fn flush(&self, _temp: &Path) -> std::io::Result<()> {
            Ok(())
        }
        fn replace(&self, _temp: &Path, _clip: &Path) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn gate() -> &'static Mutex<()> {
        static GATE: OnceLock<Mutex<()>> = OnceLock::new();
        GATE.get_or_init(|| Mutex::new(()))
    }

    impl job::Host for Host<'_> {
        fn library(&self) -> &Library {
            self.library
        }
        fn busy(&self, _clip: &Clip, _released: bool) -> Option<String> {
            None
        }
        fn setting_on(&self) -> bool {
            true
        }
        fn free_space(&self, _dir: &Path) -> Option<u64> {
            None
        }
        fn tools(&self) -> Result<Box<dyn JobTools + '_>> {
            Ok(Box::new(Slow))
        }
        fn gate(&self) -> Option<MutexGuard<'_, ()>> {
            gate().lock().ok()
        }
    }
}

#[test]
fn a_clips_events_arrive_in_order_even_when_handing_one_over_is_slow() {
    // The live check saw `running` before `queued` once: the enqueuing thread handed its
    // event over after the worker had already started the job.
    let r = Arc::new(FakeRunner { queued_delay: Duration::from_millis(30), ..Arc::into_inner(runner(|_, _, _, _| done())).unwrap() });
    let q = Queue::start(r.clone());
    for id in 1..=8 {
        q.enqueue(req(id));
    }
    assert!(wait_for(LONG, || (1..=8).all(|id| finished(&r, id))));
    for id in 1..=8 {
        assert_eq!(phases(&r, id), [LoudnessPhase::Queued, LoudnessPhase::Running, LoudnessPhase::Done], "clip {id}");
    }
    q.shutdown();
}

#[test]
fn the_player_taking_its_file_back_ends_the_release() {
    // N3: the Player let go of clip 3 for "Normalise", then (its wait timed out) took the file
    // back: the job waits again until the player closes.
    let gate = Arc::new(AtomicBool::new(false));
    let open = gate.clone();
    let r = runner(move |req, _, cancel, _| {
        if req.clip_id == 1 {
            while !open.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        done()
    });
    let q = Queue::start(r.clone());
    q.enqueue(req(1));
    assert!(wait_for(LONG, || q.is_running()));
    q.set_open(Some(3));
    q.enqueue(Request { clip_id: 3, asked: true, released: true });
    assert!(q.is_released(3));
    q.set_open(Some(3)); // the player has the file again
    assert!(!q.is_released(3));
    gate.store(true, Ordering::SeqCst);
    assert!(wait_for(LONG, || finished(&r, 1)));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!finished(&r, 3), "normalised while the player had the file");
    q.set_open(None);
    assert!(wait_for(LONG, || finished(&r, 3)));
    q.shutdown();
}

#[test]
fn a_running_job_sees_the_player_take_its_file_back() {
    let gate = Arc::new(AtomicBool::new(false));
    let open = gate.clone();
    let r = runner(move |_, _, cancel, _| {
        while !open.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    });
    let q = Queue::start(r.clone());
    q.set_open(Some(5));
    q.enqueue(Request { clip_id: 5, asked: true, released: true });
    assert!(wait_for(LONG, || q.is_running()));
    assert!(q.is_released(5));
    q.set_open(Some(5));
    assert!(!q.is_released(5), "the running job still counts on the release");
    gate.store(true, Ordering::SeqCst);
    q.shutdown();
}

#[test]
fn a_folder_move_removes_kept_results() {
    // N10: a kept result beside the clip would keep the old game folder from being removed as
    // empty after the move (and no start-up sweep would reach it there after a crash).
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".overworld-loudness-1-0.tmp.mp4");
    let path = file.clone();
    let r = runner(move |_, kept, _, _| {
        let kept = kept.unwrap_or_else(|| {
            std::fs::write(&path, b"verified").unwrap();
            Kept::for_tests(path.clone())
        });
        Outcome::Deferred(Deferral { kept: Some(kept), ..Deferral::new(WaitKind::InUse, "open elsewhere") })
    });
    let q = Queue::start_with_pauses(r.clone(), [Duration::from_secs(60); MAX_ATTEMPTS as usize - 1]);
    q.enqueue(req(2));
    assert!(wait_for(LONG, || phases(&r, 2).len() >= 3));
    assert!(file.exists());
    let pause = q.pause();
    assert!(!file.exists(), "the kept result outlived the start of the move");
    drop(pause);
    assert_eq!(q.pending(), [2], "the job itself waits on");
    q.shutdown();
}
