//! The server's administration, as the app's admin dashboard runs it: the
//! web's admin pages (Settings → Libraries, Transcoding, Users) on the same
//! routes and gates. A manager reads and starts scans and metadata passes;
//! everything else is the admin's, and the server refuses the rest
//! ([`LainError::Forbidden`]).

use lain_api::{ScanProgress, ScanStatus, TagRequest, TagStatus, UserPatch};

use crate::LainCore;
use crate::error::LainError;

/// The library scan and the metadata pass that follows it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ScanInfo {
    /// `idle`, `running`, `done` or `error`.
    pub state: String,
    /// `walk`, `identify` or `commit` while it runs.
    pub phase: String,
    /// How far along, 0..1, when it can be told (the web's rule); `None`
    /// while the total is still growing.
    pub fraction: Option<f64>,
    pub queued: bool,
    pub started_at: i64,
    pub finished_at: i64,
    pub error: String,
    pub identified: i64,
    pub unidentified: i64,
    pub missing: i64,
    pub restored: i64,
    pub errors: i64,
    /// Library folders that could not be read on the last scan.
    pub unreadable: i64,
    pub enrich: Option<EnrichInfo>,
}

/// The metadata pass (`POST /api/library/enrich`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EnrichInfo {
    pub state: String,
    pub total: i64,
    pub done: i64,
    pub enriched: i64,
    pub skipped: i64,
    pub finished_at: i64,
    pub error: String,
}

/// The visual tagging pass (D-318).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TagInfo {
    /// `idle`, `running`, `stopping`, `stopped`, `done` or `error`.
    pub state: String,
    /// A tagger is bound and healthy; without one nothing can start.
    pub available: bool,
    pub queued: bool,
    pub total: i64,
    pub done: i64,
    pub tagged: i64,
    pub skipped: i64,
    pub failed: i64,
    pub current_library: String,
    pub current_model: String,
    /// `cuda` or `cpu` (VRAM busy) while it runs.
    pub device: String,
    pub finished_at: i64,
    pub error: String,
}

/// A library as the admin edits it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AdminLibrary {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// On the server's disk.
    pub path: String,
    /// `off`, `joytag` or `haruka`.
    pub tagger: String,
    pub private: bool,
    pub audience: String,
    pub local_metadata: bool,
}

/// A transcode session running for anyone.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TranscodeSessionInfo {
    pub session: String,
    pub user_id: String,
    pub state: String,
    /// `remux` or `transcode`.
    pub method: String,
    pub delivery: String,
    pub encoder: String,
    pub hardware: String,
    pub width: i64,
    pub height: i64,
    pub progress: f64,
    pub fps: f64,
    pub video_direct: bool,
    pub audio_direct: bool,
    pub reasons: Vec<String>,
}

/// An account as the admin manages it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AdminUser {
    pub id: String,
    pub username: String,
    /// `admin`, `manager` or `user`.
    pub role: String,
    pub disabled: bool,
    pub created_at: i64,
}

/// The web's progress rule (`web/src/lib/stores/scan.svelte.ts`): files
/// while identifying, once every library is listed; libraries while
/// committing more than one; otherwise unknown.
fn fraction(p: &ScanProgress) -> Option<f64> {
    let of = |done: i64, total: i64| (total > 0).then(|| (done as f64 / total as f64).min(1.0));
    match p.phase.as_str() {
        "identify" if p.libraries_walked >= p.libraries => of(p.files_done, p.files),
        "commit" if p.libraries > 1 => of(p.libraries_done, p.libraries),
        _ => None,
    }
}

fn scan_info(s: ScanStatus) -> ScanInfo {
    let running = s.state == "running";
    let stats = s.stats.unwrap_or_default();
    ScanInfo {
        phase: s.progress.as_ref().map(|p| p.phase.clone()).unwrap_or_default(),
        fraction: s.progress.as_ref().filter(|_| running).and_then(fraction),
        state: s.state,
        queued: s.queued,
        started_at: s.started_at,
        finished_at: s.finished_at,
        error: s.error,
        identified: stats.identified,
        unidentified: stats.unidentified,
        missing: stats.missing,
        restored: stats.restored,
        errors: stats.errors,
        unreadable: stats.walk_errors.max(stats.unreadable.len() as i64),
        enrich: s.enrich.map(|e| EnrichInfo {
            state: e.state,
            total: e.total,
            done: e.done,
            enriched: e.enriched,
            skipped: e.skipped,
            finished_at: e.finished_at,
            error: e.error,
        }),
    }
}

