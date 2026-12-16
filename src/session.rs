use crate::config::atomic_write;
use grammers_session::types::{
    ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState,
};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[derive(Serialize, Deserialize)]
struct PersistedSession {
    home_dc: i32,
    dc_options: Vec<(i32, DcOption)>,
    peer_infos: Vec<(PeerId, PeerInfo)>,
    updates_state: UpdatesState,
}

impl From<&SessionData> for PersistedSession {
    fn from(s: &SessionData) -> Self {
        Self {
            home_dc: s.home_dc,
            dc_options: s.dc_options.iter().map(|(k, v)| (*k, v.clone())).collect(),
            peer_infos: s.peer_infos.iter().map(|(k, v)| (*k, v.clone())).collect(),
            updates_state: s.updates_state.clone(),
        }
    }
}

impl From<PersistedSession> for SessionData {
    fn from(p: PersistedSession) -> Self {
        let mut base = SessionData::default();
        base.home_dc = p.home_dc;
        for (k, v) in p.dc_options {
            base.dc_options.insert(k, v);
        }
        base.peer_infos = p.peer_infos.into_iter().collect();
        base.updates_state = p.updates_state;
        base
    }
}

#[derive(Debug)]
pub enum FileSessionError {
    Poisoned,
}

impl std::error::Error for FileSessionError {}

impl fmt::Display for FileSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileSessionError::Poisoned => write!(f, "session lock poisoned"),
        }
    }
}

pub struct FileSession {
    path: PathBuf,
    data: Mutex<SessionData>,
    dirty: AtomicBool,
}

impl FileSession {
    pub fn load_or_new(path: PathBuf) -> Self {
        let data = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PersistedSession>(&bytes).ok())
            .map(SessionData::from)
            .unwrap_or_default();

        Self {
            path,
            data: Mutex::new(data),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn save_now(&self) -> std::io::Result<()> {
        let snapshot = {
            let guard = self.data.lock().map_err(|_| std::io::Error::other("poisoned"))?;
            PersistedSession::from(&*guard)
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(std::io::Error::other)?;
        atomic_write(&self.path, &bytes)?;
        self.dirty.store(false, Ordering::Relaxed);
        Ok(())
    }

    pub fn flush_if_dirty(&self) {
        if self.dirty.swap(false, Ordering::AcqRel) {
            if let Err(e) = self.save_now() {
                log::warn!("failed to flush session: {e}");
                self.dirty.store(true, Ordering::Release);
            }
        }
    }

    pub fn clear(&self) -> std::io::Result<()> {
        {
            let mut guard = self.data.lock().map_err(|_| std::io::Error::other("poisoned"))?;
            *guard = SessionData::default();
        }
        self.dirty.store(false, Ordering::Release);
        if self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }

    pub fn has_auth_key(&self) -> bool {
        if let Ok(guard) = self.data.lock() {
            let home_dc = guard.home_dc;
            let has_dc_key = guard
                .dc_options
                .get(&home_dc)
                .and_then(|d| d.auth_key)
                .is_some()
                || guard.dc_options.values().any(|d| d.auth_key.is_some());
            let has_self = guard.peer_infos.contains_key(&PeerId::self_user())
                || guard
                    .peer_infos
                    .values()
                    .any(|p| matches!(p, PeerInfo::User { is_self: Some(true), .. }))
                || guard.updates_state.pts > 0;
            has_dc_key && has_self
        } else {
            false
        }
    }

    fn lock_data(&self) -> Result<std::sync::MutexGuard<'_, SessionData>, FileSessionError> {
        self.data.lock().map_err(|_| FileSessionError::Poisoned)
    }
}

impl Session for FileSession {
    type Error = FileSessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        Ok(self.lock_data()?.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            self.lock_data()?.home_dc = dc_id;
            self.dirty.store(true, Ordering::Release);
            let _ = self.save_now();
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        Ok(self.lock_data()?.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            let had_key = dc_option.auth_key.is_some();
            self.lock_data()?
                .dc_options
                .insert(dc_option.id, dc_option);
            self.dirty.store(true, Ordering::Release);
            if had_key {
                let _ = self.save_now();
            }
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move {
            let guard = self.lock_data()?;
            if peer == PeerId::self_user() {
                if let Some(found) = guard
                    .peer_infos
                    .values()
                    .find(|p| matches!(p, PeerInfo::User { is_self: Some(true), .. }))
                {
                    return Ok(Some(found.clone()));
                }
            }
            Ok(guard.peer_infos.get(&peer).cloned())
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let is_self = matches!(peer, PeerInfo::User { is_self: Some(true), .. });
            self.lock_data()?
                .peer_infos
                .entry(peer.id())
                .or_insert_with(|| peer.clone())
                .extend_info(&peer);
            self.dirty.store(true, Ordering::Release);
            if is_self {
                let _ = self.save_now();
            }
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        Box::pin(async move { Ok(self.lock_data()?.updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut data = self.lock_data()?;
            match update {
                UpdateState::All(updates_state) => {
                    data.updates_state = updates_state;
                }
                UpdateState::Primary { pts, date, seq } => {
                    data.updates_state.pts = pts;
                    data.updates_state.date = date;
                    data.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => {
                    data.updates_state.qts = qts;
                }
                UpdateState::Channel { id, pts } => {
                    data.updates_state.channels.retain(|c| c.id != id);
                    data.updates_state.channels.push(ChannelState { id, pts });
                }
            }
            self.dirty.store(true, Ordering::Release);
            Ok(())
        })
    }
}
