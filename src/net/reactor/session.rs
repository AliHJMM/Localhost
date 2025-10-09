#![cfg(unix)]

use once_cell::sync::OnceCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Session {
    pub data: HashMap<String, String>,
    pub last_seen: Instant,
}

static SESSIONS: OnceCell<Mutex<HashMap<String, Session>>> = OnceCell::new();

fn map() -> &'static Mutex<HashMap<String, Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn touch_or_create(sid_opt: Option<&str>) -> (String, bool) {
    let mut m = map().lock().unwrap();
    let now = Instant::now();
    // Expire very old sessions (lazy GC)
    let ttl = Duration::from_secs(60 * 60); // 1 hour
    m.retain(|_, s| now.saturating_duration_since(s.last_seen) < ttl);

    if let Some(sid) = sid_opt {
        if let Some(s) = m.get_mut(sid) {
            s.last_seen = now;
            return (sid.to_string(), false);
        }
    }

    // create new
    let sid = Uuid::new_v4().to_string();
    m.insert(
        sid.clone(),
        Session {
            data: HashMap::new(),
            last_seen: now,
        },
    );
    (sid, true)
}

pub fn get_session_mut(sid: &str) -> Option<SessionGuard> {
    let lock = map();
    let guard = lock.lock().ok()?;
    if !guard.contains_key(sid) {
        return None;
    }
    // We can't hold &mut out of a MutexGuard easily; use copy-on-write pattern:
    drop(guard);
    Some(SessionGuard {
        sid: sid.to_string(),
    })
}

pub struct SessionGuard {
    sid: String,
}

impl SessionGuard {
    pub fn read(&self) -> Option<(HashMap<String, String>, Instant)> {
        let m = map().lock().ok()?;
        m.get(&self.sid).map(|s| (s.data.clone(), s.last_seen))
    }
    pub fn write(&self, key: &str, val: &str) {
        if let Ok(mut m) = map().lock() {
            if let Some(s) = m.get_mut(&self.sid) {
                s.data.insert(key.to_string(), val.to_string());
                s.last_seen = Instant::now();
            }
        }
    }
    pub fn incr(&self, key: &str) -> u64 {
        let mut out = 0u64;
        if let Ok(mut m) = map().lock() {
            if let Some(s) = m.get_mut(&self.sid) {
                let cur = s
                    .data
                    .get(key)
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                out = cur + 1;
                s.data.insert(key.to_string(), out.to_string());
                s.last_seen = Instant::now();
            }
        }
        out
    }
}
