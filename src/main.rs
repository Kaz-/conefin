//! Conefin: the Jellyfin web interface, with libvlc as the player.
//! VLC renders video into a child window; the transparent WebView is composited on top of it (DirectComposition).
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod settings;
mod smtc;
mod vlc;

use serde_json::{json, Value};
use settings::{origin, Settings};
use std::{
    cell::{Cell, OnceCell, RefCell},
    path::PathBuf,
    sync::{mpsc, Mutex},
    time::Duration,
};
use vlc::{Cmd, Media, Out, Subtitle};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    core::{w, Interface, Result, BOOL, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Graphics::{DirectComposition::*, Dwm::*, Gdi::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW, Power::*, Registry::*, Threading::{CreateMutexW, WaitForSingleObject}},
        UI::{
            Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*,
        },
    },
};

const CLASS: PCWSTR = w!("ConefinWindow");
const WM_QUEUE: u32 = WM_APP;
const TIMER_CLOSE: usize = 1;
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Messages from other threads, handled by the window on WM_QUEUE.
static QUEUE: Mutex<Vec<Out>> = Mutex::new(Vec::new());

struct App {
    /// Test mode (CONEFIN_TEST): off-screen, muted window that never takes focus or media controls.
    test: bool,
    hwnd: HWND,
    video: HWND,
    dir: PathBuf,
    settings: RefCell<Settings>,
    player: mpsc::Sender<Cmd>,
    web: OnceCell<Web>,
    smtc: Option<smtc::Smtc>,
    /// Identifier of the script injected into pages.
    script: RefCell<String>,
    startup_error: RefCell<Option<&'static str>>,
    cursor_hidden: Cell<bool>,
    tracking_mouse: Cell<bool>,
    /// Window placement before entering fullscreen.
    windowed: Cell<Option<WINDOWPLACEMENT>>,
    playing: Cell<bool>,
    closing: Cell<bool>,
    /// Escape has left fullscreen and is still held down.
    escape_held: Cell<bool>,
    /// Context menu open: Escape closes it instead of leaving fullscreen.
    menu_open: Cell<bool>,
}

struct Web {
    comp: ICoreWebView2CompositionController,
    ctl: ICoreWebView2Controller3,
    view: ICoreWebView2,
    _target: IDCompositionTarget,
    _root: IDCompositionVisual,
    _device: IDCompositionDevice,
}

thread_local! {
    static APP: Cell<Option<&'static App>> = const { Cell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&'static App) -> R) -> Option<R> {
    APP.get().map(f)
}

fn push(hwnd: isize, out: Out) {
    QUEUE.lock().unwrap().push(out);
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_QUEUE, WPARAM(0), LPARAM(0));
    }
}

fn open_external(url: &str) {
    if origin(url).is_some() {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    }
}

fn fatal(msg: &str) -> ! {
    unsafe { MessageBoxW(None, &HSTRING::from(msg), w!("Conefin"), MB_OK | MB_ICONERROR) };
    std::process::exit(1)
}

/// The VLC shipped by the installer next to the executable, otherwise the one installed on the PC.
fn vlc_dir() -> Option<PathBuf> {
    let own = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("vlc")));
    let mut buf = [0u16; 512];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\VideoLAN\\VLC"), w!("InstallDir"), RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None, Some(buf.as_mut_ptr().cast()), Some(&mut len))
    };
    let reg = ok.is_ok().then(|| PathBuf::from(String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)])));
    let std = std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("VideoLAN\\VLC"));
    [own, reg, std].into_iter().flatten().find(|p| p.join("libvlc.dll").exists())
}

