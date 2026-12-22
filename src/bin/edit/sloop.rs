// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The link to an FM-1 running SLOOP: its editor protocol ([`rocktamed::sloop`]) over the
//! device's MIDI port, on a thread of its own.
//!
//! The device holds one incoming SysEx frame, so requests go one at a time: the thread sends the
//! next only when the last one's reply has come, or after a timeout. A value being dragged makes a
//! request a frame; a newer one for the same parameter replaces the one still waiting, so the
//! queue never grows behind a knob. Replies and pushes (a knob turned on the device, a preset
//! loaded there) update a [`State`] the editor reads each frame. While the link is up it watches
//! the device and pings it every second, which keeps the pushes coming.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use midir::{Ignore, MidiInput, MidiOutput};
use rocktamed::sloop::{cmd, request, Desc, Dump, Info, Live, Reader, Tracks, GLOBAL_SCOPE};

/// How long a reply is waited for before the next request goes anyway.
const REPLY: Duration = Duration::from_millis(400);
/// How often the device is pinged while watched; it stops pushing 3 s after the last request.
const PING: Duration = Duration::from_secs(1);

/// What is known of the device: what it said, kept up to date by its pushes.
#[derive(Default)]
pub struct State {
    pub info: Option<Info>,
    pub tracks: Option<Tracks>,
    /// The selected track's sound and the globals.
    pub dump: Option<Dump>,
    /// Descriptions by scope and id. The engine's own parameters are described for the
    /// selected track's engine, and described again when it changes.
    pub descs: HashMap<(u8, u8), Desc>,
    /// Each engine's preset names and its two edit pages' titles.
    pub presets: HashMap<u8, (Vec<String>, [String; 2])>,
    pub live: Option<Live>,
    /// Parameters of any track, by track and id, as read or pushed: the pans, for the Tracks
    /// page, since `TRACK` gives only level and mute.
    pub track_params: HashMap<(u8, u8), i32>,
    /// Why the link is down, if it is.
    pub error: Option<String>,
}

/// An open link: requests go in, the state comes out.
pub struct Link {
    pub port: String,
    requests: Sender<Vec<u8>>,
    pub state: Arc<Mutex<State>>,
}

