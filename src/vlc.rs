//! libvlc 3 player, driven entirely from a dedicated thread: `libvlc_media_player_stop` blocks
//! and waits for the video window, so calling it from the UI thread can freeze it.
use serde_json::{json, Value};
use std::{
    ffi::{c_char, c_float, c_int, c_void, CStr, CString},
    path::Path,
    sync::mpsc::{Receiver, Sender},
};
use windows::{
    core::{s, HSTRING},
    Win32::System::LibraryLoader::*,
};

type P = *mut c_void;

#[repr(C)]
struct TrackDescription {
    id: c_int,
    name: *mut c_char,
    next: *mut TrackDescription,
}

#[repr(C)]
#[derive(Default)]
struct MediaStats {
    read_bytes: c_int,
    input_bitrate: c_float,
    demux_read_bytes: c_int,
    demux_bitrate: c_float,
    demux_corrupted: c_int,
    demux_discontinuity: c_int,
    decoded_video: c_int,
    decoded_audio: c_int,
    displayed: c_int,
    lost: c_int,
    played_abuffers: c_int,
    lost_abuffers: c_int,
    sent_packets: c_int,
    sent_bytes: c_int,
    send_bitrate: c_float,
}

macro_rules! libvlc {
    ($($field:ident = $name:literal : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Lib { $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Lib {
            /// Loads libvlc.dll (never unloaded).
            pub fn load(dir: &Path) -> Result<Lib, String> {
                unsafe {
                    let dll = LoadLibraryExW(&HSTRING::from(dir.join("libvlc.dll").as_path()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
                        .map_err(|e| format!("Could not load libvlc.dll: {e}"))?;
                    Ok(Lib { $($field: std::mem::transmute(
                        GetProcAddress(dll, s!($name)).ok_or(concat!("Function missing from libvlc: ", $name))?),)* })
                }
            }
        }
    };
}

libvlc! {
    get_version = "libvlc_get_version": fn() -> *const c_char;
    new = "libvlc_new": fn(c_int, *const *const c_char) -> P;
    release = "libvlc_release": fn(P);
    set_user_agent = "libvlc_set_user_agent": fn(P, *const c_char, *const c_char);
    media_new_location = "libvlc_media_new_location": fn(P, *const c_char) -> P;
    media_add_option = "libvlc_media_add_option": fn(P, *const c_char);
    media_release = "libvlc_media_release": fn(P);
    media_get_stats = "libvlc_media_get_stats": fn(P, *mut MediaStats) -> c_int;
    mp_new = "libvlc_media_player_new_from_media": fn(P) -> P;
    mp_release = "libvlc_media_player_release": fn(P);
    mp_event_manager = "libvlc_media_player_event_manager": fn(P) -> P;
    event_attach = "libvlc_event_attach": fn(P, c_int, unsafe extern "C" fn(*const Event, P), P) -> c_int;
    event_detach = "libvlc_event_detach": fn(P, c_int, unsafe extern "C" fn(*const Event, P), P);
    mp_set_hwnd = "libvlc_media_player_set_hwnd": fn(P, P);
    mp_play = "libvlc_media_player_play": fn(P) -> c_int;
    mp_set_pause = "libvlc_media_player_set_pause": fn(P, c_int);
    mp_stop = "libvlc_media_player_stop": fn(P);
    mp_set_time = "libvlc_media_player_set_time": fn(P, i64);
    mp_set_rate = "libvlc_media_player_set_rate": fn(P, c_float) -> c_int;
    set_mouse_input = "libvlc_video_set_mouse_input": fn(P, u32);
    set_key_input = "libvlc_video_set_key_input": fn(P, u32);
    set_aspect = "libvlc_video_set_aspect_ratio": fn(P, *const c_char);
    set_crop = "libvlc_video_set_crop_geometry": fn(P, *const c_char);
    set_volume = "libvlc_audio_set_volume": fn(P, c_int) -> c_int;
    set_mute = "libvlc_audio_set_mute": fn(P, c_int);
    audio_tracks = "libvlc_audio_get_track_description": fn(P) -> *mut TrackDescription;
    set_audio = "libvlc_audio_set_track": fn(P, c_int) -> c_int;
    get_audio = "libvlc_audio_get_track": fn(P) -> c_int;
    get_spu = "libvlc_video_get_spu": fn(P) -> c_int;
    spu_tracks = "libvlc_video_get_spu_description": fn(P) -> *mut TrackDescription;
    set_spu = "libvlc_video_set_spu": fn(P, c_int) -> c_int;
    set_spu_delay = "libvlc_video_set_spu_delay": fn(P, i64) -> c_int;
    add_slave = "libvlc_media_player_add_slave": fn(P, c_int, *const c_char, bool) -> c_int;
    tracks_release = "libvlc_track_description_list_release": fn(*mut TrackDescription);
}

/// Start of `libvlc_event_t`: type, object, then a union of at least 8 bytes.
#[repr(C)]
struct Event {
    kind: c_int,
    obj: P,
    data: i64,
}

const EV_BUFFERING: c_int = 0x103;
const EV_PLAYING: c_int = 0x104;
const EV_PAUSED: c_int = 0x105;
const EV_END: c_int = 0x109;
const EV_ERROR: c_int = 0x10A;
const EV_TIME: c_int = 0x10B;
const EV_LENGTH: c_int = 0x111;
const EVENTS: [c_int; 7] = [EV_BUFFERING, EV_PLAYING, EV_PAUSED, EV_END, EV_ERROR, EV_TIME, EV_LENGTH];

#[derive(Clone, Debug, PartialEq)]
pub enum Subtitle {
    Off,
    /// Rank (from 1) among the tracks embedded in the file.
    Embedded(i32),
    External(String),
}

impl Subtitle {
    /// `-1`, a rank, or `"#,<url>"` (jellyfin-desktop convention).
    pub fn parse(v: &Value) -> Self {
        if let Some(url) = v.as_str().and_then(|s| s.strip_prefix("#,")) {
            return Subtitle::External(url.into());
        }
        match v.as_i64() {
            Some(n) if n > 0 => Subtitle::Embedded(n as i32),
            _ => Subtitle::Off,
        }
    }
}

#[derive(Clone)]
pub struct Media {
    pub url: String,
    pub start_ms: i64,
    pub is_video: bool,
    pub audio: i32,
    pub sub: Subtitle,
    pub hardware: bool,
    /// libvlc instance options; the instance is recreated when they change.
    pub instance_args: Vec<String>,
}

pub enum Cmd {
    Load(Media),
    Play,
    Pause,
    Stop,
    Seek(i64),
    Volume(i32),
    Mute(bool),
    Rate(f32),
    Audio(i32),
    Sub(Subtitle),
    SubDelay(i64),
    /// Aspect mode and size of the video area.
    Aspect(String),
    Resize(i32, i32),
    Position(u64),
    Stats(u64),
    Event(u64, c_int, i64),
    Retry(u64),
    Quit(Sender<()>),
}

/// What the player sends back to the interface.
pub enum Out {
    Signal(&'static str, Value),
    Reply(u64, Value),
    /// Video playing (prevents sleep).
    Active(bool),
}

struct Hook {
    gen: u64,
    tx: Sender<Cmd>,
}

unsafe extern "C" fn on_event(e: *const Event, data: P) {
    let (e, hook) = (&*e, &*(data as *const Hook));
    let v = if e.kind == EV_BUFFERING { f32::from_bits(e.data as u32) as i64 } else { e.data };
    let _ = hook.tx.send(Cmd::Event(hook.gen, e.kind, v));
}

struct Playback {
    mp: P,
    media: P,
    hook: *mut Hook,
}

struct External {
    url: String,
    /// Tracks present before the addition.
    before: Vec<i32>,
    id: Option<i32>,
}

struct Player<F: Fn(Out)> {
    lib: Lib,
    out: F,
    tx: Sender<Cmd>,
    hwnd: isize,
    instance: P,
    instance_args: Vec<String>,
    cur: Option<Playback>,
    req: Option<Media>,
    gen: u64,
    started: bool,
    paused: bool,
    buffering: bool,
    time: i64,
    length: i64,
    /// Position of the last recovery after a dropout, and number of attempts at that spot.
    retry_at: Option<i64>,
    retries: usize,
    /// VLC has started playing since the last open.
    opened: bool,
    /// External subtitles already added.
    externals: Vec<External>,
    volume: i32,
    muted: bool,
    rate: f32,
    sub_delay: i64,
    aspect: String,
    size: (i32, i32),
}

pub fn run<F: Fn(Out)>(lib: Lib, hwnd: isize, tx: Sender<Cmd>, rx: Receiver<Cmd>, out: F) {
    let mut p = Player {
        lib, out, tx, hwnd,
        instance: std::ptr::null_mut(), instance_args: vec![], cur: None, req: None, gen: 0,
        started: false, paused: false, buffering: false, time: 0, length: 0, retry_at: None, retries: 0, opened: false,
        externals: vec![], volume: 100, muted: false, rate: 1.0, sub_delay: 0,
        aspect: "normal".into(), size: (0, 0),
    };
    while let Ok(cmd) = rx.recv() {
        if let Cmd::Quit(done) = cmd {
            unsafe { p.close() };
            let _ = done.send(());
            return;
        }
        unsafe { p.handle(cmd) };
    }
}

/// Too far from the end to be a normal end (≥ 30 s and ≥ 2%): network dropout.
fn ended_early(time: i64, length: i64) -> bool {
    length > 0 && length - time > 30_000.max(length / 50)
}

impl<F: Fn(Out)> Player<F> {
    fn signal(&self, name: &'static str, args: Value) {
        (self.out)(Out::Signal(name, args));
    }

    fn mp(&self) -> Option<P> {
        self.cur.as_ref().map(|c| c.mp)
    }

    unsafe fn close(&mut self) {
        self.gen += 1;
        if let Some(c) = self.cur.take() {
            // stop() waits for the VLC threads to end; after detach, no callback uses `hook` any more.
            (self.lib.mp_stop)(c.mp);
            let em = (self.lib.mp_event_manager)(c.mp);
            for k in EVENTS {
                (self.lib.event_detach)(em, k, on_event, c.hook.cast());
            }
            (self.lib.mp_release)(c.mp);
            (self.lib.media_release)(c.media);
            drop(Box::from_raw(c.hook));
        }
        (self.out)(Out::Active(false));
    }

    unsafe fn open(&mut self, m: Media) -> Result<(), String> {
        self.close();
        self.buffering = false;
        self.opened = false;
        self.externals.clear();
        if self.instance.is_null() || self.instance_args != m.instance_args {
            if !self.instance.is_null() {
                (self.lib.release)(self.instance);
            }
            let args: Vec<CString> = m.instance_args.iter().filter_map(|a| CString::new(a.as_str()).ok()).collect();
            let ptrs: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
            self.instance = (self.lib.new)(ptrs.len() as c_int, ptrs.as_ptr());
            if self.instance.is_null() {
                return Err("VLC could not start.".into());
            }
            self.instance_args = m.instance_args.clone();
            (self.lib.set_user_agent)(self.instance, c"Conefin".as_ptr(), c"Conefin".as_ptr());
        }
        let url = CString::new(m.url.as_str()).map_err(|_| "Invalid playback address.")?;
        let media = (self.lib.media_new_location)(self.instance, url.as_ptr());
        if media.is_null() {
            return Err("VLC rejected the playback address.".into());
        }
        let mut opts = vec![":http-reconnect".to_string(), ":network-caching=1500".into()];
        if m.start_ms > 0 {
            opts.push(format!(":start-time={}.{:03}", m.start_ms / 1000, m.start_ms % 1000));
        }
        if m.audio > 0 {
            opts.push(format!(":audio-track={}", m.audio - 1));
        }
        // A rank that does not exist keeps VLC from picking subtitles by itself.
        opts.push(format!(":sub-track={}", if let Subtitle::Embedded(n) = m.sub { n - 1 } else { 999 }));
        if !m.is_video {
            opts.push(":no-video".into());
        }
        if !m.hardware {
            opts.push(":avcodec-hw=none".into());
        }
        for o in opts {
            (self.lib.media_add_option)(media, CString::new(o).unwrap().as_ptr());
        }
        let mp = (self.lib.mp_new)(media);
        if mp.is_null() {
            (self.lib.media_release)(media);
            return Err("VLC could not create the player.".into());
        }
        if m.is_video {
            (self.lib.mp_set_hwnd)(mp, self.hwnd as P);
        }
        (self.lib.set_mouse_input)(mp, 0);
        (self.lib.set_key_input)(mp, 0);
        let hook = Box::into_raw(Box::new(Hook { gen: self.gen, tx: self.tx.clone() }));
        let em = (self.lib.mp_event_manager)(mp);
        for k in EVENTS {
            (self.lib.event_attach)(em, k, on_event, hook.cast());
        }
        self.cur = Some(Playback { mp, media, hook });
        (self.lib.set_volume)(mp, self.volume);
        (self.lib.set_mute)(mp, self.muted as c_int);
        (self.lib.mp_set_rate)(mp, self.rate);
        self.apply_aspect();
        self.time = m.start_ms;
        let video = m.is_video;
        self.req = Some(m);
        if (self.lib.mp_play)(mp) != 0 {
            return Err("VLC could not start playback.".into());
        }
        (self.out)(Out::Active(video));
        Ok(())
    }

    unsafe fn load(&mut self, m: Media) {
        self.started = false;
        self.paused = false;
        self.length = 0;
        self.retry_at = None;
        if let Err(e) = self.open(m) {
            self.fail(&e);
        }
    }

    unsafe fn fail(&mut self, msg: &str) {
        self.close();
        self.signal("player.error", json!([msg]));
    }

    /// Resumes playback where it broke off, spacing out the attempts.
    unsafe fn retry(&mut self) {
        const DELAYS: [u64; 7] = [0, 1, 2, 4, 8, 15, 15];
        if !self.retry_at.is_some_and(|t| self.time < t + 5_000) {
            self.retries = 0;
        }
        let Some(&delay) = DELAYS.get(self.retries) else {
            return self.fail("The connection to the server was lost.");
        };
        self.retries += 1;
        self.retry_at = Some(self.time);
        self.close();
        self.signal("player.buffering", json!([0]));
        // A stop or a new playback changes `gen`: the pending attempt is then ignored.
        let (tx, gen) = (self.tx.clone(), self.gen);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(delay));
            let _ = tx.send(Cmd::Retry(gen));
        });
    }

    unsafe fn tracks(&self, f: unsafe extern "C" fn(P) -> *mut TrackDescription) -> Vec<i32> {
        let Some(mp) = self.mp() else { return vec![] };
        let head = f(mp);
        let (mut ids, mut t) = (vec![], head);
        while !t.is_null() {
            if (*t).id >= 0 {
                ids.push((*t).id);
            }
            t = (*t).next;
        }
        if !head.is_null() {
            (self.lib.tracks_release)(head);
        }
        ids
    }

    /// Links a VLC identifier to the pending external subtitle as soon as its track appears.
    unsafe fn learn_external(&mut self) {
        if !self.externals.iter().any(|e| e.id.is_none()) {
            return;
        }
        let ids = self.tracks(self.lib.spu_tracks);
        let mut learned = false;
        for i in 0..self.externals.len() {
            if self.externals[i].id.is_none() {
                let new = ids.iter().copied().find(|id| {
                    !self.externals[i].before.contains(id) && !self.externals.iter().any(|e| e.id == Some(*id))
                });
                self.externals[i].id = new;
                learned |= new.is_some();
            }
        }
        if learned {
            // The choice may have changed while loading ("none" for instance).
            self.apply_sub();
        }
    }

    unsafe fn apply_sub(&mut self) {
        let (Some(mp), Some(sub)) = (self.mp(), self.req.as_ref().map(|r| r.sub.clone())) else { return };
        match sub {
            Subtitle::Off => { (self.lib.set_spu)(mp, -1); }
            Subtitle::Embedded(n) => {
                let ext: Vec<i32> = self.externals.iter().filter_map(|e| e.id).collect();
                let ids: Vec<i32> = self.tracks(self.lib.spu_tracks).into_iter().filter(|i| !ext.contains(i)).collect();
                (self.lib.set_spu)(mp, ids.get(n as usize - 1).copied().unwrap_or(-1));
            }
            Subtitle::External(url) => {
                // An addition that never produced a track (network failure) is forgotten, then retried.
                self.externals.retain(|e| e.id.is_some());
                if let Some(id) = self.externals.iter().find(|e| e.url == url).and_then(|e| e.id) {
                    (self.lib.set_spu)(mp, id);
                } else if let Ok(c) = CString::new(url.as_str()) {
                    let before = self.tracks(self.lib.spu_tracks);
                    (self.lib.add_slave)(mp, 0, c.as_ptr(), true);
                    self.externals.push(External { url, before, id: None });
                }
            }
        }
    }

    unsafe fn apply_aspect(&self) {
        let Some(mp) = self.mp() else { return };
        let window = CString::new(format!("{}:{}", self.size.0.max(1), self.size.1.max(1))).unwrap();
        let fixed = CString::new(self.aspect.as_str()).unwrap_or_default();
        let (aspect, crop) = match self.aspect.as_str() {
            "normal" => (None, None),
            "zoom" => (None, Some(&window)),
            "stretch" => (Some(&window), None),
            _ => (Some(&fixed), None),
        };
        (self.lib.set_aspect)(mp, aspect.map_or(std::ptr::null(), |c| c.as_ptr()));
        (self.lib.set_crop)(mp, crop.map_or(std::ptr::null(), |c| c.as_ptr()));
    }

    unsafe fn handle(&mut self, cmd: Cmd) {
        let mp = self.mp();
        match cmd {
            Cmd::Load(m) => self.load(m),
            Cmd::Stop => {
                self.close();
                self.req = None;
            }
            Cmd::Play => if let Some(mp) = mp { (self.lib.mp_set_pause)(mp, 0) },
            Cmd::Pause => if let Some(mp) = mp { (self.lib.mp_set_pause)(mp, 1) },
            Cmd::Seek(ms) => if self.req.is_some() {
                self.time = ms.max(0);
                self.retry_at = None;
                if let Some(mp) = mp { (self.lib.mp_set_time)(mp, self.time); }
                self.signal("player.positionUpdate", json!([self.time]));
            },
            Cmd::Volume(v) => {
                self.volume = v.clamp(0, 100);
                if let Some(mp) = mp { (self.lib.set_volume)(mp, self.volume); }
            }
            Cmd::Mute(m) => {
                self.muted = m;
                if let Some(mp) = mp { (self.lib.set_mute)(mp, m as c_int); }
            }
            Cmd::Rate(r) => if r > 0.0 && r != self.rate {
                self.rate = r;
                if let Some(mp) = mp { (self.lib.mp_set_rate)(mp, r); }
            },
            Cmd::Audio(n) => if let Some(mp) = mp {
                let ids = self.tracks(self.lib.audio_tracks);
                (self.lib.set_audio)(mp, ids.get((n - 1).max(0) as usize).copied().filter(|_| n > 0).unwrap_or(-1));
                if let Some(r) = &mut self.req { r.audio = n; }
            },
            Cmd::Sub(s) => {
                self.learn_external();
                if let Some(r) = &mut self.req { r.sub = s; }
                self.apply_sub();
            }
            Cmd::SubDelay(ms) => {
                self.sub_delay = ms;
                if let Some(mp) = mp { (self.lib.set_spu_delay)(mp, ms * 1000); }
            }
            Cmd::Aspect(a) => {
                self.aspect = a;
                self.apply_aspect();
            }
            Cmd::Resize(w, h) => {
                self.size = (w, h);
                self.apply_aspect();
            }
            Cmd::Position(id) => (self.out)(Out::Reply(id, json!(self.time))),
            Cmd::Stats(id) => {
                let mut s = MediaStats::default();
                let ok = self.cur.as_ref().is_some_and(|c| (self.lib.media_get_stats)(c.media, &mut s) != 0);
                let version = CStr::from_ptr((self.lib.get_version)()).to_string_lossy();
                (self.out)(Out::Reply(id, if ok {
                    json!({"version": format!("VLC {version}"), "displayed": s.displayed, "lost": s.lost,
                           "corrupted": s.demux_corrupted, "lostAudio": s.lost_abuffers,
                           "audioTrack": mp.map(|m| (self.lib.get_audio)(m)), "subtitleTrack": mp.map(|m| (self.lib.get_spu)(m))})
                } else { Value::Null }));
            }
            Cmd::Event(gen, kind, v) if gen == self.gen => self.event(kind, v),
            Cmd::Retry(gen) if gen == self.gen => {
                if let Some(mut m) = self.req.clone() {
                    m.start_ms = self.time;
                    if let Err(e) = self.open(m) {
                        self.fail(&e);
                    }
                }
            }
            Cmd::Event(..) | Cmd::Retry(_) | Cmd::Quit(_) => {}
        }
    }

    unsafe fn event(&mut self, kind: c_int, v: i64) {
        let is_video = self.req.as_ref().is_some_and(|r| r.is_video);
        match kind {
            EV_LENGTH if v > 0 => {
                self.length = v;
                self.signal("player.updateDuration", json!([v]));
            }
            EV_TIME => {
                self.time = v;
                self.learn_external();
                if !self.started {
                    // First frame: VLC reports "Playing" long before it.
                    self.started = true;
                    self.signal("player.playing", json!([]));
                }
                self.signal("player.positionUpdate", json!([v]));
            }
            EV_PLAYING => {
                self.paused = false;
                self.opened = true;
                if self.externals.is_empty() && self.req.as_ref().is_some_and(|r| matches!(r.sub, Subtitle::External(_))) {
                    self.apply_sub();
                }
                if self.sub_delay != 0 {
                    if let Some(mp) = self.mp() { (self.lib.set_spu_delay)(mp, self.sub_delay * 1000); }
                }
                (self.out)(Out::Active(is_video));
                if self.started {
                    self.signal("player.playing", json!([]));
                }
            }
            EV_PAUSED => {
                self.paused = true;
                (self.out)(Out::Active(false));
                self.signal("player.paused", json!([]));
            }
            EV_BUFFERING if self.started => {
                if v < 100 && !self.buffering {
                    self.buffering = true;
                    self.signal("player.buffering", json!([v]));
                } else if v >= 100 && self.buffering {
                    self.buffering = false;
                    self.signal(if self.paused { "player.paused" } else { "player.playing" }, json!([]));
                }
            }
            EV_END => {
                // Two ends in a row at the same spot: the advertised duration is wrong, this is the real end.
                let same_place = self.opened && self.retry_at.is_some_and(|t| self.time < t + 5_000);
                if ended_early(self.time, self.length) && !same_place {
                    return self.retry();
                }
                self.close();
                self.signal("player.finished", json!([]));
            }
            EV_ERROR => {
                if self.started {
                    return self.retry();
                }
                self.fail("VLC could not play this file.");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitles() {
        assert_eq!(Subtitle::parse(&json!(-1)), Subtitle::Off);
        assert_eq!(Subtitle::parse(&json!(2)), Subtitle::Embedded(2));
        assert_eq!(Subtitle::parse(&json!("#,http://x/a.srt")), Subtitle::External("http://x/a.srt".into()));
        assert_eq!(Subtitle::parse(&Value::Null), Subtitle::Off);
    }

    #[test]
    fn early_end() {
        assert!(ended_early(600_000, 3_600_000));
        assert!(!ended_early(3_590_000, 3_600_000));
        assert!(!ended_early(3_540_000, 3_600_000));
        assert!(!ended_early(1000, 0));
    }
}
