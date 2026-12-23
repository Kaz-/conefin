// Bridge between jellyfin-web and the native side: provides window.api, window.jmpInfo and window.NativeShell.
// __JMPINFO__ is replaced by the native side every time the script is registered.
// No navigator.mediaSession => jellyfin-web uses NativeShell.updateMediaSession (Windows media keys).
delete Navigator.prototype.mediaSession;

const jmpInfo = window.jmpInfo = __JMPINFO__;
jmpInfo.userAgent = navigator.userAgent;
jmpInfo.settingsUpdate = [];
jmpInfo.settingsDescriptionsUpdate = [];

const post = (msg) => window.chrome.webview.postMessage(msg);
const callbacks = new Map();
let nextCallback = 1;

function call(method, args) {
    const last = args[args.length - 1];
    if (typeof last === 'function') {
        const id = nextCallback++;
        callbacks.set(id, last);
        post({ m: method, a: args.slice(0, -1), id });
    } else {
        post({ m: method, a: args });
    }
}

const signals = {};
class Signal {
    constructor() { this.handlers = []; }
    connect(fn) { this.handlers.push(fn); }
    disconnect(fn) { this.handlers = this.handlers.filter(h => h !== fn); }
    emit(args) {
        for (const h of [...this.handlers]) {
            try { h(...args); } catch (e) { console.error('[Conefin]', e); }
        }
    }
}

function makeApi(name, signalNames, methods) {
    const o = {};
    for (const s of signalNames) o[s] = signals[`${name}.${s}`] = new Signal();
    for (const m of methods) o[m] = (...args) => call(`${name}.${m}`, args);
    return o;
}

window.api = {
    player: makeApi('player',
        ['playing', 'positionUpdate', 'finished', 'updateDuration', 'error', 'paused', 'buffering', 'bufferedRangesUpdated',
            'canceled', 'stopped', 'stateChanged', 'videoPlaybackActive', 'windowVisible', 'onVideoRecangleChanged', 'onMetaData'],
        ['load', 'play', 'pause', 'stop', 'seekTo', 'getPosition', 'getStats', 'setVolume', 'setMuted', 'setPlaybackRate',
            'setAudioStream', 'setSubtitleStream', 'setSubtitleDelay', 'setVideoRectangle']),
    system: makeApi('system', [], ['exit', 'openExternalUrl', 'connect', 'changeServer', 'updateMediaSession', 'hideMediaSession']),
    window: makeApi('window', [], ['setCursorVisibility', 'toggleFullscreen', 'setMenuOpen']),
    input: makeApi('input', ['hostInput'], []),
    settings: makeApi('settings', ['sectionValueUpdate'], ['setValue'])
};
window.api.player.notifyRateChange = () => {};
window.api.input.executeActions = (actions) => {
    if (actions.includes('host:fullscreen')) window.api.window.toggleFullscreen();
};
window.apiPromise = Promise.resolve(window.api);
window.initCompleted = Promise.resolve();

window.chrome.webview.addEventListener('message', ({ data }) => {
    if (data.cb) {
        const fn = callbacks.get(data.cb);
        callbacks.delete(data.cb);
        fn?.(data.r);
    } else {
        signals[data.sig]?.emit(data.a);
    }
});

// Settings: synchronous reads, writes forwarded to the native side.
const rawSettings = jmpInfo.settings;
jmpInfo.settings = {};
for (const section of Object.keys(rawSettings)) {
    jmpInfo.settings[section] = {};
    for (const key of Object.keys(rawSettings[section])) {
        Object.defineProperty(jmpInfo.settings[section], key, {
            enumerable: true,
            get: () => rawSettings[section][key],
            set: (value) => {
                rawSettings[section][key] = value;
                window.api.settings.setValue(section, key, value);
            }
        });
    }
}
window.api.settings.sectionValueUpdate.connect((section, data) => {
    Object.assign(rawSettings[section], data);
    for (const fn of jmpInfo.settingsUpdate) fn(section, data);
});

const features = ['filedownload', 'displaylanguage', 'htmlaudioautoplay', 'htmlvideoautoplay', 'externallinks',
    'clientsettings', 'multiserver', 'exitmenu', 'remotecontrol', 'fullscreenchange', 'remotevideo', 'displaymode',
    'screensaver', 'fileinput'];

