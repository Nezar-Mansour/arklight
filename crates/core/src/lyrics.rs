//! Timestamped LRC lyrics parsing and active-line lookup for live synced media lyrics (LRCLIB).

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    /// Start timestamp in seconds.
    pub at: f64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncedLyrics {
    pub key: String,
    pub lines: Vec<LyricLine>,
}

impl SyncedLyrics {
    /// Return `(prev, current, next)` lyric lines at playback position `secs`.
    pub fn around(&self, secs: f64) -> Option<(Option<&str>, &str, Option<&str>)> {
        if self.lines.is_empty() {
            return None;
        }
        let pos = self.lines.partition_point(|l| l.at <= secs + 0.15);
        if pos == 0 {
            let next = self.lines.first().map(|l| l.text.as_str());
            return next.map(|n| (None, "", Some(n)));
        }
        let idx = pos - 1;
        let prev = idx.checked_sub(1).and_then(|i| self.lines.get(i)).map(|l| l.text.as_str());
        let cur = self.lines[idx].text.as_str();
        let next = self.lines.get(idx + 1).map(|l| l.text.as_str());
        Some((prev, cur, next))
    }

    /// Return the single currently active non-empty line (or next upcoming line if in an intro).
    pub fn current(&self, secs: f64) -> Option<&str> {
        let (_, cur, next) = self.around(secs)?;
        if !cur.is_empty() {
            Some(cur)
        } else {
            next.filter(|s| !s.is_empty())
        }
    }
}

/// Build the LRCLIB lookup URL for a playing track.
pub fn lrclib_url(title: &str, artist: &str, duration: f64) -> Option<String> {
    let title = clean_title(title);
    let artist = artist.trim();
    if title.is_empty() {
        return None;
    }
    let mut url = format!(
        "https://lrclib.net/api/get?track_name={}",
        crate::search::encode(&title)
    );
    if !artist.is_empty() {
        url.push_str("&artist_name=");
        url.push_str(&crate::search::encode(artist));
    }
    if (15.0..=3600.0).contains(&duration) {
        url.push_str(&format!("&duration={}", duration.round() as u32));
    }
    Some(url)
}

/// Strip common video/streaming suffixes like `(Official Video)` or `[Lyrics]` for cleaner LRCLIB hits.
fn clean_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for suffix in [
        " (Official Music Video)",
        " (Official Video)",
        " (Official Audio)",
        " [Official Video]",
        " [Official Audio]",
        " (Lyrics)",
        " [Lyrics]",
        " (Lyric Video)",
    ] {
        if let Some(pos) = s.to_ascii_lowercase().find(&suffix.to_ascii_lowercase()) {
            s.truncate(pos);
        }
    }
    s.trim().to_string()
}

/// Parse an LRCLIB JSON response into sorted timestamped `LyricLine`s.
pub fn parse_lrclib(key: String, json: &str) -> Option<SyncedLyrics> {
    let v: Value = serde_json::from_str(json).ok()?;
    let synced = v["syncedLyrics"].as_str()?;
    let lines = parse_lrc(synced);
    (!lines.is_empty()).then_some(SyncedLyrics { key, lines })
}

/// Parse standard `[mm:ss.xx]` or `[mm:ss.xxx]` LRC text into sorted `LyricLine` entries.
pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw_line in lrc.lines() {
        let mut rest = raw_line.trim();
        let mut times = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some((tag, tail)) = after_open.split_once(']') else { break };
            if let Some(secs) = parse_timestamp(tag) {
                times.push(secs);
                rest = tail.trim_start();
            } else {
                break;
            }
        }
        let text = rest.trim();
        if times.is_empty() {
            continue;
        }
        for at in times {
            out.push(LyricLine { at, text: text.to_string() });
        }
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    // Collapse consecutive blank lines.
    out.dedup_by(|a, b| a.text.is_empty() && b.text.is_empty() && (a.at - b.at).abs() < 0.5);
    out
}

fn parse_timestamp(tag: &str) -> Option<f64> {
    let (m, s) = tag.split_once(':')?;
    let mins: f64 = m.trim().parse().ok()?;
    let secs: f64 = s.trim().parse().ok()?;
    (mins >= 0.0 && (0.0..60.0).contains(&secs)).then_some(mins * 60.0 + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_tracks_playback_position() {
        let lrc = "[00:05.00] First line\n[00:12.50][00:30.00] Chorus line\n[00:20.00] Second verse\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].text, "Chorus line");
        assert_eq!(lines[2].text, "Second verse");
        assert_eq!(lines[3].text, "Chorus line");
        let synced = SyncedLyrics { key: "k".into(), lines };
        assert_eq!(synced.current(2.0), Some("First line"));
        assert_eq!(synced.current(6.0), Some("First line"));
        assert_eq!(synced.around(14.0), Some((Some("First line"), "Chorus line", Some("Second verse"))));
        assert_eq!(synced.current(31.0), Some("Chorus line"));
    }

    #[test]
    fn cleans_video_suffixes_for_lrclib_query() {
        let url = lrclib_url("Midnight City (Official Video)", "M83", 243.2).unwrap();
        assert!(url.contains("track_name=Midnight%20City"));
        assert!(url.contains("artist_name=M83"));
        assert!(url.contains("duration=243"));
    }
}
