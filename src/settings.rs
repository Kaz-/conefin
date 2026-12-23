//! Settings: %LOCALAPPDATA%\Conefin\settings.json, with sections and descriptions in the format the web interface expects.
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub struct Settings {
    path: PathBuf,
    pub values: Value,
}

fn defaults() -> Value {
    json!({
        "main": { "userWebClient": "", "fullscreen": false, "startFullscreen": false },
        "video": { "hardwareDecoding": true, "default_playback_speed": 1.0, "aspect": "normal" },
        "audio": { "passthrough": false },
        "vlc": { "subtitleScale": 100, "useVlcConfig": false },
        "window": { "placement": null }
    })
}

pub fn descriptions() -> Value {
    let opt = |v: Value, t: &str| json!({"value": v, "title": t});
    json!({
        "main": [
            {"key": "startFullscreen", "displayName": "Start in fullscreen"}
        ],
        "video": [
            {"key": "hardwareDecoding", "displayName": "Hardware decoding (GPU)",
             "help": "Same default as VLC. Turn it off if you see picture glitches. Applies from the next playback."},
            {"key": "default_playback_speed", "displayName": "Default playback speed", "options": [
                opt(json!(0.75), "0.75x"), opt(json!(1.0), "1x"), opt(json!(1.25), "1.25x"), opt(json!(1.5), "1.5x"), opt(json!(2.0), "2x")]},
            {"key": "aspect", "hidden": true, "options": [
                opt(json!("normal"), "video.aspect.normal"), opt(json!("zoom"), "video.aspect.zoom"), opt(json!("stretch"), "video.aspect.stretch"),
                opt(json!("16:9"), "16:9"), opt(json!("4:3"), "4:3")]}
        ],
        "audio": [
            {"key": "passthrough", "displayName": "Pass Dolby / DTS through to the receiver (S/PDIF, HDMI)"}
        ],
        "vlc": [
            {"key": "subtitleScale", "displayName": "Subtitle size", "options": [
                opt(json!(60), "Very small"), opt(json!(80), "Small"), opt(json!(100), "Normal"), opt(json!(130), "Large"), opt(json!(170), "Very large")]},
            {"key": "useVlcConfig", "displayName": "Use your VLC preferences",
             "help": "Applies the VLC configuration file (subtitles, audio, filters...)."}
        ]
    })
}

pub fn sections() -> Value {
    json!([
        {"key": "main", "title": "Application", "order": 0},
        {"key": "video", "title": "Video", "order": 1},
        {"key": "audio", "title": "Audio", "order": 2},
        {"key": "vlc", "title": "VLC", "order": 3}
    ])
}

/// Takes known values whose type matches and ignores the rest.
fn merge(base: &mut Value, saved: &Value) {
    for (section, keys) in base.as_object_mut().unwrap() {
        for (key, v) in keys.as_object_mut().unwrap() {
            if let Some(s) = saved.get(section).and_then(|x| x.get(key)) {
                if v.is_null() || std::mem::discriminant(v) == std::mem::discriminant(s) {
                    *v = s.clone();
                }
            }
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("settings.json");
        let mut values = defaults();
        if let Some(saved) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            merge(&mut values, &saved);
        }
        values["main"]["fullscreen"] = json!(false);
        Settings { path, values }
    }

    pub fn get(&self, section: &str, key: &str) -> &Value {
        &self.values[section][key]
    }

    pub fn str(&self, section: &str, key: &str) -> String {
        self.get(section, key).as_str().unwrap_or_default().into()
    }

    pub fn bool(&self, section: &str, key: &str) -> bool {
        self.get(section, key).as_bool().unwrap_or(false)
    }

    /// False if the setting does not exist or has the wrong type.
    pub fn set(&mut self, section: &str, key: &str, value: Value) -> bool {
        let Some(v) = self.values.get_mut(section).and_then(|s| s.get_mut(key)) else { return false };
        if !v.is_null() && std::mem::discriminant(v) != std::mem::discriminant(&value) {
            return false;
        }
        *v = value;
        self.save();
        true
    }

    fn save(&self) {
        // Write then rename: a sudden stop never leaves a truncated file.
        let tmp = self.path.with_extension("tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(&self.values).unwrap()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    /// Settings passed to the page.
    pub fn for_web(&self) -> Value {
        let mut m: Map<String, Value> = self.values.as_object().unwrap().clone();
        m.remove("window");
        Value::Object(m)
    }
}

/// "scheme://host:port" of an http(s) address, in lowercase.
pub fn origin(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let (scheme, rest) = lower.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split(['/', '?', '#', '\\']).next()?;
    if host.is_empty() || host.contains('@') {
        return None;
    }
    let host = host.strip_suffix(if scheme == "http" { ":80" } else { ":443" }).unwrap_or(host);
    Some(format!("{scheme}://{host}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(origin("https://Ex.fr:443/jellyfin/web/#/home").as_deref(), Some("https://ex.fr"));
        assert_eq!(origin("http://10.0.0.1:8096").as_deref(), Some("http://10.0.0.1:8096"));
        assert_ne!(origin("https://ex.fr.evil.com/"), origin("https://ex.fr/"));
        assert_eq!(origin("https://ex.fr@evil.com/"), None);
        assert_eq!(origin("file:///c:/x"), None);
        assert_eq!(origin("about:blank"), None);
    }

    #[test]
    fn merge_ignores_bad_types() {
        let mut v = defaults();
        merge(&mut v, &json!({"video": {"hardwareDecoding": "oui", "aspect": "zoom"}, "x": 1}));
        assert_eq!(v["video"]["hardwareDecoding"], json!(true));
        assert_eq!(v["video"]["aspect"], json!("zoom"));
    }
}