fn tag_info(t: TagStatus) -> TagInfo {
    TagInfo {
        state: t.state,
        available: t.available,
        queued: t.queued,
        total: t.total,
        done: t.done,
        tagged: t.tagged,
        skipped: t.skipped,
        failed: t.failed,
        current_library: t.current_library,
        current_model: t.current_model,
        device: t.device,
        finished_at: t.finished_at,
        error: t.error,
    }
}

fn admin_library(l: lain_api::Library) -> AdminLibrary {
    AdminLibrary {
        tagger: if l.tagger.is_empty() { "off".into() } else { l.tagger },
        audience: if l.audience.is_empty() { "everyone".into() } else { l.audience },
        id: l.id,
        name: l.name,
        kind: l.kind,
        path: l.path,
        private: l.private,
        local_metadata: l.local_metadata,
    }
}

fn admin_user(u: lain_api::User) -> AdminUser {
    AdminUser { id: u.id, username: u.username, role: u.role, disabled: u.disabled, created_at: u.created_at }
}

#[uniffi::export]
impl LainCore {
    /// The server's version (`/health`).
    pub async fn server_version(&self) -> Result<String, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(b.client.health().await?.version) }).await
    }

    /// The last or running scan, with its metadata pass (any account).
    pub async fn admin_scan(&self) -> Result<ScanInfo, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(scan_info(b.client.scan_status().await?)) }).await
    }

    /// Scans every library (manager); one asked while one runs waits behind it.
    pub async fn admin_start_scan(&self) -> Result<(), LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(b.client.start_scan().await?) }).await
    }

    /// A metadata pass (manager); `retry` takes the items skipped before.
    /// True when it waits behind one running.
    pub async fn admin_start_enrich(&self, retry: bool) -> Result<bool, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(b.client.start_enrich(retry).await?) }).await
    }

    /// The visual tagging pass (any account).
    pub async fn admin_tagging(&self) -> Result<TagInfo, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(tag_info(b.client.tag_status().await?)) }).await
    }

    /// Starts tagging the libraries with a tagger (admin); `force` re-tags
    /// what is already tagged. True when it waits behind one running.
    pub async fn admin_start_tagging(&self, force: bool) -> Result<bool, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(b.client.start_tag(TagRequest { force, ..Default::default() }).await?) }).await
    }

    /// Stops tagging after the current chunk and unloads the model (admin).
    pub async fn admin_stop_tagging(&self) -> Result<TagInfo, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(tag_info(b.client.stop_tag().await?)) }).await
    }

    /// Every library, with what the admin sets on it.
    pub async fn admin_libraries(&self) -> Result<Vec<AdminLibrary>, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(b.client.libraries().await?.into_iter().map(admin_library).collect()) }).await
    }

    /// A library's visual tagger: `off`, `joytag` or `haruka` (admin).
    pub async fn admin_set_tagger(&self, library_id: String, tagger: String) -> Result<AdminLibrary, LainError> {
        let b = self.backend()?;
        self.run(async move {
            let patch = lain_api::LibraryPatch { tagger: Some(tagger), ..Default::default() };
            Ok(admin_library(b.client.update_library(&library_id, patch).await?))
        })
        .await
    }

    /// The transcode sessions running for any account (admin).
    pub async fn admin_sessions(&self) -> Result<Vec<TranscodeSessionInfo>, LainError> {
        let b = self.backend()?;
        self.run(async move {
            Ok(b.client
                .admin_transcodes()
                .await?
                .sessions
                .into_iter()
                .map(|s| TranscodeSessionInfo {
                    user_id: s.user_id,
                    session: s.status.session,
                    state: s.status.state,
                    method: s.status.method,
                    delivery: s.status.delivery,
                    encoder: s.status.encoder,
                    hardware: s.status.hardware,
                    width: s.status.width,
                    height: s.status.height,
                    progress: s.status.progress,
                    fps: s.status.fps,
                    video_direct: s.status.video_direct,
                    audio_direct: s.status.audio_direct,
                    reasons: s.status.reasons,
                })
                .collect())
        })
        .await
    }

    /// Stops anyone's session (admin).
    pub async fn admin_stop_session(&self, session: String) -> Result<(), LainError> {
        let b = self.backend()?;
        self.run(async move {
            b.client.admin_cancel_transcode(&session).await?;
            Ok(())
        })
        .await
    }

    /// Every account (admin).
    pub async fn admin_users(&self) -> Result<Vec<AdminUser>, LainError> {
        let b = self.backend()?;
        self.run(async move { Ok(b.client.users().await?.into_iter().map(admin_user).collect()) }).await
    }

    /// Turns an account off or on again (admin; never one's own).
    pub async fn admin_set_user_disabled(&self, user_id: String, disabled: bool) -> Result<AdminUser, LainError> {
        let b = self.backend()?;
        self.run(async move {
            let patch = UserPatch { disabled: Some(disabled), ..Default::default() };
            Ok(admin_user(b.client.update_user(&user_id, patch).await?))
        })
        .await
    }

    /// An account's role: `user`, `manager` or `admin` (admin; never one's own).
    pub async fn admin_set_user_role(&self, user_id: String, role: String) -> Result<AdminUser, LainError> {
        let b = self.backend()?;
        self.run(async move {
            let patch = UserPatch { role: Some(role), ..Default::default() };
            Ok(admin_user(b.client.update_user(&user_id, patch).await?))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lain_api::{EnrichStatus, ScanStats};

    fn progress(phase: &str, libraries: i64, walked: i64, done: i64, files: i64, files_done: i64) -> ScanProgress {
        ScanProgress {
            phase: phase.into(),
            libraries,
            libraries_walked: walked,
            libraries_done: done,
            files,
            files_done,
        }
    }

    #[test]
    fn scan_progress_follows_the_web_rule() {
        // Identifying: files, once every library is listed.
        assert_eq!(fraction(&progress("identify", 2, 2, 0, 200, 50)), Some(0.25));
        assert_eq!(fraction(&progress("identify", 2, 1, 0, 200, 50)), None, "the total still grows");
        assert_eq!(fraction(&progress("identify", 1, 1, 0, 0, 0)), None);
        // Committing: libraries, when there is more than one.
        assert_eq!(fraction(&progress("commit", 4, 4, 1, 0, 0)), Some(0.25));
        assert_eq!(fraction(&progress("commit", 1, 1, 0, 0, 0)), None);
        assert_eq!(fraction(&progress("walk", 2, 0, 0, 0, 0)), None);
        assert_eq!(fraction(&progress("identify", 1, 1, 0, 10, 99)), Some(1.0), "never past the end");
    }

    #[test]
    fn a_finished_scan_reads_as_its_counts() {
        let s = ScanStatus {
            state: "done".into(),
            stats: Some(ScanStats {
                identified: 40,
                unidentified: 2,
                missing: 1,
                walk_errors: 1,
                ..Default::default()
            }),
            progress: Some(progress("identify", 1, 1, 0, 10, 5)),
            enrich: Some(EnrichStatus {
                state: "done".into(),
                total: 42,
                done: 42,
                enriched: 40,
                skipped: 2,
                ..Default::default()
            }),
            ..Default::default()
        };
        let i = scan_info(s);
        assert_eq!((i.identified, i.unidentified, i.missing, i.unreadable), (40, 2, 1, 1));
        assert_eq!(i.fraction, None, "a scan that is not running has no progress");
        let e = i.enrich.unwrap();
        assert_eq!((e.enriched, e.skipped), (40, 2));
    }

    #[test]
    fn an_unset_tagger_reads_as_off() {
        let l = admin_library(lain_api::Library { id: "l".into(), ..Default::default() });
        assert_eq!((l.tagger.as_str(), l.audience.as_str()), ("off", "everyone"));
    }
}