function getDeviceProfile() {
    const embed = ['srt', 'subrip', 'ass', 'ssa', 'sub', 'smi', 'vtt', 'webvtt', 'mov_text', 'pgs', 'pgssub', 'dvdsub', 'dvbsub'];
    const external = ['srt', 'ass', 'ssa', 'sub', 'smi', 'vtt'];
    return {
        Name: 'Conefin',
        MaxStaticBitrate: 1000000000,
        MusicStreamingTranscodingBitrate: 1280000,
        TimelineOffsetSeconds: 5,
        DirectPlayProfiles: [{ Type: 'Video' }, { Type: 'Audio' }, { Type: 'Photo' }],
        TranscodingProfiles: [
            { Type: 'Audio', Container: 'mp3', AudioCodec: 'mp3', Protocol: 'http', Context: 'Streaming' },
            {
                Container: 'ts', Type: 'Video', Protocol: 'hls',
                AudioCodec: 'aac,mp3,ac3,opus,vorbis', VideoCodec: 'h264,mpeg4,mpeg2video', MaxAudioChannels: '6'
            },
            { Container: 'jpeg', Type: 'Photo' }
        ],
        ResponseProfiles: [],
        ContainerProfiles: [],
        CodecProfiles: [],
        SubtitleProfiles: [
            ...external.map(Format => ({ Format, Method: 'External' })),
            ...embed.map(Format => ({ Format, Method: 'Embed' }))
        ]
    };
}

const plugins = ['vlcVideoPlayer', 'vlcAudioPlayer', 'conefinInput'];
for (const p of plugins) window[p] = () => window['_' + p];

window.NativeShell = {
    openUrl: (url) => window.api.system.openExternalUrl(url),
    downloadFile: (info) => window.api.system.openExternalUrl(info.url),
    openClientSettings: () => showSettingsModal(),
    getPlugins: () => plugins,
    updateMediaSession: (info) => window.api.system.updateMediaSession(info),
    hideMediaSession: () => window.api.system.hideMediaSession(),
    AppHost: {
        init: () => Promise.resolve({ deviceName: jmpInfo.deviceName, appName: 'Conefin', appVersion: jmpInfo.version }),
        getDefaultLayout: () => 'desktop',
        supports: (command) => features.includes(command.toLowerCase()),
        getDeviceProfile,
        getSyncProfile: getDeviceProfile,
        appName: () => 'Conefin',
        appVersion: () => jmpInfo.version,
        deviceName: () => jmpInfo.deviceName,
        exit: () => window.api.system.exit()
    }
};

// Commands coming from Windows (media keys, window closing) and fullscreen tracking.
window._conefinInput = class {
    constructor({ playbackManager }) {
        this.name = 'Conefin Input';
        this.type = 'input';
        this.id = 'conefinInput';
        const commands = {
            play: (p) => playbackManager.unpause(p),
            pause: (p) => playbackManager.pause(p),
            stop: (p) => playbackManager.stop(p),
            next: (p) => playbackManager.nextTrack(p),
            previous: (p) => playbackManager.previousTrack(p),
            // Window closing: do not stop another device being controlled remotely.
            close: (p) => p.isLocalPlayer && playbackManager.stop(p)
        };
        window.api.input.hostInput.connect((command) => {
            const player = playbackManager.getCurrentPlayer();
            if (player) commands[command]?.(player);
        });
        // jellyfin-web only publishes music to the media controls: add video.
        const publish = (isPaused) => {
            const player = playbackManager.getCurrentPlayer();
            if (!player?.isLocalPlayer) return;
            const item = playbackManager.getPlayerState(player).NowPlayingItem;
            if (item?.MediaType === 'Video') {
                window.api.system.updateMediaSession({ title: item.Name, artist: item.SeriesName || '', isPaused });
            }
        };
        window.api.player.playing.connect(() => publish(false));
        window.api.player.paused.connect(() => publish(true));

        installContextMenu(playbackManager);

        // VLC can also delay embedded subtitles, not just external ones.
        const canOffset = playbackManager.canHandleOffsetOnCurrentSubtitle;
        playbackManager.canHandleOffsetOnCurrentSubtitle = (p) =>
            (p || playbackManager.getCurrentPlayer())?.id === 'vlcvideoplayer'
                ? playbackManager.getSubtitleStreamIndex(p) !== -1
                : canOffset.call(playbackManager, p);

        let fullscreen = jmpInfo.settings.main.fullscreen;
        jmpInfo.settingsUpdate.push(() => {
            if (fullscreen === jmpInfo.settings.main.fullscreen) return;
            fullscreen = jmpInfo.settings.main.fullscreen;
            const player = playbackManager.getCurrentPlayer();
            if (player) window.Events.trigger(player, 'fullscreenchange');
        });
    }
};

document.addEventListener('DOMContentLoaded', () => {
    let hidden = false;
    new MutationObserver(() => {
        const idle = document.body.classList.contains('mouseIdle');
        if (idle !== hidden) {
            hidden = idle;
            window.api.window.setCursorVisibility(!idle);
        }
    }).observe(document.body, { attributes: true, attributeFilter: ['class'] });
});
