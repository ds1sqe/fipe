//! The cache where the owner of a directory cannot be checked.
use super::*;

#[test]
fn every_directory_is_refused_and_none_is_created() {
    let root = env::temp_dir()
        .join(format!("fipe-cache-refusal-{}", std::process::id()));
    let error = Cache::at(&root).unwrap_err();
    assert!(matches!(&error, CacheError::Unsafe { path, .. } if *path == root));
    assert_eq!(
        error.to_string(),
        format!(
            "{}: error[HST010] host.cache.directory: the cache directory has \
             an owner that cannot be checked on this platform",
            display_path(&root)
        )
    );
    assert!(!root.exists());
    // One that exists is refused too, and stays as it is.
    fs::create_dir(&root).unwrap();
    assert!(matches!(Cache::at(&root), Err(CacheError::Unsafe { .. })));
    assert!(fs::read_dir(&root).unwrap().next().is_none());
    fs::remove_dir(&root).unwrap();
}
