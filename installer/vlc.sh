#!/bin/bash
# Prepares dist/vlc: the official VLC (verified archive), minus what is not needed to play a Jellyfin stream.
set -euo pipefail
cd "$(dirname "$0")/.."
V=3.0.24
SHA=fcf30850371ad10c9373cc4f0f4501e7dee49e3e9ae9f20c72fb2661a1ca6323
zip="${XDG_CACHE_HOME:-$HOME/.cache}/conefin-vlc/vlc-$V-win64.zip"
if [ ! -f "$zip" ]; then
  mkdir -p "$(dirname "$zip")"
  curl -fL -o "$zip.part" "https://get.videolan.org/vlc/$V/win64/vlc-$V-win64.zip"
  mv "$zip.part" "$zip"
fi
echo "$SHA  $zip" | sha256sum -c --quiet
rm -rf dist/vlc dist/vlc-tmp
mkdir -p dist/vlc-tmp
r="vlc-$V"
unzip -q "$zip" "$r/libvlc.dll" "$r/libvlccore.dll" "$r/vlc-cache-gen.exe" "$r/COPYING.txt" "$r/AUTHORS.txt" "$r/hrtfs/*" "$r/plugins/*" -d dist/vlc-tmp
mv "dist/vlc-tmp/$r" dist/vlc
rmdir dist/vlc-tmp
cd dist/vlc/plugins
# Interface, streaming output, encoding, visualizations, network discovery.
rm -rf gui lua control access_output stream_out mux visualization services_discovery video_splitter
rm -f codec/lib{x264,x265,x26410b,twolame,fluidsynth}_plugin.dll
# Discs, capture and protocols Jellyfin does not use.
rm -f access/lib{vnc,access_srt,rist,dcp,libbluray,dvdnav,dvdread,cdda,vcd,dtv,dshow,screen,satip,smb,sftp,live555,access_mms,access_realrtsp,rtp,udp,tcp,ftp,nfs,decklink,linsys*}_plugin.dll
rm -f access/libbluray-*.jar
rm -f demux/lib{sid,gme,mod,dmxmus,demux_chromecast}_plugin.dll misc/lib{audioscrobbler,vod_rtsp,addonsvorepository,addonsfsstorage}_plugin.dll
