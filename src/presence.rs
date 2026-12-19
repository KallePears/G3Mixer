use discord_rich_presence::activity::{
    Activity, ActivityType, Assets, StatusDisplayType, Timestamps,
};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ureq::Agent;
use windows::core::Result;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as SessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};

const DISCORD_APP_ID: &str = "1578883059233595525";
const WINDOWS_EPOCH: i64 = 116_444_736_000_000_000;

#[derive(Clone, Serialize, PartialEq)]
pub struct Song {
    title: String,
    artist: String,
    album: String,
    cover: Option<String>,
    #[serde(skip)]
    times: Option<(i64, i64)>,
}

pub fn spawn(enabled: Arc<AtomicBool>, updates: Sender<Option<Song>>) {
    thread::spawn(move || {
        while run(&enabled, &updates).is_err() {
            thread::sleep(Duration::from_secs(10));
        }
    });
}

fn run(enabled: &AtomicBool, updates: &Sender<Option<Song>>) -> Result<()> {
    let manager = SessionManager::RequestAsync()?.get()?;
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let mut covers: HashMap<(String, String), Option<String>> = HashMap::new();
    let mut discord: Option<DiscordIpcClient> = None;
    let mut shown: Option<Song> = None;
    let mut sent: Option<Song> = None;

    loop {
        thread::sleep(Duration::from_secs(2));

        if !enabled.load(Ordering::Relaxed) {
            if let Some(mut client) = discord.take() {
                let _ = client.clear_activity();
                let _ = client.close();
            }
            if shown.take().is_some() {
                let _ = updates.send(None);
            }
            continue;
        }

        let mut now = read_tidal(&manager).unwrap_or_default();
        if let Some(song) = &mut now {
            song.cover = covers
                .entry((song.artist.clone(), song.album.clone()))
                .or_insert_with(|| cover_url(&agent, &song.artist, &song.album))
                .clone();
        }

        if changed(&shown, &now) {
            let _ = updates.send(now.clone());
            shown = now.clone();
        }

        if discord.is_none() {
            let mut client = DiscordIpcClient::new(DISCORD_APP_ID);
            if client.connect().is_err() {
                continue;
            }
            discord = Some(client);
            sent = None;
        }

        if !changed(&sent, &now) {
            continue;
        }

        let Some(client) = discord.as_mut() else {
            continue;
        };
        let result = match &now {
            Some(song) => client.set_activity(activity(song)),
            None => client.clear_activity(),
        };
        if result.is_ok() {
            sent = now;
        } else {
            let _ = client.close();
            discord = None;
        }
    }
}

fn read_tidal(manager: &SessionManager) -> Result<Option<Song>> {
    let sessions = manager.GetSessions()?;
    for i in 0..sessions.Size()? {
        let session = sessions.GetAt(i)?;
        if !session
            .SourceAppUserModelId()?
            .to_string()
            .to_lowercase()
            .contains("tidal")
        {
            continue;
        }
        if session.GetPlaybackInfo()?.PlaybackStatus()? != PlaybackStatus::Playing {
            return Ok(None);
        }
        let props = session.TryGetMediaPropertiesAsync()?.get()?;
        let title = props.Title()?.to_string();
        if title.trim().is_empty() {
            return Ok(None);
        }
        return Ok(Some(Song {
            title,
            artist: props.Artist()?.to_string(),
            album: props.AlbumTitle()?.to_string(),
            cover: None,
            times: times(&session).unwrap_or(None),
        }));
    }
    Ok(None)
}

fn times(session: &Session) -> Result<Option<(i64, i64)>> {
    let t = session.GetTimelineProperties()?;
    let start = t.StartTime()?.Duration;
    let length = (t.EndTime()?.Duration - start) / 10_000;
    if length <= 0 {
        return Ok(None);
    }
    let now = unix_ms();
    let mut position = (t.Position()?.Duration - start) / 10_000;
    let updated = t.LastUpdatedTime()?.UniversalTime;
    if updated > 0 {
        position += (now - (updated - WINDOWS_EPOCH) / 10_000).max(0);
    }
    let started = now - position.clamp(0, length);
    Ok(Some((started, started + length)))
}

