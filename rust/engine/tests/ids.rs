//! Ids are never given twice, also after a removal (`last_id.txt` in Kotlin).

use atlas_engine::{Credentials, Engine, Kind, NewDownload, Settings};

#[tokio::test]
async fn ids_of_removed_downloads_are_not_reused() {
    let dir = std::env::temp_dir();
    let engine = Engine::new(Settings::new(dir.join("atlas-ids-test")));
    let new = |link: &str| NewDownload {
        kind: Kind::Http,
        credentials: Credentials::new(link),
        folder: dir.clone(),
        name: None,
    };
    assert_eq!(engine.add(new("http://127.0.0.1:1/a")).unwrap(), 0);
    assert_eq!(engine.add(new("http://127.0.0.1:1/b")).unwrap(), 1);
    assert!(engine.remove(1, false).await);
    assert_eq!(engine.add(new("http://127.0.0.1:1/c")).unwrap(), 2);
    assert!(engine.snapshot(1).is_none());
}

/// `deleteDownload`: the file of an unfinished download always goes, asked or not.
#[tokio::test]
async fn removing_an_unfinished_download_removes_its_file() {
    let dir = std::env::temp_dir().join("atlas-remove-unfinished-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::new(Settings::new(dir.join("data")));
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new("http://127.0.0.1:1/part.bin"),
            folder: dir.clone(),
            name: Some("part.bin".into()),
        })
        .unwrap();
    std::fs::write(dir.join("part.bin"), b"half").unwrap();
    assert!(engine.remove(id, false).await);
    assert!(!dir.join("part.bin").exists());
}

/// `DownloadJob.reset`: what was known of the download is forgotten, it is Added again.
#[tokio::test]
async fn reset_forgets_the_length_and_parts() {
    let dir = std::env::temp_dir().join("atlas-reset-test");
    let _ = std::fs::remove_dir_all(&dir);
    let engine = Engine::new(Settings::new(dir.join("data")));
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new("http://127.0.0.1:1/r.bin"),
            folder: dir.clone(),
            name: Some("r.bin".into()),
        })
        .unwrap();
    assert!(engine.set_known_length(id, 1000));
    assert!(engine.set_connections(id, Some(3)));
    assert!(engine.reset(id).await);
    let s = engine.snapshot(id).unwrap();
    assert_eq!((s.content_length, s.parts.len(), s.connections), (-1, 0, Some(3)));
    assert_eq!(s.status, atlas_engine::ItemStatus::Added);
    assert!(!engine.reset(999).await);
}
