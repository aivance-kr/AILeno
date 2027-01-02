//! 파일 기반 세션 저장소 (`tower-sessions` `SessionStore` 구현). **단일 서버 전용**
//!
//! - 세션당 `{id}.session` 파일 하나. 새로 만드는 디렉터리는 0700, 파일은 0600.
//! - 갱신은 임시 파일(`{id}.{uuid}.tmp`)에 쓴 뒤 rename 한다(읽는 쪽이 반쯤 쓴 내용을 보지 않도록).
//! - 만료 세션은 `load`에서 무시하고, `delete_expired()`가 주기적으로 지운다.

use async_trait::async_trait;
use std::{
    io::{self, ErrorKind},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use time::OffsetDateTime;
use tokio::{fs, io::AsyncWriteExt};
use tower_sessions::{
    session::{Id, Record},
    session_store::{Error, Result},
    SessionStore,
};

const SESSION_EXT: &str = "session";
const TMP_EXT: &str = "tmp";
/// 해석할 수 없는 파일은 쓰는 중일 수 있으므로 이 시간이 지난 것만 지운다
const STALE_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct FileSessionStore {
    dir: PathBuf,
}

fn backend(e: io::Error) -> Error {
    Error::Backend(e.to_string())
}

fn encode(record: &Record) -> Result<Vec<u8>> {
    serde_json::to_vec(record).map_err(|e| Error::Encode(e.to_string()))
}

/// 파일 시스템을 건드리지 않고 `.`·`..`를 정리한 절대 경로
fn absolute(path: &Path) -> io::Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Ok(out)
}

/// 정적 파일로 공개되는 `public/` 아래에는 세션을 둘 수 없다
fn reject_public(dir: &Path, public: &Path, setting: &str) -> io::Result<()> {
    if dir.starts_with(public) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("{setting}는 public/ 아래에 둘 수 없습니다."),
        ));
    }
    Ok(())
}

/// 새 파일을 0600으로 만들어 쓴다. 이미 있으면 `AlreadyExists`
/// 소유자만 접근하는 폴더를 만든다. 웹으로 노출되는 `public/` 아래면 거부한다.
/// 이미 있는 폴더의 권한은 바꾸지 않는다. `setting` 은 오류 메시지에 쓸 설정 이름.
pub(crate) fn create_private_dir(dir: &Path, setting: &str) -> io::Result<()> {
    let public = Path::new("public");
    let dir = absolute(dir)?;
    reject_public(&dir, &absolute(public)?, setting)?;

    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir)?;

    // 심볼릭 링크를 거쳐 public/ 으로 들어가는 경우
    if let Ok(real_public) = public.canonicalize() {
        reject_public(&dir.canonicalize()?, &real_public, setting)?;
    }
    Ok(())
}

async fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    let written = async {
        file.write_all(bytes).await?;
        file.flush().await
    }
    .await;
    if written.is_err() {
        let _ = fs::remove_file(path).await;
    }
    written
}

async fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path).await {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

async fn is_stale(path: &Path) -> bool {
    let modified = fs::metadata(path).await.and_then(|m| m.modified());
    modified.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE_AFTER))
}

/// 이 저장소가 만든 파일 중 지워야 하는 것인지 판단한다. 다른 파일은 항상 `false`
async fn is_purgeable(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some((id, rest)) = name.split_once('.') else {
        return false;
    };
    if id.parse::<i128>().is_err() {
        return false;
    }
    if rest == SESSION_EXT {
        let Ok(raw) = fs::read(path).await else {
            return false;
        };
        return match serde_json::from_slice::<Record>(&raw) {
            Ok(record) => record.expiry_date <= OffsetDateTime::now_utc(),
            Err(_) => is_stale(path).await,
        };
    }
    rest.ends_with(&format!(".{TMP_EXT}")) && is_stale(path).await
}

impl FileSessionStore {
    /// 세션 디렉터리를 준비한다. 이미 있는 디렉터리의 권한은 바꾸지 않는다.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        create_private_dir(&dir, "SESSION_FILE_PATH")?;
        Ok(Self { dir })
    }

    fn path(&self, id: &Id) -> PathBuf {
        self.dir.join(format!("{}.{SESSION_EXT}", id.0))
    }

    /// 만료되었거나 버려진 세션 파일 삭제. 삭제 건수를 반환한다.
    pub async fn delete_expired(&self) -> io::Result<u64> {
        let mut entries = fs::read_dir(&self.dir).await?;
        let mut deleted = 0;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if is_purgeable(&path).await {
                match remove_if_exists(&path).await {
                    Ok(()) => deleted += 1,
                    Err(e) => tracing::warn!(error = %e, "세션 파일 삭제 실패"),
                }
            }
        }
        Ok(deleted)
    }
}

#[async_trait]
impl SessionStore for FileSessionStore {
    async fn create(&self, record: &mut Record) -> Result<()> {
        loop {
            match write_new(&self.path(&record.id), &encode(record)?).await {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => record.id = Id::default(),
                Err(e) => return Err(backend(e)),
            }
        }
    }

