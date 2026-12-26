use backup_manager::{restore_backup, BackupManager};

#[tokio::test]
async fn backup_and_restore_keeps_files() {
    let source = tempfile::tempdir().unwrap();
    let file = "config/system/sub/general.json";
    let path = source.path().join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{\"a\":1}".repeat(100)).unwrap();

    let manager = BackupManager::new(source.path().to_path_buf(), "test".to_string());
    let backup = manager.create_backup(false).await.unwrap();

    let target = tempfile::tempdir().unwrap();
    restore_backup(target.path().to_path_buf(), backup)
        .await
        .unwrap();

    let restored = std::fs::read_to_string(target.path().join(file)).unwrap();
    assert_eq!(restored, "{\"a\":1}".repeat(100));
}
