use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, RwLock};
use ytmd_core::{AppConfig, PlayerEvent, PlayerQueue, VideoState};
type Result<T> = anyhow::Result<T>;

fn open() -> Result<Connection> {
    let dir = AppConfig::data_dir();
    std::fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("listening.sqlite3"))?;
    init(&db)?;
    Ok(db)
}
fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS plays(id INTEGER PRIMARY KEY, video TEXT, title TEXT, artist TEXT, started INTEGER DEFAULT(unixepoch()), seconds REAL DEFAULT 0);
 CREATE INDEX IF NOT EXISTS by_time ON plays(started);
 CREATE TABLE IF NOT EXISTS session(id INTEGER PRIMARY KEY, queue TEXT);")?;
    Ok(())
}
pub fn restore() -> Result<Option<PlayerQueue>> {
    let db = open()?;
    let data: Option<String> = db
        .query_row("SELECT queue FROM session WHERE id=1", [], |r| r.get(0))
        .optional()?;
    let Some(data) = data else { return Ok(None) };
    let q: PlayerQueue = serde_json::from_str(&data)?;
    if q.selected_item_index >= q.items.len()
        || (q.shuffle_enabled && q.items.len() != q.original_positions.len())
    {
        return Ok(None);
    }
    Ok(Some(q))
}
#[derive(Default, serde::Serialize)]
pub struct Summary {
    pub days: u32,
    pub minutes: u64,
    pub prior_minutes: u64,
    pub plays: u64,
    pub unique_songs: u64,
    pub active_days: u64,
    pub artists: Vec<(String, u64)>,
    pub songs: Vec<Track>,
    pub daily: Vec<(String, f64)>,
    pub recent: Vec<(String, String)>,
}
#[derive(serde::Serialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub count: u64,
}
pub fn summary(days: u32, filter: String) -> Result<Summary> {
    let mut db = open()?;
    let tx = db.transaction()?;
    let result = report(&tx, days, &filter)?;
    tx.commit()?;
    Ok(result)
}
// Local calendar boundaries account for daylight saving changes. Zero means all time.
fn report(db: &Connection, days: u32, filter: &str) -> Result<Summary> {
    let today: String = db.query_row("SELECT date('now','localtime')", [], |r| r.get(0))?;
    let boundary = |n: u32| {
        db.query_row(
            "SELECT unixepoch(?1, ?2 || ' days','utc')",
            params![today, 1 - i64::from(n)],
            |r| r.get::<_, i64>(0),
        )
    };
    let end = boundary(0)?;
    let start = if days == 0 { 0 } else { boundary(days)? };
    let prior = if days == 0 { 0 } else { boundary(days * 2)? };
    let mut out = Summary {
        days,
        ..Default::default()
    };
    (out.minutes,out.plays,out.unique_songs,out.active_days)=db.query_row(
        "SELECT CAST(total(seconds)/60 AS INTEGER),count(*),count(DISTINCT video),count(DISTINCT date(started,'unixepoch','localtime')) FROM plays WHERE seconds>0 AND started>=? AND started<?",[start,end],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    out.prior_minutes=db.query_row("SELECT CAST(total(seconds)/60 AS INTEGER) FROM plays WHERE started>=? AND started<? AND seconds>0",[prior,start],|r|r.get(0))?;
    out.artists=db.prepare("SELECT artist,count(*) FROM plays WHERE seconds>0 AND started>=? AND started<? AND trim(artist)<>'' GROUP BY artist COLLATE NOCASE ORDER BY 2 DESC,max(id) DESC LIMIT 10")?
    .query_map([start,end],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    out.songs=db.prepare("SELECT video,coalesce(title,''),coalesce(artist,''),count(*),max(id) FROM plays WHERE seconds>0 AND started>=? AND started<? AND video<>'' GROUP BY video ORDER BY 4 DESC,5 DESC LIMIT 10")?
    .query_map([start,end],|r|Ok(Track{id:r.get(0)?,title:r.get(1)?,artist:r.get(2)?,count:r.get(3)?}))?.collect::<rusqlite::Result<_>>()?;
    let span = if days == 0 { 30 } else { days };
    out.daily=db.prepare("WITH RECURSIVE dates(d) AS (SELECT date(?1,?2 || ' days') UNION ALL SELECT date(d,'+1 day') FROM dates WHERE d<?1),
        totals AS (SELECT date(started,'unixepoch','localtime') d, sum(seconds)/60.0 m FROM plays WHERE started>=?3 AND started<?4 AND seconds>0 GROUP BY 1)
        SELECT dates.d,coalesce(m,0.0) FROM dates LEFT JOIN totals USING(d) ORDER BY 1")?
        .query_map(params![today,1-i64::from(span),boundary(span)?,end],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    out.recent=db.prepare("SELECT video,coalesce(title,'')||' · '||coalesce(artist,'') FROM plays WHERE seconds>0 AND started>=?1 AND started<?2 AND video<>'' AND (instr(lower(title),lower(?3)) OR instr(lower(artist),lower(?3)) OR ?3='') GROUP BY video ORDER BY max(id) DESC LIMIT 100")?
        .query_map(params![start,end,filter],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}
#[test]
fn calendar_history() {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    for (age, id, seconds) in [
        (0, "a", 90),
        (0, "a", 30),
        (1, "b", 60),
        (6, "a", 60),
        (7, "c", 180),
        (14, "d", 120),
        (2, "e", 0),
    ] {
        db.execute("INSERT INTO plays(video,title,artist,seconds,started) VALUES(?1,?1,'Artist',?2,unixepoch('now','localtime',?3 || ' days','utc'))",params![id,seconds,-age]).unwrap();
    }
    let week = report(&db, 7, "b").unwrap();
    assert_eq!(
        (
            week.minutes,
            week.prior_minutes,
            week.plays,
            week.unique_songs,
            week.active_days
        ),
        (4, 3, 4, 2, 3)
    );
    assert_eq!(week.artists[0].1, 4);
    assert_eq!(week.songs[0].count, 3);
    assert_eq!(week.recent.len(), 1);
    assert_eq!(week.daily.len(), 7);
    assert_eq!(week.daily[6].1, 2.);
    assert_eq!(week.daily[2].1, 0.);
    assert_eq!(report(&db, 0, "").unwrap().minutes, 9);
    assert_eq!(report(&db, 30, "%").unwrap().recent.len(), 0);
    assert_eq!(report(&db, 90, "").unwrap().daily.len(), 90);
}
#[test]
fn clearing_preserves_queue() {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    db.execute_batch(
        "INSERT INTO session VALUES(1,'queue'); INSERT INTO plays(video,seconds) VALUES('a',42);",
    )
    .unwrap();
    clear_plays(&db).unwrap();
    assert_eq!(report(&db, 0, "").unwrap().plays, 0);
    assert_eq!(
        db.query_row("SELECT queue FROM session WHERE id=1", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "queue"
    );
}
pub fn clear() -> Result<()> {
    clear_plays(&open()?)
}
fn clear_plays(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM plays", [])?;
    Ok(())
}
pub struct Recorder(
    std::sync::mpsc::Sender<()>,
    Option<std::thread::JoinHandle<()>>,
);
impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(h) = self.1.take() {
            let _ = h.join();
        }
    }
}
pub fn start(
    mut events: broadcast::Receiver<PlayerEvent>,
    cfg: Arc<RwLock<AppConfig>>,
) -> Recorder {
    let (tx, rx) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        let mut run = || -> Result<()> {
            let db = open()?;
            let mut queue = None;
            let mut row: Option<i64> = None;
            let mut playing = false;
            let mut last = Instant::now();
            let mut seconds = 0.0;
            loop {
                let stop = rx
                    .recv_timeout(std::time::Duration::from_millis(250))
                    .is_ok();
                let (private, resume) = {
                    let c = cfg.blocking_read();
                    (c.private_listening, c.playback.continue_where_you_left_off)
                };
                if private {
                    row = None;
                    playing = false;
                    seconds = 0.;
                }
                let mut changed = false;
                loop {
                    match events.try_recv() {
                        Ok(PlayerEvent::NewPlayback(_)) => {
                            if let Some(id) = row.take() {
                                db.execute(
                                    "UPDATE plays SET seconds=seconds+? WHERE id=?",
                                    params![seconds, id],
                                )?;
                            }
                            seconds = 0.;
                            playing = false;
                        }
                        Ok(PlayerEvent::StateChanged(s)) => {
                            let same = match (&queue, &s.queue) {
                                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                                (None, None) => true,
                                _ => false,
                            };
                            if !same {
                                queue = s.queue;
                                changed = true;
                            }
                            let now = Instant::now();
                            if playing {
                                seconds += (now - last).as_secs_f64().min(1.);
                            }
                            last = now;
                            playing = !private && s.track_state == VideoState::Playing;
                            if playing && row.is_none() {
                                if let Some(v) = s.video_details {
                                    db.execute(
                                        "INSERT INTO plays(video,title,artist) VALUES(?,?,?)",
                                        params![v.id, v.title, v.author],
                                    )?;
                                    row = Some(db.last_insert_rowid());
                                }
                            }
                        }
                        Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
                if let Some(id) = row {
                    if seconds >= 5. || !playing || stop {
                        if seconds > 0. {
                            db.execute(
                                "UPDATE plays SET seconds=seconds+? WHERE id=?",
                                params![seconds, id],
                            )?;
                            seconds = 0.;
                        }
                    }
                }
                if changed && resume && !private {
                    if let Some(q) = queue.as_ref() {
                        db.execute(
                            "INSERT OR REPLACE INTO session VALUES(1,?)",
                            [serde_json::to_string(q)?],
                        )?;
                    }
                }
                if stop {
                    break;
                }
            }
            Ok(())
        };
        if let Err(e) = run() {
            tracing::warn!(%e,"Historial local desactivado");
        }
    });
    Recorder(tx, Some(task))
}
#[test]
fn schema_reopens_without_losing_history() {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    db.execute("INSERT INTO plays(video,seconds) VALUES('test',15)", [])
        .unwrap();
    init(&db).unwrap();
    assert_eq!(
        db.query_row("SELECT sum(seconds) FROM plays", [], |r| r.get::<_, f64>(0))
            .unwrap(),
        15.
    );
}