impl App {
    /// Script run at the start of every page, with up-to-date settings.
    fn page_script(&self) -> String {
        let s = self.settings.borrow();
        let info = json!({
            "version": VERSION,
            "deviceName": std::env::var("COMPUTERNAME").unwrap_or("Windows".into()),
            "settings": s.for_web(),
            "settingsDescriptions": settings::descriptions(),
            "sections": settings::sections(),
            "startupError": *self.startup_error.borrow(),
        });
        let bridge = include_str!("../web/bridge.js").replacen("= __JMPINFO__", &format!("= {info}"), 1);
        format!(
            "if (window === window.top) (() => {{\n{bridge}\n{}\n{}\n{}\n{}\n}})();",
            include_str!("../web/settingsModal.js"),
            include_str!("../web/contextMenu.js"),
            include_str!("../web/vlcVideoPlayer.js"),
            include_str!("../web/vlcAudioPlayer.js"),
        )
    }

    /// Replaces the injected script, then runs `then`.
    fn refresh_script(&'static self, then: impl FnOnce(&'static App) + 'static) {
        let Some(web) = self.web.get() else { return };
        let js = HSTRING::from(self.page_script());
        let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, id| {
            hr?;
            let old = self.script.replace(id);
            if !old.is_empty() {
                unsafe { web.view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(old))? };
            }
            then(self);
            Ok(())
        }));
        unsafe {
            let _ = web.view.AddScriptToExecuteOnDocumentCreated(&js, &handler);
        }
    }

    fn server(&self) -> String {
        self.settings.borrow().str("main", "userWebClient")
    }

    fn navigate_home(&'static self) {
        self.refresh_script(|app| {
            let server = app.server();
            let web = app.web.get().unwrap();
            unsafe {
                let _ = if origin(&server).is_some() && app.startup_error.borrow().is_none() {
                    web.view.Navigate(&HSTRING::from(format!("{}/web/", server.trim_end_matches('/'))))
                } else {
                    web.view.NavigateToString(&HSTRING::from(include_str!("../web/connect.html")))
                };
            }
        });
    }

    fn post(&self, v: Value) {
        if let Some(web) = self.web.get() {
            unsafe {
                let _ = web.view.PostWebMessageAsJson(&HSTRING::from(v.to_string()));
            }
        }
    }

    fn signal(&self, name: &str, args: Value) {
        self.post(json!({"sig": name, "a": args}));
    }

    fn send(&self, c: Cmd) {
        let _ = self.player.send(c);
    }

    /// Call coming from the page (already filtered by origin).
    fn call(&'static self, method: &str, a: &[Value], id: u64) {
        let arg = |i: usize| a.get(i).unwrap_or(&Value::Null);
        let num = |i: usize| arg(i).as_f64().unwrap_or(0.0);
        match method {
            "player.load" => {
                let Some(url) = arg(0).as_str().filter(|u| origin(u).is_some()) else {
                    return self.signal("player.error", json!(["Invalid playback address."]));
                };
                let s = self.settings.borrow();
                let mut args = vec!["--no-video-title-show".to_string(), "--no-osd".into()];
                if s.bool("vlc", "useVlcConfig") {
                    args.push("--no-ignore-config".into());
                    // Otherwise VLC pauses at the end and the next episode never starts.
                    args.push("--no-play-and-pause".into());
                } else {
                    args.push(format!("--sub-text-scale={}", s.get("vlc", "subtitleScale")));
                }
                if s.bool("audio", "passthrough") {
                    args.push("--spdif".into());
                }
                if self.test {
                    args.push("--aout=dummy".into());
                }
                self.send(Cmd::Aspect(s.str("video", "aspect")));
                self.send(Cmd::Load(Media {
                    url: url.into(),
                    start_ms: arg(1)["startMilliseconds"].as_f64().unwrap_or(0.0) as i64,
                    is_video: arg(2)["type"] == "video",
                    audio: arg(3).as_i64().unwrap_or(0) as i32,
                    sub: Subtitle::parse(arg(4)),
                    hardware: s.bool("video", "hardwareDecoding"),
                    instance_args: args,
                }));
                self.post(json!({"cb": id}));
            }
            "player.play" => self.send(Cmd::Play),
            "player.pause" => self.send(Cmd::Pause),
            "player.stop" => self.send(Cmd::Stop),
            "player.seekTo" => self.send(Cmd::Seek(num(0) as i64)),
            "player.getPosition" => self.send(Cmd::Position(id)),
            "player.getStats" => self.send(Cmd::Stats(id)),
            "player.setVolume" => self.send(Cmd::Volume(num(0) as i32)),
            "player.setMuted" => self.send(Cmd::Mute(arg(0).as_bool().unwrap_or(false))),
            "player.setPlaybackRate" => self.send(Cmd::Rate((num(0) / 1000.0) as f32)),
            "player.setAudioStream" => self.send(Cmd::Audio(num(0) as i32)),
            "player.setSubtitleStream" => self.send(Cmd::Sub(Subtitle::parse(arg(0)))),
            "player.setSubtitleDelay" => self.send(Cmd::SubDelay(num(0) as i64)),
            "player.setVideoRectangle" => unsafe {
                let _ = ShowWindow(self.video, if num(0) < 0.0 { SW_HIDE } else { SW_SHOWNA });
            },
            "window.setCursorVisibility" => {
                self.cursor_hidden.set(!arg(0).as_bool().unwrap_or(true));
                self.apply_cursor();
            }
            "window.setMenuOpen" => self.menu_open.set(arg(0).as_bool().unwrap_or(false)),
            "window.toggleFullscreen" => self.toggle_fullscreen(),
            "settings.setValue" => {
                let (Some(section), Some(key)) = (arg(0).as_str(), arg(1).as_str()) else { return };
                // The server and the fullscreen state have their own commands.
                if section == "window" || matches!(key, "userWebClient" | "fullscreen") {
                    return;
                }
                if self.settings.borrow_mut().set(section, key, arg(2).clone()) {
                    if key == "aspect" {
                        self.send(Cmd::Aspect(self.settings.borrow().str("video", "aspect")));
                    }
                    self.refresh_script(|_| {});
                }
            }
            "system.updateMediaSession" => if let Some(s) = &self.smtc {
                let _ = s.update(arg(0));
            },
            "system.hideMediaSession" => if let Some(s) = &self.smtc {
                s.hide();
            },
            "system.openExternalUrl" => open_external(arg(0).as_str().unwrap_or_default()),
            "system.connect" => {
                let url = arg(0).as_str().unwrap_or_default();
                if origin(url).is_some() {
                    self.settings.borrow_mut().set("main", "userWebClient", json!(url));
                    self.startup_error.replace(None);
                    self.navigate_home();
                }
            }
            "system.changeServer" => {
                self.send(Cmd::Stop);
                self.settings.borrow_mut().set("main", "userWebClient", json!(""));
                self.navigate_home();
            }
            "system.exit" => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            _ => {}
        }
    }

    fn drain(&self) {
        let items = std::mem::take(&mut *QUEUE.lock().unwrap());
        for o in items {
            match o {
                Out::Signal(name, args) => self.signal(name, args),
                Out::Reply(id, r) => self.post(json!({"cb": id, "r": r})),
                Out::Active(on) => unsafe {
                    self.playing.set(on);
                    SetThreadExecutionState(if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
                },
            }
        }
    }

    fn apply_cursor(&self) {
        let mut c = HCURSOR::default();
        unsafe {
            if let (false, Some(web)) = (self.cursor_hidden.get(), self.web.get()) {
                let _ = web.comp.Cursor(&mut c);
                // WebView2 sometimes keeps the empty idle cursor after a mouse move:
                // only the page decides when to hide it.
                if c.is_invalid() {
                    c = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
                }
            }
            SetCursor((!c.is_invalid()).then_some(c));
        }
    }

    fn resize(&self) {
        unsafe {
            let mut rc = RECT::default();
            if GetClientRect(self.hwnd, &mut rc).is_err() || rc.right == 0 {
                return;
            }
            let _ = SetWindowPos(self.video, None, 0, 0, rc.right, rc.bottom, SWP_NOZORDER | SWP_NOACTIVATE);
            if let Some(web) = self.web.get() {
                let _ = web.ctl.SetBounds(rc);
            }
            self.send(Cmd::Resize(rc.right, rc.bottom));
        }
    }

    fn toggle_fullscreen(&'static self) {
        unsafe {
            let on = if let Some(p) = self.windowed.take() {
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_VISIBLE).0 as isize);
                let _ = SetWindowPlacement(self.hwnd, &p);
                let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
                false
            } else {
                self.windowed.set(self.placement());
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                let mut r = mi.rcMonitor;
                if self.test {
                    let _ = GetWindowRect(self.hwnd, &mut r);
                }
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPCHILDREN | WS_VISIBLE).0 as isize);
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
                true
            };
            self.settings.borrow_mut().values["main"]["fullscreen"] = json!(on);
            self.signal("settings.sectionValueUpdate", json!(["main", {"fullscreen": on}]));
            self.refresh_script(|_| {});
        }
    }

    fn placement(&self) -> Option<WINDOWPLACEMENT> {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(self.hwnd, &mut p).ok().map(|_| p) }
    }

    fn save_placement(&self) {
        if let Some(p) = self.windowed.get().or_else(|| self.placement()) {
            let r = p.rcNormalPosition;
            let max = p.showCmd == SW_SHOWMAXIMIZED.0 as u32
                || (p.showCmd == SW_SHOWMINIMIZED.0 as u32 && p.flags.contains(WPF_RESTORETOMAXIMIZED));
            self.settings.borrow_mut().set("window", "placement", json!([r.left, r.top, r.right, r.bottom, max]));
        }
    }

    /// Key handled by the window rather than by the page.
    fn accelerator(&'static self, vk: u32, down: bool, repeat: bool) -> bool {
        let held = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
        match VIRTUAL_KEY(vk as u16) {
            VK_F11 => {}
            VK_RETURN if held(VK_MENU) => {}
            VK_ESCAPE if repeat && self.escape_held.get() => return true,
            VK_ESCAPE if self.windowed.get().is_some() && !self.menu_open.get() => self.escape_held.set(true),
            // Already delivered by the Windows media controls: avoids toggling twice.
            VK_MEDIA_PLAY_PAUSE | VK_MEDIA_STOP | VK_MEDIA_NEXT_TRACK | VK_MEDIA_PREV_TRACK if self.smtc.is_some() => return true,
            _ => return false,
        }
        if down {
            self.toggle_fullscreen();
        }
        true
    }

    fn mouse(&self, msg: u32, w: WPARAM, l: LPARAM) {
        let Some(web) = self.web.get() else { return };
        let mut pt = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
        let high = (w.0 >> 16) as u16;
        let mut data = 0;
        unsafe {
            match msg {
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                    data = high as i16 as i32 as u32;
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                }
                WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK => data = high as u32,
                WM_MOUSEMOVE if !self.tracking_mouse.get() => {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0,
                    };
                    self.tracking_mouse.set(TrackMouseEvent(&mut t).is_ok());
                }
                WM_MOUSELEAVE => {
                    self.tracking_mouse.set(false);
                    pt = POINT::default();
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK => {
                    SetCapture(self.hwnd);
                    let _ = web.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
                // MK_LBUTTON | MK_RBUTTON | MK_MBUTTON: another button is still down.
                WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP if w.0 & 0x13 == 0 => {
                    let _ = ReleaseCapture();
                }
                _ => {}
            }
            let keys = if msg == WM_MOUSELEAVE { 0 } else { (w.0 & 0xffff) as i32 };
            // COREWEBVIEW2_MOUSE_EVENT_KIND uses the same values as the WM_* messages.
            let _ = web.comp.SendMouseInput(
                COREWEBVIEW2_MOUSE_EVENT_KIND(msg as i32), COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys), data, pt);
        }
    }

    /// Tells Jellyfin (resume position) before closing.
    fn close(&self) {
        unsafe {
            if self.closing.replace(true) {
                return;
            }
            self.save_placement();
            self.signal("input.hostInput", json!(["close"]));
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            SetTimer(Some(self.hwnd), TIMER_CLOSE, 1000, None);
        }
    }

    fn quit(&self) {
        let (tx, rx) = mpsc::channel();
        self.send(Cmd::Quit(tx));
        let _ = rx.recv_timeout(Duration::from_secs(3));
        if let Some(web) = self.web.get() {
            unsafe {
                let _ = web.ctl.Close();
            }
        }
        // libvlc and WebView2 can keep threads alive: exit outright.
        std::process::exit(0);
    }

    fn create_web(&'static self) -> std::result::Result<(), webview2_com::Error> {
        use webview2_com::Error::WindowsError as W;
        unsafe {
            let data = HSTRING::from(self.dir.join("WebView2").as_path());
            let options = CoreWebView2EnvironmentOptions::default();
            options.set_additional_browser_arguments(
                "--autoplay-policy=no-user-gesture-required --disable-features=HardwareMediaKeyHandling,msWebOOUI,msPdfOOUI".into());
            let options: ICoreWebView2EnvironmentOptions = options.into();
            let (tx, rx) = mpsc::channel();
            CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
                Box::new(move |h| CreateCoreWebView2EnvironmentWithOptions(None, &data, &options, &h).map_err(W)),
                Box::new(move |hr, env| {
                    hr?;
                    let _ = tx.send(env);
                    Ok(())
                }),
            )?;
            let env: ICoreWebView2Environment3 = rx.recv().ok().flatten().ok_or(W(E_FAIL.into()))?.cast().map_err(W)?;
            let (tx, rx) = mpsc::channel();
            let hwnd = self.hwnd;
            CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |h| env.CreateCoreWebView2CompositionController(hwnd, &h).map_err(W)),
                Box::new(move |hr, c| {
                    hr?;
                    let _ = tx.send(c);
                    Ok(())
                }),
            )?;
            let comp = rx.recv().ok().flatten().ok_or(W(E_FAIL.into()))?;
            self.setup_web(comp).map_err(W)
        }
    }

    unsafe fn setup_web(&'static self, comp: ICoreWebView2CompositionController) -> Result<()> {
        let ctl: ICoreWebView2Controller3 = comp.cast()?;
        let view = ctl.CoreWebView2()?;
        ctl.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 })?;
        ctl.SetShouldDetectMonitorScaleChanges(false)?;
        ctl.SetRasterizationScale(GetDpiForWindow(self.hwnd) as f64 / 96.0)?;
        let st = view.Settings()?;
        st.SetIsStatusBarEnabled(false)?;
        st.SetAreDevToolsEnabled(std::env::var_os("CONEFIN_DEVTOOLS").is_some())?;

        // `topmost`: the visual tree goes above child windows, hence above the video.
        let device: IDCompositionDevice = DCompositionCreateDevice2(None)?;
        let target = device.CreateTargetForHwnd(self.hwnd, true)?;
        let root = device.CreateVisual()?;
        target.SetRoot(&root)?;
        comp.SetRootVisualTarget(&root)?;
        device.Commit()?;

        let mut token = 0i64;
        comp.add_CursorChanged(&CursorChangedEventHandler::create(Box::new(move |_, _| {
            self.apply_cursor();
            Ok(())
        })), &mut token)?;
        ctl.add_AcceleratorKeyPressed(&AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let (mut kind, mut vk, mut status) = Default::default();
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut vk)?;
                args.PhysicalKeyStatus(&mut status)?;
                let status: COREWEBVIEW2_PHYSICAL_KEY_STATUS = status;
                let down = (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN)
                    && !status.WasKeyDown.as_bool();
                if self.accelerator(vk, down, status.WasKeyDown.as_bool()) {
                    args.SetHandled(true)?;
                }
            }
            Ok(())
        })), &mut token)?;
        view.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let (mut src, mut msg) = (PWSTR::null(), PWSTR::null());
            args.Source(&mut src)?;
            args.WebMessageAsJson(&mut msg)?;
            let (src, msg) = (take_pwstr(src), take_pwstr(msg));
            let Ok(v) = serde_json::from_str::<Value>(&msg) else { return Ok(()) };
            let method = v["m"].as_str().unwrap_or_default();
            // Only the chosen server drives the application; our own connection page may only call `connect`.
            let from_server = origin(&src).is_some_and(|o| Some(o) == origin(&self.server()));
            if from_server || ((src.starts_with("about:") || src.starts_with("data:")) && method == "system.connect") {
                self.call(method, v["a"].as_array().map_or(&[], |a| a), v["id"].as_u64().unwrap_or(0));
            }
            Ok(())
        })), &mut token)?;
        view.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                // A page reloaded while idle would never ask for the cursor again.
                self.cursor_hidden.set(false);
                self.menu_open.set(false);
                let (o, server) = (origin(&uri), origin(&self.server()));
                let mut redirected = BOOL(0);
                args.IsRedirected(&mut redirected)?;
                if uri.to_ascii_lowercase().starts_with("http") && (o.is_none() || o != server) {
                    let upgrade = |a: &str, b: &str| {
                        let host = |s: &str| s.split("://").nth(1).unwrap_or_default().split(':').next().unwrap_or_default().to_string();
                        a.starts_with("http://") && b.starts_with("https://") && host(a) == host(b)
                    };
                    match (&server, &o) {
                        // The server moved from http to https: remember the new address.
                        (Some(a), Some(b)) if redirected.as_bool() && upgrade(a, b) => {
                            let url = self.server();
                            let path = url.splitn(4, '/').nth(3).unwrap_or_default().to_string();
                            self.settings.borrow_mut().set("main", "userWebClient", json!(format!("{b}/{path}")));
                        }
                        _ => {
                            args.SetCancel(true)?;
                            if redirected.as_bool() {
                                self.startup_error.replace(Some("The server redirects to another address. Enter that address directly."));
                                self.navigate_home();
                            } else {
                                open_external(&uri);
                            }
                        }
                    }
                }
            }
            Ok(())
        })), &mut token)?;
        view.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |view, args| {
            let (Some(view), Some(args)) = (view, args) else { return Ok(()) };
            let (mut ok, mut status, mut src) = (BOOL(1), COREWEBVIEW2_WEB_ERROR_STATUS::default(), PWSTR::null());
            args.IsSuccess(&mut ok)?;
            args.WebErrorStatus(&mut status)?;
            view.Source(&mut src)?;
            if !ok.as_bool() && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED && origin(&take_pwstr(src)).is_some() {
                self.startup_error.replace(Some("Could not reach the server."));
                self.navigate_home();
            }
            Ok(())
        })), &mut token)?;
        // Fullscreen requested by the page itself (trailer, slideshow).
        view.add_ContainsFullScreenElementChanged(&ContainsFullScreenElementChangedEventHandler::create(Box::new(move |view, _| {
            let mut on = BOOL(0);
            if let Some(v) = view {
                v.ContainsFullScreenElement(&mut on)?;
            }
            if on.as_bool() != self.windowed.get().is_some() {
                self.toggle_fullscreen();
            }
            Ok(())
        })), &mut token)?;
        view.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                args.SetHandled(true)?;
                open_external(&take_pwstr(uri));
            }
            Ok(())
        })), &mut token)?;
        // Only text editing is kept from the Edge menu.
        view.cast::<ICoreWebView2_11>()?.add_ContextMenuRequested(&ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let items = args.MenuItems()?;
            let (mut count, mut kept) = (0, 0);
            items.Count(&mut count)?;
            for i in (0..count).rev() {
                let mut name = PWSTR::null();
                items.GetValueAtIndex(i)?.Name(&mut name)?;
                if matches!(take_pwstr(name).as_str(), "undo" | "redo" | "cut" | "copy" | "paste" | "selectAll") {
                    kept += 1;
                } else {
                    items.RemoveValueAtIndex(i)?;
                }
            }
            // Outside a text field, "select all" on its own is pointless.
            let (mut editable, mut selection) = (BOOL(0), BOOL(0));
            let target = args.ContextMenuTarget()?;
            target.IsEditable(&mut editable)?;
            target.HasSelection(&mut selection)?;
            if kept == 0 || !(editable.as_bool() || selection.as_bool()) {
                args.SetHandled(true)?;
            }
            Ok(())
        })), &mut token)?;
        view.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(move |view, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(a) = args {
                a.ProcessFailedKind(&mut kind)?;
            }
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                fatal("The display engine (WebView2) stopped. Please restart Conefin.");
            }
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                self.send(Cmd::Stop);
                if let Some(v) = view {
                    v.Reload()?;
                }
            }
            Ok(())
        })), &mut token)?;

        let _ = self.web.set(Web { comp, ctl, view, _target: target, _root: root, _device: device });
        self.resize();
        let web = self.web.get().unwrap();
        web.ctl.SetIsVisible(true)?;
        if !self.test {
            let _ = web.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
        self.navigate_home();
        Ok(())
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let handled = with_app(|app| {
        match m {
            WM_QUEUE => app.drain(),
            WM_MOUSEMOVE..=WM_MOUSEHWHEEL | WM_MOUSELEAVE => {
                app.mouse(m, w, l);
                // The "previous / next" buttons expect TRUE.
                if matches!(m, WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK) {
                    return Some(LRESULT(1));
                }
            }
            WM_SETCURSOR if (l.0 & 0xffff) as u32 == HTCLIENT => {
                app.apply_cursor();
                return Some(LRESULT(1));
            }
            WM_SIZE => {
                app.resize();
                if let Some(web) = app.web.get() {
                    let _ = web.ctl.SetIsVisible(w.0 as u32 != SIZE_MINIMIZED);
                }
            }
            WM_MOVE => if let Some(web) = app.web.get() {
                let _ = web.ctl.NotifyParentWindowPositionChanged();
            },
            WM_SETFOCUS => if let Some(web) = app.web.get() {
                let _ = web.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            },
            WM_DPICHANGED => {
                if let Some(web) = app.web.get() {
                    let _ = web.ctl.SetRasterizationScale((w.0 & 0xffff) as f64 / 96.0);
                }
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_CLOSE => app.close(),
            WM_TIMER if w.0 == TIMER_CLOSE => app.quit(),
            // Windows session ending: no time to wait.
            WM_ENDSESSION if w.0 != 0 => app.save_placement(),
            _ => return None,
        }
        Some(LRESULT(0))
    });
    match handled.flatten() {
        Some(r) => r,
        None if m == WM_GETMINMAXINFO => {
            (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 480, y: 320 };
            LRESULT(0)
        }
        None => DefWindowProcW(h, m, w, l),
    }
}

unsafe extern "system" fn video_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

/// Saved position, if still visible on a screen.
fn saved_rect(s: &Settings) -> Option<(RECT, bool)> {
    let p = s.get("window", "placement").as_array()?;
    let n = |i: usize| p.get(i).and_then(Value::as_i64).map(|v| v as i32);
    let r = RECT { left: n(0)?, top: n(1)?, right: n(2)?, bottom: n(3)? };
    let visible = unsafe { !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() };
    (visible && r.right - r.left >= 480 && r.bottom - r.top >= 320).then(|| (r, p.get(4) == Some(&json!(true))))
}

fn main() -> Result<()> {
    unsafe {
        let dir = std::env::var_os("CONEFIN_DATA").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Conefin")
        });
        let test = std::env::var_os("CONEFIN_TEST").is_some();
        if !test {
            let mutex = CreateMutexW(None, true, w!("Local\\ConefinSingleInstance"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if let Some(h) = FindWindowW(CLASS, w!("Conefin")).ok().filter(|h| IsWindowVisible(*h).as_bool()) {
                    if IsIconic(h).as_bool() {
                        let _ = ShowWindow(h, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(h);
                    return Ok(());
                }
                // The previous instance is closing: take over.
                WaitForSingleObject(mutex, 6000);
            }
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        if std::fs::create_dir_all(&dir).is_err() {
            fatal("Could not create the Conefin data folder.");
        }
        let Some(vlc_dir) = vlc_dir() else {
            fatal("VLC was not found. Install Conefin with Conefin-Setup.exe, which includes it, or install VLC (64-bit) from https://www.videolan.org.");
        };
        let lib = vlc::Lib::load(&vlc_dir).unwrap_or_else(|e| fatal(&e));
        let settings = Settings::load(&dir);

        let hi: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(Some(hi), PCWSTR(1 as _)).unwrap_or_default();
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc), hInstance: hi, lpszClassName: CLASS, hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?, hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        });
        // Black background: VLC does not paint the bars around the picture.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(video_proc), hInstance: hi, lpszClassName: w!("ConefinVideo"),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default()
        });
        let saved = saved_rect(&settings);
        let (x, y, ex) = if test {
            (GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 200, 0, WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)
        } else {
            (CW_USEDEFAULT, CW_USEDEFAULT, WINDOW_EX_STYLE(0))
        };
        let title = if test { w!("Conefin test") } else { w!("Conefin") };
        let hwnd = CreateWindowExW(ex, CLASS, title, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x, y, 1280, 800, None, None, Some(hi), None)?;
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Disabled: the mouse goes through to the main window, which forwards it to the WebView.
        let video = CreateWindowExW(WINDOW_EX_STYLE(0), w!("ConefinVideo"), None, WS_CHILD | WS_DISABLED | WS_CLIPCHILDREN,
            0, 0, 1, 1, Some(hwnd), None, Some(hi), None)?;

        let (tx, rx) = mpsc::channel();
        let (h, v, ptx) = (hwnd.0 as isize, video.0 as isize, tx.clone());
        std::thread::spawn(move || vlc::run(lib, v, ptx, rx, move |o| push(h, o)));
        let start_fullscreen = settings.bool("main", "startFullscreen");
        let app = App {
            test, hwnd, video, dir, settings: RefCell::new(settings), player: tx, web: OnceCell::new(),
            smtc: (!test).then(|| smtc::Smtc::new(hwnd, move |b| push(h, Out::Signal("input.hostInput", json!([b])))).ok()).flatten(),
            script: Default::default(), startup_error: Default::default(), cursor_hidden: Cell::new(false),
            tracking_mouse: Cell::new(false), windowed: Cell::new(None), playing: Cell::new(false), closing: Cell::new(false), escape_held: Cell::new(false), menu_open: Cell::new(false),
        };
        // Never freed: it lives until the process ends.
        APP.set(Some(Box::leak(Box::new(app))));
        match saved {
            // SetWindowPlacement: same coordinates (work area) as GetWindowPlacement.
            Some((r, max)) if !test => {
                let show = if max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL };
                let _ = SetWindowPlacement(hwnd, &WINDOWPLACEMENT {
                    length: size_of::<WINDOWPLACEMENT>() as u32, showCmd: show.0 as u32, rcNormalPosition: r, ..Default::default()
                });
            }
            _ => {
                let _ = ShowWindow(hwnd, if test { SW_SHOWNOACTIVATE } else { SW_SHOWNORMAL });
            }
        }
        with_app(|app| {
            if let Err(e) = app.create_web() {
                fatal(&format!("Could not start WebView2: {e:?}"));
            }
            if start_fullscreen {
                app.toggle_fullscreen();
            }
        });
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    Ok(())
}
