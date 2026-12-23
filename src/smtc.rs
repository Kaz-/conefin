//! Windows media controls (keyboard keys, volume flyout).
use serde_json::Value;
use windows::{
    core::{factory, Result, HSTRING},
    Foundation::{TypedEventHandler, Uri},
    Media::*,
    Storage::Streams::RandomAccessStreamReference,
    Win32::{Foundation::HWND, System::WinRT::ISystemMediaTransportControlsInterop},
};

pub struct Smtc(SystemMediaTransportControls);

impl Smtc {
    /// `on_button` is called from a Windows thread.
    pub fn new(hwnd: HWND, on_button: impl Fn(&'static str) + Send + 'static) -> Result<Self> {
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let c: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
        c.SetIsEnabled(false)?;
        c.SetIsPlayEnabled(true)?;
        c.SetIsPauseEnabled(true)?;
        c.SetIsStopEnabled(true)?;
        c.SetIsNextEnabled(true)?;
        c.SetIsPreviousEnabled(true)?;
        c.ButtonPressed(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                if let Some(a) = args.as_ref() {
                    match a.Button()? {
                        SystemMediaTransportControlsButton::Play => on_button("play"),
                        SystemMediaTransportControlsButton::Pause => on_button("pause"),
                        SystemMediaTransportControlsButton::Stop => on_button("stop"),
                        SystemMediaTransportControlsButton::Next => on_button("next"),
                        SystemMediaTransportControlsButton::Previous => on_button("previous"),
                        _ => {}
                    }
                }
                Ok(())
            },
        ))?;
        Ok(Smtc(c))
    }

    /// `info`: object passed by jellyfin-web to `NativeShell.updateMediaSession`.
    pub fn update(&self, info: &Value) -> Result<()> {
        let s = |k: &str| HSTRING::from(info[k].as_str().unwrap_or_default());
        self.0.SetIsEnabled(true)?;
        self.0.SetPlaybackStatus(if info["isPaused"] == Value::Bool(true) { MediaPlaybackStatus::Paused } else { MediaPlaybackStatus::Playing })?;
        let d = self.0.DisplayUpdater()?;
        d.SetType(MediaPlaybackType::Music)?;
        let p = d.MusicProperties()?;
        p.SetTitle(&s("title"))?;
        p.SetArtist(&s("artist"))?;
        p.SetAlbumTitle(&s("album"))?;
        if let Some(url) = info["imageUrl"].as_str().filter(|u| u.starts_with("http")) {
            if let Ok(uri) = Uri::CreateUri(&HSTRING::from(url)) {
                d.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
            }
        }
        d.Update()
    }

    pub fn hide(&self) {
        let _ = self.0.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        let _ = self.0.SetIsEnabled(false);
    }
}
