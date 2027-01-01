//! The player's command line, run as CI runs it: no window, a JSON report on stdout.
use std::process::Command;

fn player(args: &[&str]) -> (bool, serde_json::Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_solidcraft-player")).args(args).output().unwrap();
    let report = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.success(), report, String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn headless_demo_reports_json() {
    let (ok, r, err) = player(&["--headless", "--frames", "30", "--hold", "key:Space@0..5"]);
    assert!(ok, "{err}");
    assert_eq!(r["game"], "Spinning cube");
    assert_eq!(r["frames"], 30);
    assert_eq!(r["draws"], 4, "floor, cube, moon and the spark");
    assert_eq!(r["events"]["spawned"], 1);
}

#[test]
fn headless_game_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("baked")).unwrap();
    std::fs::write(dir.path().join("game.json"), solidcraft_player::demo::demo_game().to_json().unwrap()).unwrap();
    std::fs::write(dir.path().join("baked/cube.json"), serde_json::to_vec(&solidcraft_player::demo::cube_model()).unwrap()).unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let (ok, r, err) = player(&[&path, "--headless", "--frames", "5"]);
    assert!(ok, "{err}");
    assert_eq!(r["draws"], 3);
    assert_eq!(r["source"], path.as_str());
}

#[test]
fn bad_input_fails_with_a_message() {
    let (ok, _, err) = player(&["/no/such/game", "--headless"]);
    assert!(!ok);
    assert!(err.contains("/no/such/game"), "{err}");
    let (ok, _, err) = player(&["--frames", "3"]);
    assert!(!ok);
    assert!(err.contains("--headless"), "{err}");
}

#[test]
fn exported_demo_plays_from_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo").to_string_lossy().into_owned();
    let (ok, _, err) = player(&["--export-demo", &path]);
    assert!(ok, "{err}");
    let manifest = std::fs::read_to_string(dir.path().join("demo/player.json")).unwrap();
    assert!(solidcraft_player::bundle::WebManifest::from_json(&manifest).is_ok());
    let (ok, r, err) = player(&[&path, "--headless", "--frames", "2"]);
    assert!(ok, "{err}");
    assert_eq!(r["draws"], 3);
}

/// The demo game as a built `.scgame`, renamed so a run shows which game it played.
fn packed_demo() -> Vec<u8> {
    let mut game = solidcraft_player::demo::demo_game();
    game.name = "Packed cube".into();
    game.version = "1.2.0".into();
    let model = solidcraft_player::demo::cube_model();
    let bundle = solidcraft_game_build::Bundle {
        manifest: solidcraft_game_build::BundleManifest { name: game.name.clone(), version: game.version.clone(), ..Default::default() },
        game,
        baked: [("baked/cube.json".to_owned(), model)].into_iter().collect(),
        files: Default::default(),
    };
    bundle.to_bytes().unwrap()
}

fn run_report(exe: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(exe).args(args).output().unwrap();
    assert!(out.status.success(), "{}: {}", exe.display(), String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_native_package_runs_from_its_unzipped_folder_and_as_one_file() {
    use solidcraft_game_build::package::{Os, PackageOptions, host_arch, package_native};
    let dir = tempfile::tempdir().unwrap();
    let player = std::fs::read(env!("CARGO_BIN_EXE_solidcraft-player")).unwrap();
    let options = PackageOptions { os: Os::host(), arch: host_arch().to_owned(), zip: true, embed: true, icon_png: None };
    let out = dir.path().join("dist");
    let report = package_native(&out, "Packed cube", "1.2.0", &packed_demo(), &player, &options).unwrap();
    let pkg = format!("packed-cube-1.2.0-{}-{}", Os::host().name(), host_arch());
    assert_eq!(report.folder, out.display().to_string());
    assert!(out.join(format!("{pkg}.zip")).is_file());
    assert!(report.files.iter().any(|f| f == "game.scgame" || f.ends_with("/game.scgame")), "{:?}", report.files);
    assert!(report.files.iter().any(|f| f == "icon.png"), "{:?}", report.files);

    // Unzipped somewhere else, the package plays by itself.
    let zip = std::fs::read(report.zip.as_ref().unwrap()).unwrap();
    let unzipped = dir.path().join("unzipped");
    zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap().extract(&unzipped).unwrap();
    let folder = unzipped.join(&pkg);
    let exe = match Os::host() {
        Os::Macos => folder.join("Packed cube.app/Contents/MacOS/solidcraft-player"),
        os => folder.join(os.player_name()),
    };
    // The player finds the game beside it…
    let r = run_report(&exe, &["--headless", "--frames", "10"]);
    assert_eq!(r["game"], "Packed cube");
    assert_eq!(r["draws"], 3);
    // … and the launcher starts it (its options pass through).
    #[cfg(target_os = "linux")]
    {
        let r = run_report(&folder.join("play.sh"), &["--headless", "--frames", "10", "--hold", "key:Space@0..3"]);
        assert_eq!(r["game"], "Packed cube");
        assert_eq!(r["events"]["spawned"], 1);
    }

    // The one-file form carries the game inside the executable, and plays it from anywhere.
    let single = std::path::PathBuf::from(report.single_file.unwrap());
    let moved = dir.path().join("elsewhere").join(single.file_name().unwrap());
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(&single, &moved).unwrap();
    let r = run_report(&moved, &["--headless", "--frames", "10"]);
    assert_eq!(r["game"], "Packed cube");
    assert!(r["source"].as_str().unwrap().ends_with("(embedded)"), "{}", r["source"]);
}

#[test]
fn a_broken_embedded_trailer_is_an_error_not_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("broken");
    let mut data = std::fs::read(env!("CARGO_BIN_EXE_solidcraft-player")).unwrap();
    // Claims a bundle longer than the file.
    data.extend_from_slice(&(u64::MAX / 2).to_le_bytes());
    data.extend_from_slice(solidcraft_player::bundle::EMBED_MAGIC);
    std::fs::write(&exe, &data).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = Command::new(&exe).args(["--headless", "--frames", "1"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("embedded game"), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(solidcraft_game_build::package::EMBED_MAGIC, solidcraft_player::bundle::EMBED_MAGIC);
}
