// Context menu during video playback. Elsewhere, jellyfin-web handles posters and the native side filters the Edge menu.
function installContextMenu(playbackManager) {
    const css = `
        .cnf-layer { position: fixed; inset: 0; z-index: 99999; }
        .cnf-menu { position: fixed; min-width: 15em; max-width: 26em; max-height: calc(100vh - 16px); overflow-y: auto; box-sizing: border-box;
            padding: .35em 0; background: #202020; color: #eee; border: 1px solid #3a3a3a; border-radius: .3em;
            box-shadow: 0 6px 24px rgba(0,0,0,.55); font-size: 15px; user-select: none; }
        .cnf-item { display: flex; align-items: center; gap: .7em; width: 100%; box-sizing: border-box; padding: .5em 1em .5em .7em;
            background: none; border: 0; color: inherit; font: inherit; text-align: left; cursor: pointer; }
        .cnf-item:focus, .cnf-item[aria-expanded=true] { background: #00a4dc; color: #fff; outline: 0; }
        .cnf-item .material-icons { font-size: 1.25em; width: 1.1em; flex: none; }
        .cnf-label { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
        .cnf-hint { opacity: .65; font-size: .88em; }
        .cnf-sep { height: 1px; margin: .35em 0; background: #3a3a3a; }`;
    let layer = null;

    const close = () => {
        if (!layer) return;
        layer.remove();
        layer = null;
        window.api.window.setMenuOpen(false);
    };

    const place = (menu, x, y, altX) => {
        const { offsetWidth: w, offsetHeight: h } = menu;
        if (x + w > innerWidth - 8) x = altX - w;
        menu.style.left = Math.max(8, x) + 'px';
        menu.style.top = Math.max(8, Math.min(y, innerHeight - h - 8)) + 'px';
    };

    function build(entries, parentButton) {
        const menu = document.createElement('div');
        menu.className = 'cnf-menu';
        menu.setAttribute('role', 'menu');
        menu.parentButton = parentButton;
        const closeSub = () => {
            menu.sub?.closeSub();
            menu.sub?.remove();
            menu.sub?.parentButton.setAttribute('aria-expanded', 'false');
            menu.sub = null;
        };
        menu.closeSub = closeSub;
        for (const e of entries) {
            if (!e) {
                menu.appendChild(document.createElement('div')).className = 'cnf-sep';
                continue;
            }
            const b = menu.appendChild(document.createElement('button'));
            b.className = 'cnf-item';
            b.setAttribute('role', 'menuitem');
            const add = (cls, text) => { const s = b.appendChild(document.createElement('span')); s.className = cls; s.textContent = text; };
            const icon = e.checked ? 'check' : e.icon;
            b.appendChild(document.createElement('span')).className = 'material-icons' + (icon ? ' ' + icon : '');
            add('cnf-label', e.label);
            if (e.hint) add('cnf-hint', e.hint);
            const open = (focus) => {
                if (menu.sub?.parentButton !== b) {
                    closeSub();
                    menu.sub = layer.appendChild(build(e.items, b));
                    b.setAttribute('aria-expanded', 'true');
                    const r = b.getBoundingClientRect();
                    place(menu.sub, r.right, r.top - 6, r.left);
                }
                if (focus) menu.sub.querySelector('button')?.focus();
            };
            if (e.items) {
                b.setAttribute('aria-haspopup', 'menu');
                b.setAttribute('aria-expanded', 'false');
                b.appendChild(document.createElement('span')).className = 'material-icons chevron_right';
                b.openSub = open;
            }
            b.addEventListener('pointerenter', () => {
                b.focus();
                if (e.items) open(false); else closeSub();
            });
            b.addEventListener('click', () => {
                if (e.items) return open(true);
                close();
                e.run();
            });
        }
        return menu;
    }

    function entries(player) {
        const pm = playbackManager;
        const streams = (list, current, set) => list.map(s => ({
            label: s.DisplayTitle || s.Title || s.Language || `Track ${s.Index}`, checked: s.Index === current, run: () => set(s.Index)
        }));
        const audio = pm.audioTracks(player);
        const subs = pm.subtitleTracks(player);
        const sub = pm.getSubtitleStreamIndex(player) ?? -1;
        const rate = pm.getPlaybackRate(player);
        const fullscreen = jmpInfo.settings.main.fullscreen;
        const paused = player.paused();
        return [
            { icon: paused ? 'play_arrow' : 'pause', label: paused ? 'Play' : 'Pause', run: () => pm.playPause(player) },
            { icon: 'skip_previous', label: 'Previous', run: () => pm.previousTrack(player) },
            { icon: 'skip_next', label: 'Next', run: () => pm.nextTrack(player) },
            null,
            audio.length > 0 && { icon: 'audiotrack', label: 'Audio', items: streams(audio, pm.getAudioStreamIndex(player), i => pm.setAudioStreamIndex(i, player)) },
            subs.length > 0 && {
                icon: 'closed_caption', label: 'Subtitles', items: [
                    { label: 'None', checked: sub === -1, run: () => pm.setSubtitleStreamIndex(-1, player) },
                    ...streams(subs, sub, i => pm.setSubtitleStreamIndex(i, player))
                ]
            },
            { icon: 'speed', label: 'Speed', hint: `${rate}x`, items: player.getSupportedPlaybackRates().map(r => ({ label: r.name, checked: r.id === rate, run: () => pm.setPlaybackRate(r.id, player) })) },
            { icon: 'aspect_ratio', label: 'Aspect ratio', items: player.getSupportedAspectRatios().map(r => ({ label: r.name, checked: r.selected, run: () => pm.setAspectRatio(r.id, player) })) },
            null,
            { icon: fullscreen ? 'fullscreen_exit' : 'fullscreen', label: fullscreen ? 'Exit fullscreen' : 'Fullscreen', hint: 'F11', run: () => window.api.window.toggleFullscreen() },
            { icon: 'settings', label: 'Conefin settings', run: () => showSettingsModal() },
            { icon: 'stop', label: 'Stop playback', run: () => pm.stop(player) }
        ].filter(e => e !== false);
    }

    function onKey(ev) {
        ev.stopPropagation();
        const b = document.activeElement;
        const menu = b?.closest?.('.cnf-menu') || layer.firstElementChild;
        const items = [...menu.querySelectorAll('.cnf-item')];
        const go = (i) => items[(i + items.length) % items.length].focus();
        switch (ev.key) {
            case 'ArrowDown': go(items.indexOf(b) + 1); break;
            case 'ArrowUp': go(items.includes(b) ? items.indexOf(b) - 1 : -1); break;
            case 'ArrowRight': b?.openSub?.(true); break;
            case 'ArrowLeft': if (menu.parentButton) { menu.parentButton.focus(); menu.parentButton.closest('.cnf-menu').closeSub(); } break;
            case 'Escape': case 'Tab': close(); break;
            default: return;
        }
        ev.preventDefault();
    }

    function show(x, y, player) {
        close();
        if (!document.getElementById('cnf-style')) {
            const style = document.head.appendChild(document.createElement('style'));
            style.id = 'cnf-style';
            style.textContent = css;
        }
        layer = document.createElement('div');
        layer.className = 'cnf-layer';
        layer.tabIndex = -1;
        // Clicking outside closes the menu without pausing the video.
        layer.addEventListener('pointerdown', (e) => { if (e.target === layer) e.preventDefault(); });
        layer.addEventListener('click', (e) => { if (e.target === layer) close(); });
        for (const t of ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'click', 'dblclick', 'wheel']) {
            layer.addEventListener(t, (e) => e.stopPropagation());
        }
        layer.addEventListener('keydown', onKey);
        document.body.appendChild(layer);
        place(layer.appendChild(build(entries(player))), x, y, x);
        layer.focus();
        window.api.window.setMenuOpen(true);
    }

    window.addEventListener('contextmenu', (e) => {
        const player = playbackManager.getCurrentPlayer();
        const onVideo = player?.id === 'vlcvideoplayer' && location.hash.startsWith('#/video');
        if (!onVideo || e.target.closest?.('input, textarea, .dialogContainer')) return;
        e.preventDefault();
        e.stopPropagation();
        show(e.clientX, e.clientY, player);
    }, true);
    window.addEventListener('hashchange', close);
    window.api.player.finished.connect(close);
}