    async fn save(&self, record: &Record) -> Result<()> {
        let tmp = self.dir.join(format!(
            "{}.{}.{TMP_EXT}",
            record.id.0,
            uuid::Uuid::new_v4().simple()
        ));
        write_new(&tmp, &encode(record)?).await.map_err(backend)?;
        if let Err(e) = fs::rename(&tmp, self.path(&record.id)).await {
            let _ = fs::remove_file(&tmp).await;
            return Err(backend(e));
        }
        Ok(())
    }

    async fn load(&self, session_id: &Id) -> Result<Option<Record>> {
        let raw = match fs::read(self.path(session_id)).await {
            Ok(raw) => raw,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(backend(e)),
        };
        // 손상된 파일 때문에 같은 쿠키가 계속 500이 되지 않도록 '세션 없음'으로 처리한다
        let Ok(record) = serde_json::from_slice::<Record>(&raw) else {
            tracing::warn!("손상된 세션 파일을 무시합니다.");
            return Ok(None);
        };
        Ok(Some(record)
            .filter(|r| r.id == *session_id && r.expiry_date > OffsetDateTime::now_utc()))
    }

    async fn delete(&self, session_id: &Id) -> Result<()> {
        remove_if_exists(&self.path(session_id))
            .await
            .map_err(backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_store::contract::{assert_session_store, record};
    use std::{fs, time::SystemTime};
    use time::Duration;

    fn open() -> (tempfile::TempDir, FileSessionStore) {
        let tmp = tempfile::tempdir().unwrap();
        let store = FileSessionStore::open(tmp.path().join("sessions")).unwrap();
        (tmp, store)
    }

    fn age(path: &std::path::Path, secs: u64) {
        let past = SystemTime::now() - std::time::Duration::from_secs(secs);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(past)
            .unwrap();
    }

    #[tokio::test]
    async fn file_session_store_contract() {
        let (_tmp, store) = open();
        assert_session_store(&store).await;
    }

    /// tower-sessions 0.13(aileno 0.6)이 쓴 파일. 업그레이드해도 로그인이 풀리지 않아야 한다.
    /// redis 드라이버도 같은 JSON 을 저장한다.
    #[tokio::test]
    async fn session_written_by_aileno_0_6_still_loads() {
        const OLD: &str = r#"{"id":-1234567890123456789012345678901234567,"data":{"user_id":7},"expiry_date":[2100,1,0,0,0,0,0,0,0]}"#;
        let (tmp, store) = open();
        let id = Id(-1234567890123456789012345678901234567);
        let file = tmp
            .path()
            .join("sessions")
            .join(format!("{}.session", id.0));
        fs::write(file, OLD).unwrap();
        let rec = store.load(&id).await.unwrap().expect("옛 세션");
        assert_eq!(rec.id, id);
        assert_eq!(rec.data["user_id"], serde_json::json!(7));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn directory_and_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, store) = open();
        let mut rec = record(Duration::hours(1));
        store.create(&mut rec).await.unwrap();
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tmp.path().join("sessions");
        let file = dir.join(format!("{}.session", rec.id.0));
        assert_eq!(mode(dir), 0o700);
        assert_eq!(mode(file.clone()), 0o600);
        store.save(&rec).await.unwrap();
        assert_eq!(mode(file), 0o600);
    }

    #[tokio::test]
    async fn corrupt_file_loads_as_no_session() {
        let (tmp, store) = open();
        let rec = record(Duration::hours(1));
        let file = tmp.path().join(format!("sessions/{}.session", rec.id.0));
        fs::write(file, b"{not json").unwrap();
        assert!(store.load(&rec.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn purge_removes_only_expired_or_stale_session_files() {
        let (tmp, store) = open();
        let dir = tmp.path().join("sessions");
        let mut live = record(Duration::hours(1));
        let mut dead = record(Duration::seconds(-10));
        store.create(&mut live).await.unwrap();
        store.create(&mut dead).await.unwrap();

        // 남의 파일: 오래돼도 건드리지 않는다
        let foreign = [
            dir.join("notes.txt"),
            dir.join("abc.session"),
            dir.join("x.tmp"),
        ];
        for f in &foreign {
            fs::write(f, b"keep").unwrap();
            age(f, 3600);
        }
        // 방금 만든 불완전 파일(쓰는 중일 수 있음)은 두고, 오래된 것만 지운다
        let writing = dir.join("1.session");
        let broken = dir.join("2.session");
        let leftover = dir.join("3.abc.tmp");
        for f in [&writing, &broken, &leftover] {
            fs::write(f, b"").unwrap();
        }
        age(&broken, 3600);
        age(&leftover, 3600);

        assert_eq!(store.delete_expired().await.unwrap(), 3);
        assert!(foreign.iter().all(|f| f.exists()));
        assert!(writing.exists() && !broken.exists() && !leftover.exists());
        assert!(!dir.join(format!("{}.session", dead.id.0)).exists());
        assert!(store.load(&live.id).await.unwrap().is_some());
    }

    #[test]
    fn directory_under_public_is_rejected() {
        let name = format!("public/_sess_test_{}", uuid::Uuid::new_v4());
        assert!(FileSessionStore::open(&name).is_err());
        assert!(!std::path::Path::new(&name).exists());
    }
}
