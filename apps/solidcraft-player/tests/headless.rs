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
