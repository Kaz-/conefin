<p align="center">
  <img src="docs/icon.png" width="112" alt="Conefin icon: a striped purple and blue fin above a wave">
</p>
<h1 align="center">Conefin</h1>
<p align="center">A lightweight Jellyfin client for Windows that plays everything with VLC.</p>

![Right-click menu over a playing video](docs/menu.png)

Conefin shows your server's own Jellyfin web interface and hands playback over to **libvlc**, the engine behind VLC.
If you want the VLC experience inside Jellyfin, this is for you.

## Features

- **The Jellyfin interface you already know**, straight from your server
- **VLC playback engine included**: no separate VLC install, broad format support, hardware decoding
- **Progress sync**: resume position, watched status and next episode
- **Audio and subtitle tracks**, embedded or external, plus playback speed and aspect ratio
- **Right-click menu** during playback
- **Recovers from network dropouts** and resumes where it stopped
- **Small**: a native Rust app using the WebView2 runtime already present on Windows 11, not a bundled browser

![Home screen](docs/home.png)

## Install

1. Download `Conefin-Setup.exe` from the [latest release](https://github.com/Kaz-/conefin/releases/latest).
2. Run it. No administrator rights needed.
3. Enter the address of your Jellyfin server.

The installer is not code-signed, so Windows SmartScreen may show a warning: choose *More info*, then *Run anyway*.

**Requirements:** 64-bit Windows 10 or 11, and [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)
(already included in Windows 11). Tested with Jellyfin 10.11 and 12.4.

To update, run the new installer over the old version; your settings are kept. To uninstall, use the Windows settings.

`Conefin.exe` is also available on its own, without an installer. It then uses the 64-bit VLC 3 installed on your PC.

## Shortcuts

| Key | Action |
| --- | --- |
| `F11` | Toggle fullscreen |
| `Esc` | Leave fullscreen |
| Right-click | Playback menu |

The usual Jellyfin web shortcuts work too.

## Known limitations

- Windows only, [for now](#why-windows-only).
- The interface language of Conefin's own menus is English. Jellyfin itself uses your language.
- Over HTTPS, the position does not advance for videos that have no audio track at all.
- Keyboard media keys are supported but have had little testing.

## Why Windows only?

Conefin is a small personal project. I was not satisfied with Jellyfin Media Player, and I was so used to watching
everything in VLC that I wanted the same experience, playback quality and stability in my Jellyfin.

I use Windows, so I went for the simplest thing that worked there: WebView2 for the interface, and DirectComposition
to layer it over the video. Both are Windows components.

Porting it is possible, but it is real work. The window, the web view and the media controls would have to be rewritten
for each system. macOS looks doable. Linux is harder, mainly because VLC 3 does not embed well under Wayland.

For now, Conefin stays Windows only. If there is strong demand, I will look into bringing it to other platforms:
feel free to [open an issue](https://github.com/Kaz-/conefin/issues) to say so.

## How it works

| Path | Role |
| --- | --- |
| `src/main.rs` | Win32 window, with a transparent WebView2 composited over the video (DirectComposition); fullscreen, mouse, keyboard |
| `src/vlc.rs` | libvlc on a dedicated thread, network recovery |
| `src/smtc.rs` | Windows media controls |
| `src/settings.rs` | Settings, stored in `%LOCALAPPDATA%\Conefin\settings.json` |
| `web/` | JavaScript bridge, context menu and Jellyfin player plugins |
| `installer/` | NSIS installer and the VLC packaging script |

The native side only accepts messages from the server you chose. Links to other sites open in your browser.

## Building from Linux or WSL

You need Rust with the `x86_64-pc-windows-msvc` target, `lld-link`, `llvm-rc-18`, NSIS 3 (`makensis`), `curl` and `unzip`.

Create a `winlibs` folder at the root of the project, with three links to the x64 libraries from Visual Studio Build Tools and the Windows SDK:

| Link | Target |
| --- | --- |
| `winlibs/msvc` | `VC\Tools\MSVC\<version>\lib\x64` |
| `winlibs/um` | `Windows Kits\10\Lib\<version>\um\x64` |
| `winlibs/ucrt` | `Windows Kits\10\Lib\<version>\ucrt\x64` |

Then:

```sh
cargo build --release    # the executable only
installer/build.sh       # dist/Conefin.exe and dist/Conefin-Setup.exe
```

`installer/vlc.sh` downloads the official VLC archive, checks its SHA-256 and leaves out the modules Conefin does not need.

Environment variables for development:

- `CONEFIN_DEVTOOLS=1`: developer tools (F12)
- `CONEFIN_DATA=<folder>`: use another data folder
- `CONEFIN_TEST=1`: off-screen, muted window that never takes focus

## Credits and license

Conefin is released under the [GPL-2.0](LICENSE).

- The bridge and player plugins are adapted from [jellyfin-desktop](https://github.com/jellyfin/jellyfin-desktop) (GPL-2.0).
- The installer includes unmodified files from [VLC](https://www.videolan.org/vlc/); its license is installed in `vlc\COPYING.txt` and its source code is available [from VideoLAN](https://get.videolan.org/vlc/).
- Screenshots show *Big Buck Bunny* and *Sintel*, © Blender Foundation, [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).

This is an independent project, not affiliated with or endorsed by Jellyfin or VideoLAN.
