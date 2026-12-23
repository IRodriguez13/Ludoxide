//! Where Proton keeps a game's Windows folders.
#![cfg(target_os = "linux")]

#[test]
fn windows_folders_of_a_game() {
    let apps = std::env::temp_dir().join(format!("sir-proton-{}", std::process::id()));
    let user = apps.join("compatdata/570/pfx/drive_c/users/steamuser");
    // Steam makes `compatdata/<id>` for native games too, without a disk.
    std::fs::create_dir_all(apps.join("compatdata/400")).unwrap();
    std::fs::create_dir_all(&user).unwrap();
    assert_eq!(plat::windows_user_dir(&apps, 570), Some(user));
    assert_eq!(plat::windows_user_dir(&apps, 400), None);
    assert_eq!(plat::windows_user_dir(&apps, 1), None);
    let _ = std::fs::remove_dir_all(&apps);
}