fn changed(old: &Option<Song>, new: &Option<Song>) -> bool {
    let (Some(a), Some(b)) = (old, new) else {
        return old.is_some() != new.is_some();
    };
    let seeked = match (a.times, b.times) {
        (Some((x, _)), Some((y, _))) => (x - y).abs() > 3_000,
        (x, y) => x.is_some() != y.is_some(),
    };
    a.title != b.title || a.artist != b.artist || a.album != b.album || a.cover != b.cover || seeked
}

fn activity(song: &Song) -> Activity<'static> {
    let mut activity = Activity::new()
        .activity_type(ActivityType::Listening)
        .status_display_type(StatusDisplayType::Details);
    if let Some(title) = fit(&song.title) {
        activity = activity.details(title);
    }
    if let Some(artist) = fit(&song.artist) {
        activity = activity.state(format!("by {artist}"));
    }
    let image = song.cover.as_deref().unwrap_or("tidal").to_string();
    let mut assets = Assets::new().large_image(image);
    if let Some(album) = fit(&song.album) {
        assets = assets.large_text(album);
    }
    activity = activity.assets(assets);
    if let Some((start, end)) = song.times {
        activity = activity.timestamps(Timestamps::new().start(start).end(end));
    }
    activity
}

fn cover_url(agent: &Agent, artist: &str, album: &str) -> Option<String> {
    let album = album.trim();
    if album.is_empty() {
        return None;
    }
    let artist = main_artist(artist);
    let short = album.split(" (").next()?.split(" [").next()?.trim();
    let mut names = vec![album];
    if short != album && !short.is_empty() {
        names.push(short);
    }
    names
        .iter()
        .find_map(|name| deezer_cover(agent, artist, name))
        .or_else(|| {
            names
                .iter()
                .find_map(|name| musicbrainz_cover(agent, artist, name))
        })
}

fn main_artist(artist: &str) -> &str {
    let artist = artist.trim();
    [", ", " feat. ", " feat ", " ft. ", " featuring "]
        .iter()
        .filter_map(|sep| artist.find(sep))
        .min()
        .map_or(artist, |end| &artist[..end])
}

fn simplify(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn deezer_cover(agent: &Agent, artist: &str, album: &str) -> Option<String> {
    let query = format!(
        "artist:\"{}\" album:\"{}\"",
        artist.replace('"', ""),
        album.replace('"', "")
    );
    let json: Value = agent
        .get("https://api.deezer.com/search/album")
        .query("q", &query)
        .query("limit", "10")
        .call()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;
    let results = json["data"].as_array()?;
    let wanted = simplify(album);
    let same_artist =
        |a: &&Value| simplify(a["artist"]["name"].as_str().unwrap_or("")) == simplify(artist);
    let found = results
        .iter()
        .filter(same_artist)
        .find(|a| simplify(a["title"].as_str().unwrap_or("")) == wanted)
        .or_else(|| results.iter().find(same_artist))?;
    let cover = found["cover_xl"].as_str()?;
    (!cover.is_empty()).then(|| cover.to_string())
}

fn musicbrainz_cover(agent: &Agent, artist: &str, album: &str) -> Option<String> {
    let query = format!(
        "releasegroup:\"{}\" AND artist:\"{}\"",
        escape(album),
        escape(artist)
    );
    let json: Value = agent
        .get("https://musicbrainz.org/ws/2/release-group/")
        .header("User-Agent", "G3Mixer/1.0.0 (personal Discord status app)")
        .query("query", &query)
        .query("fmt", "json")
        .query("limit", "1")
        .call()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;
    let group = &json["release-groups"][0];
    if group["score"].as_i64()? < 90 {
        return None;
    }
    let url = format!(
        "https://coverartarchive.org/release-group/{}/front-500",
        group["id"].as_str()?
    );
    agent.head(&url).call().ok()?;
    Some(url)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn fit(s: &str) -> Option<String> {
    let s = s.trim();
    (s.chars().count() >= 2).then(|| s.chars().take(128).collect())
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