impl Link {
    /// Open the device's port both ways and start the link. Everything there is to know is asked
    /// for at once: the description of every parameter, the sound, the tracks.
    pub fn open(port: &str, wake: Option<eframe::egui::Context>) -> Result<Self, String> {
        let mut input = MidiInput::new("rocktamed-sloop").map_err(|e| e.to_string())?;
        // SysEx is what this is all about; midir ignores it unless told.
        input.ignore(Ignore::None);
        let inport = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).is_ok_and(|n| n == port))
            .ok_or_else(|| format!("{port}: no such MIDI input"))?;
        let output = MidiOutput::new("rocktamed-sloop").map_err(|e| e.to_string())?;
        let outport = output
            .ports()
            .into_iter()
            .find(|p| output.port_name(p).is_ok_and(|n| n == port))
            .ok_or_else(|| format!("{port}: no such MIDI output"))?;
        let (incoming_tx, incoming) = channel::<Vec<u8>>();
        let listening = input
            .connect(
                &inport,
                "rocktamed-sloop-in",
                move |_, message, _| {
                    if message.first() == Some(&0xF0) {
                        let _ = incoming_tx.send(message.to_vec());
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        let mut sending = output
            .connect(&outport, "rocktamed-sloop-out")
            .map_err(|e| e.to_string())?;
        let (requests, asked) = channel::<Vec<u8>>();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        let first = vec![request::info(), request::tracks(), request::watch(3)];
        for frame in first {
            let _ = requests.send(frame);
        }
        std::thread::spawn(move || {
            let _listening = listening;
            run(
                &mut |frame| sending.send(frame).is_ok(),
                asked,
                incoming,
                shared,
                wake,
            );
        });
        Ok(Link {
            port: port.to_string(),
            requests,
            state,
        })
    }

    /// Queue a request.
    pub fn send(&self, frame: Vec<u8>) {
        let _ = self.requests.send(frame);
    }

    /// Set a parameter, and show it set at once rather than when the reply comes.
    pub fn set(&self, scope: u8, id: u8, value: i32) {
        if let Ok(mut state) = self.state.lock() {
            if let Some(dump) = &mut state.dump {
                let values = if scope == GLOBAL_SCOPE {
                    &mut dump.globals
                } else {
                    &mut dump.params
                };
                if let Some(v) = values.get_mut(id as usize) {
                    *v = value;
                }
            }
        }
        self.send(request::set(scope, id, value));
    }
}

/// Whether two requests set the same thing, so the later one may replace the earlier.
fn same_target(a: &[u8], b: &[u8]) -> bool {
    match (rocktamed::sloop::parse(a), rocktamed::sloop::parse(b)) {
        (Some((ca, aa)), Some((cb, ab))) if ca == cb => match ca {
            cmd::SET | cmd::TRACK_PARAM => aa.get(..2) == ab.get(..2),
            cmd::TRACK_MIX => aa.first() == ab.first(),
            // A poll of the LIVE state still waiting makes another one pointless.
            cmd::LIVE => aa == [0] && ab == [0],
            _ => false,
        },
        _ => false,
    }
}

/// The link's thread: send one request at a time, read what comes back, keep the state.
fn run(
    send: &mut dyn FnMut(&[u8]) -> bool,
    asked: Receiver<Vec<u8>>,
    incoming: Receiver<Vec<u8>>,
    state: Arc<Mutex<State>>,
    wake: Option<eframe::egui::Context>,
) {
    let mut queue: VecDeque<Vec<u8>> = VecDeque::new();
    let mut waiting: Option<(u8, Instant)> = None;
    let mut last_sent = Instant::now();
    loop {
        // New requests, a later value replacing an earlier one still queued.
        loop {
            match asked.try_recv() {
                Ok(frame) => match queue.iter_mut().find(|q| same_target(q, &frame)) {
                    Some(queued) => *queued = frame,
                    None => queue.push_back(frame),
                },
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                // The editor let go of the link: stop.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
        if waiting.is_some_and(|(_, at)| at.elapsed() > REPLY) {
            waiting = None;
        }
        if waiting.is_none() {
            let next = queue
                .pop_front()
                .or_else(|| (last_sent.elapsed() > PING).then(request::ping));
            if let Some(frame) = next {
                if !send(&frame) {
                    set_error(
                        &state,
                        "the device stopped answering: its port is gone".into(),
                    );
                    return;
                }
                last_sent = Instant::now();
                waiting = rocktamed::sloop::parse(&frame).map(|(c, _)| (c, Instant::now()));
            }
        }
        match incoming.recv_timeout(Duration::from_millis(5)) {
            Ok(message) => {
                let Some((command, args)) = rocktamed::sloop::parse(&message) else {
                    continue;
                };
                if waiting.is_some_and(|(c, _)| c == command) {
                    waiting = None;
                }
                for follow in take(command, args, &state) {
                    queue.push_back(follow);
                }
                if let Some(ctx) = &wake {
                    ctx.request_repaint();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn set_error(state: &Mutex<State>, error: String) {
    if let Ok(mut state) = state.lock() {
        state.error = Some(error);
    }
}

/// Take a reply or a push into the state. Returns what it makes worth asking next: after `INFO`,
/// every description and the sound; after the engine changed, the engine's descriptions again.
fn take(command: u8, args: &[u8], state: &Mutex<State>) -> Vec<Vec<u8>> {
    let Ok(mut state) = state.lock() else {
        return Vec::new();
    };
    let mut next = Vec::new();
    match command {
        cmd::INFO => {
            let info = Info::read(args);
            for id in 0..info.params {
                next.push(request::desc(0, id));
            }
            for id in 0..info.globals {
                next.push(request::desc(GLOBAL_SCOPE, id));
            }
            next.push(request::dump());
            state.info = Some(info);
            state.error = None;
        }
        cmd::TRACK => state.tracks = Some(Tracks::read(args)),
        cmd::DUMP => {
            if let Some(info) = &state.info {
                let dump = Dump::read(args, info);
                let engine = dump.engine;
                let changed = state.dump.as_ref().is_none_or(|d| d.engine != engine);
                if changed {
                    // The engine's own parameters mean something else on another engine.
                    for id in info.engine_params..info.params {
                        next.push(request::desc(0, id));
                    }
                }
                if !state.presets.contains_key(&engine) && (engine as usize) < info.engines.len() {
                    next.push(request::names(engine));
                }
                state.dump = Some(dump);
            }
        }
        cmd::DESC => {
            let desc = Desc::read(args);
            state.descs.insert((desc.scope, desc.id), desc);
        }
        cmd::NAMES => {
            let mut r = Reader::new(args);
            let (engine, count) = (r.u8(), r.u8());
            let names = (0..count).map(|_| r.string()).collect();
            let titles = [r.string(), r.string()];
            state.presets.insert(engine, (names, titles));
        }
        cmd::SET | cmd::CHANGED => {
            // The value after clamping, or one changed on the device.
            let mut r = Reader::new(args);
            let (scope, id, value) = (r.u8(), r.u8(), r.v14());
            if let Some(dump) = &mut state.dump {
                let values = if scope == GLOBAL_SCOPE {
                    &mut dump.globals
                } else {
                    &mut dump.params
                };
                if let Some(v) = values.get_mut(id as usize) {
                    *v = value;
                }
            }
        }
        // An engine, a preset or a track was loaded or selected: read it all again.
        cmd::RELOAD | cmd::PRESET => {
            next.push(request::dump());
            next.push(request::tracks());
        }
        cmd::TRACK_CHANGED | cmd::TRACK_PARAM => {
            let mut r = Reader::new(args);
            let (track, id, value) = (r.u8(), r.u8(), r.v14());
            state.track_params.insert((track, id), value);
            if command == cmd::TRACK_CHANGED {
                // A level or a mute changed on the device: TRACK has them all.
                next.push(request::tracks());
            }
        }
        cmd::TRACK_MIX => next.push(request::tracks()),
        cmd::LIVE => {
            if let Some((_, state_bytes)) = args.split_first() {
                state.live = Some(Live::read(state_bytes));
            }
        }
        _ => {}
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a real FM-1 running SLOOP, on the port `SLOOP_PORT` names; not run unless asked
    /// for (`cargo test --features gui,midi-output --bin rocktamed-edit -- --ignored`). Reads
    /// only: it asks for nothing that changes the device.
    #[test]
    #[ignore]
    fn the_link_learns_a_real_device() {
        let port = std::env::var("SLOOP_PORT").expect("SLOOP_PORT names the FM-1's MIDI port");
        let link = Link::open(&port, None).unwrap();
        let started = Instant::now();
        loop {
            {
                let state = link.state.lock().unwrap();
                if let (Some(info), Some(dump), Some(tracks)) =
                    (&state.info, &state.dump, &state.tracks)
                {
                    if state.descs.len() >= info.params as usize + info.globals as usize {
                        eprintln!(
                            "{} answered in {:.1?}: {} descriptions, engine {}, {} tracks",
                            info.version,
                            started.elapsed(),
                            state.descs.len(),
                            info.engines[dump.engine as usize],
                            tracks.tracks.len()
                        );
                        break;
                    }
                }
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "the device did not answer it all"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_newer_value_for_the_same_parameter_replaces_the_queued_one() {
        assert!(same_target(
            &request::set(0, 5, 10),
            &request::set(0, 5, 20)
        ));
        assert!(!same_target(
            &request::set(0, 5, 10),
            &request::set(0, 6, 10)
        ));
        assert!(!same_target(
            &request::set(0, 5, 10),
            &request::set(1, 5, 10)
        ));
        assert!(same_target(
            &request::mix(2, 100, false),
            &request::mix(2, 90, true)
        ));
        assert!(
            !same_target(&request::dump(), &request::dump()),
            "requests that read are kept"
        );
    }

    /// Pushes from the device reach the state with no port and no thread: `LIVE` sets what the
    /// LIVE page draws, a track parameter is remembered, and TRACK_CHANGED asks for the tracks.
    #[test]
    fn live_and_track_pushes_reach_the_state() {
        let state = Mutex::new(State::default());
        let mut live = vec![0u8; 32];
        live[0] = 1; // playing
        live[2..4].copy_from_slice(&rocktamed::sloop::v14(142));
        live[31] = 4; // master
        let mut args = vec![0u8]; // the op byte
        args.extend_from_slice(&live);
        take(cmd::LIVE, &args, &state);
        {
            let state = state.lock().unwrap();
            let live = state.live.as_ref().expect("the LIVE push was read");
            assert!(live.playing);
            assert_eq!(live.bpm, 142);
            assert_eq!(live.master, 4);
        }
        let mut param = vec![2, 5];
        param.extend_from_slice(&rocktamed::sloop::v14(256));
        assert!(take(cmd::TRACK_PARAM, &param, &state).is_empty());
        assert_eq!(state.lock().unwrap().track_params.get(&(2, 5)), Some(&256));
        assert_eq!(
            take(cmd::TRACK_CHANGED, &param, &state),
            vec![request::tracks()],
            "a track changed on the device: read them all again"
        );
        assert_eq!(state.lock().unwrap().track_params.get(&(2, 5)), Some(&256));
    }

    /// The link's thread against a pretend device: requests go one at a time, a reply lets the
    /// next go, INFO brings every description and the sound, and a value set shows at once.
    #[test]
    fn the_link_asks_one_thing_at_a_time_and_learns_the_device() {
        let (to_link, asked) = channel();
        let (device, incoming) = channel();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        let (sent_tx, sent) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            run(
                &mut |frame| sent_tx.send(frame.to_vec()).is_ok(),
                asked,
                incoming,
                shared,
                None,
            )
        });
        to_link.send(request::info()).unwrap();
        let first = sent.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(first, request::info());
        assert!(
            sent.recv_timeout(Duration::from_millis(100)).is_err(),
            "nothing else goes before the reply"
        );
        // A small device: 2 track parameters (the engine's from 1), 1 global, one engine.
        let mut info = vec![0xF0, 0x7D, 0x46, 0x4C, cmd::INFO];
        info.extend(b"TEST\0");
        info.extend([1, 2, 1, 16, 1]);
        info.extend(b"ANALOG\0");
        info.extend([4, 12, 0xF7]);
        device.send(info).unwrap();
        let asked_next: Vec<Vec<u8>> = (0..4)
            .filter_map(|_| {
                let frame = sent.recv_timeout(Duration::from_secs(1)).ok()?;
                // Answer each, so the next may go.
                let (c, a) = rocktamed::sloop::parse(&frame).unwrap();
                let mut reply = vec![0xF0, 0x7D, 0x46, 0x4C, c];
                reply.extend(a);
                reply.push(0xF7);
                if c == cmd::DUMP {
                    reply = vec![0xF0, 0x7D, 0x46, 0x4C, c, 0, 0];
                    reply.extend([10, 0x40, 20, 0x40, 30, 0x40, 0xF7]);
                }
                device.send(reply).unwrap();
                Some(frame)
            })
            .collect();
        assert_eq!(
            asked_next,
            [
                request::desc(0, 0),
                request::desc(0, 1),
                request::desc(1, 0),
                request::dump()
            ]
        );
        std::thread::sleep(Duration::from_millis(50));
        {
            let state = state.lock().unwrap();
            assert_eq!(state.info.as_ref().unwrap().version, "TEST");
            assert_eq!(state.dump.as_ref().unwrap().params, [10, 20]);
            assert_eq!(state.dump.as_ref().unwrap().globals, [30]);
        }
        // A push from the device: global 0 is now 99.
        device
            .send(vec![
                0xF0,
                0x7D,
                0x46,
                0x4C,
                cmd::CHANGED,
                1,
                0,
                99,
                0x40,
                0xF7,
            ])
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(state.lock().unwrap().dump.as_ref().unwrap().globals, [99]);
        drop(to_link);
    }
}
