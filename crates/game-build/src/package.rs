//! Standalone packages: a built game next to its player, ready to hand to someone.
//!
//! ```text
//! <out>/                                 the package folder: it runs as it is
//!   solidcraft-player[.exe]              the player (linux, windows)
//!   game.scgame  player.json             the bundle, and where it is
//!   icon.png  [icon.ico]                 the game's icon (windows also gets .ico)
//!   play.sh | play.bat                   the launcher
//!   <slug>.desktop                       (linux) a desktop entry that runs play.sh
//!   <Name>.app/                          (macos) the app bundle instead of the loose player
//!   README.txt
//!   <slug>-<version>-<os>-<arch>.zip     the files above under one top folder of that name
//!   <slug>-<version>-<os>-<arch>.run|.exe   with embed: one file, the player with the bundle appended
//!
//! web: <out>/ holds the web player, index.html, env.js, game.scgame, player.json, icon.png and
//! README.txt (any static host serves it), and <slug>-<version>-web.zip of the same.
//! ```
//!
//! The folder is written into, never emptied first, so `--out` may be a folder that holds other
//! things; the zip holds only the package's own files.
//!
//! The one-file form is the player executable followed by the `.scgame` bytes and a 16-byte
//! trailer: the bundle's length (u64, little-endian) and [`EMBED_MAGIC`]. The player looks for
//! the trailer at the end of its own file when it is started without a game.
//!
//! This part needs no CAD kernel: it packs bytes that are already built.
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::BuildError;
use crate::bundle::{BUNDLE_FILE, MAX_TOTAL_BYTES, PLAYER_MANIFEST_FILE, PlayerManifest, to_json};

/// The last 8 bytes of a player that carries its game.
pub const EMBED_MAGIC: &[u8; 8] = b"SCGAMEv1";
/// The trailer after an embedded bundle: its length, then [`EMBED_MAGIC`].
pub const EMBED_TRAILER_BYTES: usize = 16;
/// The web player's page, script and wasm, and its host shim.
pub const WEB_PLAYER_REQUIRED: &[&str] = &["solidcraft_player.js", "solidcraft_player_bg.wasm"];
/// The largest icon read from a game folder.
pub const MAX_ICON_BYTES: u64 = 16 << 20;
/// The largest player executable packed.
pub const MAX_PLAYER_BYTES: u64 = 1 << 30;

/// The system a native package is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "bake", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Linux,
    Windows,
    Macos,
}

impl Os {
    /// The system this program runs on (anything that is neither Windows nor macOS packs as
    /// Linux: a shell launcher and a plain executable).
    pub fn host() -> Os {
        if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Linux
        }
    }

    pub fn parse(text: &str) -> Result<Os, BuildError> {
        match text.to_ascii_lowercase().as_str() {
            "linux" => Ok(Os::Linux),
            "windows" | "win" | "win64" => Ok(Os::Windows),
            "macos" | "mac" | "darwin" | "osx" => Ok(Os::Macos),
            _ => Err(BuildError::Refused(format!("unknown system {text:?}: linux, windows or macos"))),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Windows => "windows",
            Os::Macos => "macos",
        }
    }

    /// The player executable's name on this system.
    pub fn player_name(self) -> &'static str {
        match self {
            Os::Windows => "solidcraft-player.exe",
            _ => "solidcraft-player",
        }
    }

    /// The Rust target triple the player is built for, for `cargo build --target`.
    pub fn triple(self, arch: &str) -> String {
        match self {
            Os::Linux => format!("{arch}-unknown-linux-gnu"),
            Os::Windows if cfg!(target_os = "windows") => format!("{arch}-pc-windows-msvc"),
            Os::Windows => format!("{arch}-pc-windows-gnu"),
            Os::Macos => format!("{arch}-apple-darwin"),
        }
    }
}

/// The processor this program runs on, in Rust's names (`x86_64`, `aarch64`).
pub fn host_arch() -> &'static str {
    std::env::consts::ARCH
}

/// An architecture name as it goes into a file name: 1 to 16 of `a-z 0-9 _`.
pub fn check_arch(arch: &str) -> Result<(), BuildError> {
    if arch.is_empty() || arch.len() > 16 || !arch.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(BuildError::Refused(format!("architecture {arch:?}: 1 to 16 of a-z, 0-9 and _ (x86_64, aarch64)")));
    }
    Ok(())
}

/// A name for files: lower case ASCII letters, digits, `.` (not first), `_` and `-`, at most 48.
pub fn slug(text: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '_' || (c == '.' && !out.is_empty()) {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let out = out.trim_end_matches(['-', '.']).to_owned();
    if out.is_empty() { fallback.to_owned() } else { out }
}

/// `<slug>-<version>-<os>-<arch>`, the package's folder and zip name.
pub fn package_name(name: &str, version: &str, os: Os, arch: &str) -> String {
    format!("{}-{}-{}-{arch}", slug(name, "game"), slug(version, "0"), os.name())
}

/// `<slug>-<version>-web`.
pub fn web_package_name(name: &str, version: &str) -> String {
    format!("{}-{}-web", slug(name, "game"), slug(version, "0"))
}

/// The player followed by the bundle and the trailer: one file that runs the game.
pub fn embed(player: &[u8], bundle: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(player.len() + bundle.len() + EMBED_TRAILER_BYTES);
    out.extend_from_slice(player);
    out.extend_from_slice(bundle);
    out.extend_from_slice(&(bundle.len() as u64).to_le_bytes());
    out.extend_from_slice(EMBED_MAGIC);
    out
}

/// The bundle a file carries after [`embed`], if it carries one.
pub fn embedded(file: &[u8]) -> Option<&[u8]> {
    let trailer_at = file.len().checked_sub(EMBED_TRAILER_BYTES)?;
    let trailer = file.get(trailer_at..)?;
    if trailer.get(8..)? != EMBED_MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(trailer.get(..8)?.try_into().ok()?);
    if len > MAX_TOTAL_BYTES {
        return None;
    }
    let start = trailer_at.checked_sub(usize::try_from(len).ok()?)?;
    file.get(start..trailer_at)
}

/// What to pack a native game for.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageOptions {
    pub os: Os,
    pub arch: String,
    /// Zip the folder too.
    pub zip: bool,
    /// Also write the one-file form (the player with the bundle appended).
    pub embed: bool,
    /// A PNG for the icon; `None` draws one from the game's name.
    pub icon_png: Option<Vec<u8>>,
}

impl Default for PackageOptions {
    fn default() -> Self {
        PackageOptions { os: Os::host(), arch: host_arch().to_owned(), zip: true, embed: false, icon_png: None }
    }
}

/// What was packed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "bake", derive(schemars::JsonSchema))]
pub struct PackageReport {
    /// `native` or `web`.
    pub target: String,
    pub name: String,
    pub version: String,
    /// `linux`, `windows`, `macos`, or `web`.
    pub os: String,
    /// `x86_64`, `aarch64`, …, or `wasm32`.
    pub arch: String,
    /// The package folder (the `out` asked for).
    pub folder: String,
    /// Every file in the folder, relative to it, sorted.
    pub files: Vec<String>,
    /// What starts the game, relative to the folder.
    pub launcher: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zip_bytes: Option<u64>,
    /// The one-file form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub single_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub single_file_bytes: Option<u64>,
}

fn io(path: &Path, e: impl std::fmt::Display) -> BuildError {
    BuildError::Io { path: path.display().to_string(), message: e.to_string() }
}

/// Reads at most `limit` bytes of a file, refusing a larger one.
pub(crate) fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, BuildError> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).map_err(|e| io(path, e))?;
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data).map_err(|e| io(path, e))?;
    if data.len() as u64 > limit {
        return Err(BuildError::TooLarge { what: path.display().to_string(), limit });
    }
    Ok(data)
}

/// A file of the package: its path in the folder, bytes, and whether it runs.
struct Entry {
    path: String,
    data: Vec<u8>,
    exec: bool,
}

/// Writes the entries into `folder`, and zips them under one top folder named `top` into `zip`
/// when asked.
fn write_package(folder: &Path, top: &str, entries: &[Entry], zip: Option<&Path>) -> Result<(Vec<String>, Option<u64>), BuildError> {
    std::fs::create_dir_all(folder).map_err(|e| io(folder, e))?;
    for e in entries {
        let path = folder.join(&e.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| io(parent, err))?;
        }
        std::fs::write(&path, &e.data).map_err(|err| io(&path, err))?;
        set_exec(&path, e.exec)?;
    }
    let mut files: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    files.sort();
    let Some(zip_path) = zip else { return Ok((files, None)) };
    let zip_err = |e: zip::result::ZipError| io(zip_path, e);
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    for e in sorted {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .large_file(e.data.len() as u64 >= u32::MAX as u64)
            .unix_permissions(if e.exec { 0o755 } else { 0o644 });
        z.start_file(format!("{top}/{}", e.path), options).map_err(zip_err)?;
        z.write_all(&e.data).map_err(|err| io(zip_path, err))?;
    }
    let bytes = z.finish().map_err(zip_err)?.into_inner();
    if let Some(parent) = zip_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
    }
    std::fs::write(zip_path, &bytes).map_err(|e| io(zip_path, e))?;
    Ok((files, Some(bytes.len() as u64)))
}

fn set_exec(path: &Path, exec: bool) -> Result<(), BuildError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 })).map_err(|e| io(path, e))?;
    }
    #[cfg(not(unix))]
    let _ = (path, exec);
    Ok(())
}

fn player_json(name: &str, version: &str, target: &str) -> Result<Vec<u8>, BuildError> {
    to_json(&PlayerManifest { name: name.to_owned(), version: version.to_owned(), target: target.to_owned(), ..PlayerManifest::default() })
}

/// A shell-safe rendering of a game name for scripts and desktop files: printable ASCII other
/// than quotes, backslashes, `$`, `%` and backquotes.
fn plain_title(name: &str) -> String {
    let t: String = name.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').filter(|c| !"\"'\\$`%!^&|<>;".contains(*c)).take(64).collect();
    let t = t.trim().to_owned();
    if t.is_empty() { "SolidCraft game".to_owned() } else { t }
}

fn readme(title: &str, version: &str, os: Os, how: &str) -> Vec<u8> {
    format!(
        "{title} {version}\n\nA game made with SolidCraft, packed for {os}.\n\n{how}\n\nWhat is here:\n  game.scgame   the game: scenes, baked CAD models, materials, scripts and graphs\n  player.json   tells the player where the game is\n  icon.png      the game's icon\n\nThe player takes these options after the game:\n  --headless --frames N   run N steps without a window and print a JSON report\n  --scene NAME            start in another scene\n\nKeys the game does not use itself: Escape quits, P pauses, . steps while paused, F3 shows frame times.\n",
        os = os.name()
    )
    .into_bytes()
}

/// Packs a native game: `player` (the executable's bytes, for `options.os`) and the `.scgame`
/// `bundle` into `out`, zipped as `<out>/<package name>.zip` when asked, and the one-file form
/// when asked.
pub fn package_native(out: &Path, name: &str, version: &str, bundle: &[u8], player: &[u8], options: &PackageOptions) -> Result<PackageReport, BuildError> {
    check_arch(&options.arch)?;
    if bundle.len() as u64 > MAX_TOTAL_BYTES {
        return Err(BuildError::TooLarge { what: "the bundle".into(), limit: MAX_TOTAL_BYTES });
    }
    let os = options.os;
    let pkg = package_name(name, version, os, &options.arch);
    let game_slug = slug(name, "game");
    let title = plain_title(name);
    let icon = match &options.icon_png {
        Some(png) => {
            check_png(png)?;
            png.clone()
        }
        None => icon::default_icon(name)?,
    };
    let manifest = player_json(name, version, "native")?;
    let mut entries = Vec::new();
    let launcher;
    match os {
        Os::Linux => {
            entries.push(Entry { path: os.player_name().into(), data: player.to_vec(), exec: true });
            entries.push(Entry {
                path: "play.sh".into(),
                data: format!(
                    "#!/bin/sh\n# Starts {title}: the SolidCraft player with the game beside it. Options pass through (--headless --frames N).\ncd \"$(dirname \"$0\")\" || exit 1\nexec ./solidcraft-player game.scgame \"$@\"\n"
                )
                .into_bytes(),
                exec: true,
            });
            entries.push(Entry {
                path: format!("{game_slug}.desktop"),
                data: format!(
                    "[Desktop Entry]\nType=Application\nName={title}\nComment=A game made with SolidCraft\nExec=sh -c 'cd \"$(dirname \"%k\")\" && ./play.sh'\nIcon=./icon.png\nTerminal=false\nCategories=Game;\n"
                )
                .into_bytes(),
                exec: true,
            });
            entries.push(Entry { path: "README.txt".into(), data: readme(&title, version, os, "Run ./play.sh (or ./solidcraft-player, which finds game.scgame beside it)."), exec: false });
            launcher = "play.sh".to_owned();
        }
        Os::Windows => {
            entries.push(Entry { path: os.player_name().into(), data: player.to_vec(), exec: true });
            entries.push(Entry {
                path: "play.bat".into(),
                data: format!("@echo off\r\nrem Starts {title}: the SolidCraft player with the game beside it.\r\n\"%~dp0solidcraft-player.exe\" \"%~dp0game.scgame\" %*\r\n")
                    .into_bytes(),
                exec: false,
            });
            entries.push(Entry { path: "icon.ico".into(), data: icon::ico_from_png(&icon)?, exec: false });
            entries.push(Entry {
                path: "README.txt".into(),
                data: String::from_utf8_lossy(&readme(&title, version, os, "Double-click play.bat (or solidcraft-player.exe, which finds game.scgame beside it)."))
                    .replace('\n', "\r\n")
                    .into_bytes(),
                exec: false,
            });
            launcher = "play.bat".to_owned();
        }
        Os::Macos => {
            let app = format!("{title}.app");
            let id = format!("org.solidcraft.game.{}", game_slug.replace(['_', '.'], "-"));
            entries.push(Entry { path: format!("{app}/Contents/MacOS/{}", os.player_name()), data: player.to_vec(), exec: true });
            entries.push(Entry { path: format!("{app}/Contents/MacOS/{BUNDLE_FILE}"), data: bundle.to_vec(), exec: false });
            entries.push(Entry { path: format!("{app}/Contents/MacOS/{PLAYER_MANIFEST_FILE}"), data: manifest.clone(), exec: false });
            entries.push(Entry { path: format!("{app}/Contents/Resources/icon.icns"), data: icon::icns_from_png(&icon), exec: false });
            let v = xml(&slug(version, "0"));
            entries.push(Entry {
                path: format!("{app}/Contents/Info.plist"),
                data: format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>CFBundleExecutable</key><string>solidcraft-player</string>\n  <key>CFBundleIdentifier</key><string>{id}</string>\n  <key>CFBundleName</key><string>{name}</string>\n  <key>CFBundleDisplayName</key><string>{name}</string>\n  <key>CFBundleIconFile</key><string>icon</string>\n  <key>CFBundlePackageType</key><string>APPL</string>\n  <key>CFBundleShortVersionString</key><string>{v}</string>\n  <key>CFBundleVersion</key><string>{v}</string>\n  <key>LSMinimumSystemVersion</key><string>11.0</string>\n  <key>NSHighResolutionCapable</key><true/>\n</dict>\n</plist>\n",
                    name = xml(&title),
                )
                .into_bytes(),
                exec: false,
            });
            entries.push(Entry {
                path: "README.txt".into(),
                data: readme(
                    &title,
                    version,
                    os,
                    &format!(
                        "Open {app}. It is not signed: the first time, right-click it and choose Open, or run\n  xattr -dr com.apple.quarantine \"{app}\""
                    ),
                ),
                exec: false,
            });
            launcher = app;
        }
    }
    if os != Os::Macos {
        entries.push(Entry { path: BUNDLE_FILE.into(), data: bundle.to_vec(), exec: false });
        entries.push(Entry { path: PLAYER_MANIFEST_FILE.into(), data: manifest, exec: false });
    }
    entries.push(Entry { path: "icon.png".into(), data: icon, exec: false });
    let folder = out.to_path_buf();
    let zip = options.zip.then(|| out.join(format!("{pkg}.zip")));
    let (files, zip_bytes) = write_package(&folder, &pkg, &entries, zip.as_deref())?;
    let (single_file, single_file_bytes) = if options.embed {
        let path = out.join(match os {
            Os::Windows => format!("{pkg}.exe"),
            Os::Linux => format!("{pkg}.run"),
            Os::Macos => format!("{pkg}-player"),
        });
        let data = embed(player, bundle);
        std::fs::write(&path, &data).map_err(|e| io(&path, e))?;
        set_exec(&path, true)?;
        (Some(path.display().to_string()), Some(data.len() as u64))
    } else {
        (None, None)
    };
    Ok(PackageReport {
        target: "native".into(),
        name: name.to_owned(),
        version: version.to_owned(),
        os: os.name().into(),
        arch: options.arch.clone(),
        folder: folder.display().to_string(),
        files,
        launcher,
        zip: zip.map(|z| z.display().to_string()),
        zip_bytes,
        single_file,
        single_file_bytes,
    })
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The page that starts the web player when the player folder brings none.
pub const WEB_SHELL: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, user-scalable=no">
<title>SolidCraft game</title>
<link rel="icon" href="icon.png">
<script type="importmap">{ "imports": { "env": "./env.js" } }</script>
<style>html,body{margin:0;height:100%;background:#0d0f14;color:#c8ccd4;font:14px system-ui,sans-serif;overflow:hidden}#player{display:block;width:100vw;height:100vh;outline:none}#status{position:fixed;left:12px;bottom:10px}</style>
</head>
<body>
<canvas id="player" tabindex="0"></canvas>
<div id="status">Loading…</div>
<script type="module">
const status = document.getElementById("status");
try {
  const player = await import("./solidcraft_player.js");
  await player.default();
  document.getElementById("player").focus();
} catch (e) {
  status.textContent = "This game's player could not start: " + e;
}
</script>
</body>
</html>
"#;

/// The player's clock shim, for a player folder that has none (the player imports `env`).
pub const WEB_ENV_JS: &str = "// The one host function the player's script engine imports on the web: the clock in microseconds.\nexport function __rquickjs_host_now_us() {\n  return Date.now() * 1000;\n}\n";

/// Packs a web game: every file of the web player folder, the bundle, `player.json`, the icon
/// and (when the player has none) a page and `env.js`, into `out`, zipped as
/// `<out>/<slug>-<version>-web.zip` when asked. The folder runs from any static host.
pub fn package_web(out: &Path, name: &str, version: &str, bundle: &[u8], player_dir: &Path, zip: bool, icon_png: Option<Vec<u8>>) -> Result<PackageReport, BuildError> {
    if bundle.len() as u64 > MAX_TOTAL_BYTES {
        return Err(BuildError::TooLarge { what: "the bundle".into(), limit: MAX_TOTAL_BYTES });
    }
    let mut names: Vec<String> = std::fs::read_dir(player_dir)
        .map_err(|e| io(player_dir, e))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && n != BUNDLE_FILE && n != PLAYER_MANIFEST_FILE && n != "README.md" && n != "icon.png")
        .collect();
    names.sort();
    for need in WEB_PLAYER_REQUIRED {
        if !names.iter().any(|n| n == need) {
            return Err(BuildError::Refused(format!("the web player folder {} has no {need}", player_dir.display())));
        }
    }
    let mut entries = Vec::new();
    let mut total = 0u64;
    for n in &names {
        let data = read_capped(&player_dir.join(n), MAX_PLAYER_BYTES)?;
        total += data.len() as u64;
        if total > MAX_PLAYER_BYTES {
            return Err(BuildError::TooLarge { what: player_dir.display().to_string(), limit: MAX_PLAYER_BYTES });
        }
        entries.push(Entry { path: n.clone(), data, exec: false });
    }
    let title = plain_title(name);
    if !names.iter().any(|n| n == "index.html") {
        entries.push(Entry { path: "index.html".into(), data: WEB_SHELL.replace("SolidCraft game", &xml(&title)).into_bytes(), exec: false });
    } else if let Some(page) = entries.iter_mut().find(|e| e.path == "index.html") {
        // The player's own page, titled for the game.
        let text = String::from_utf8_lossy(&page.data).replacen("<title>SolidCraft game</title>", &format!("<title>{}</title>", xml(&title)), 1);
        page.data = text.into_bytes();
    }
    if !names.iter().any(|n| n == "env.js") {
        entries.push(Entry { path: "env.js".into(), data: WEB_ENV_JS.as_bytes().to_vec(), exec: false });
    }
    let icon = match icon_png {
        Some(png) => {
            check_png(&png)?;
            png
        }
        None => icon::default_icon(name)?,
    };
    entries.push(Entry { path: "icon.png".into(), data: icon, exec: false });
    entries.push(Entry { path: BUNDLE_FILE.into(), data: bundle.to_vec(), exec: false });
    entries.push(Entry { path: PLAYER_MANIFEST_FILE.into(), data: player_json(name, version, "web")?, exec: false });
    entries.push(Entry {
        path: "README.txt".into(),
        data: format!(
            "{title} {version}\n\nA game made with SolidCraft, packed for the web. Put this folder on any static web host and open index.html\nthrough it (browsers do not run WebAssembly modules from file:// pages). To try it here:\n  python3 -m http.server 8000   then open http://127.0.0.1:8000/\n\nIt needs a browser with WebGPU or WebGL2.\n"
        )
        .into_bytes(),
        exec: false,
    });
    let pkg = web_package_name(name, version);
    let folder = out.to_path_buf();
    let zip_path = zip.then(|| out.join(format!("{pkg}.zip")));
    let (files, zip_bytes) = write_package(&folder, &pkg, &entries, zip_path.as_deref())?;
    Ok(PackageReport {
        target: "web".into(),
        name: name.to_owned(),
        version: version.to_owned(),
        os: "web".into(),
        arch: "wasm32".into(),
        folder: folder.display().to_string(),
        files,
        launcher: "index.html".into(),
        zip: zip_path.map(|z| z.display().to_string()),
        zip_bytes,
        single_file: None,
        single_file_bytes: None,
    })
}

/// Refuses bytes that are not a PNG of a sane size.
fn check_png(png: &[u8]) -> Result<(), BuildError> {
    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let reader = decoder.read_info().map_err(|e| BuildError::Refused(format!("the icon is not a PNG: {e}")))?;
    let info = reader.info();
    if info.width == 0 || info.height == 0 || info.width > 4096 || info.height > 4096 {
        return Err(BuildError::Refused(format!("the icon is {}x{}: 1 to 4096 pixels a side", info.width, info.height)));
    }
    Ok(())
}

/// Where a game folder's own icon is, if it has one (`icon.png` beside `game.json`).
pub fn game_icon(folder: &Path) -> Result<Option<Vec<u8>>, BuildError> {
    let path: PathBuf = folder.join("icon.png");
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() => Ok(Some(read_capped(&path, MAX_ICON_BYTES)?)),
        _ => Ok(None),
    }
}

/// Icons: one drawn from the game's name, and the Windows and macOS containers for a PNG.
pub mod icon {
    use crate::BuildError;

    /// The drawn icon's size in pixels.
    pub const SIZE: u32 = 256;

    /// A stable hue from the name (FNV-1a).
    fn hue(name: &str) -> f64 {
        let mut h: u32 = 0x811c_9dc5;
        for b in name.bytes() {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
        f64::from(h % 360)
    }

    fn hsl(h: f64, s: f64, l: f64) -> [f64; 3] {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let hp = h / 60.0;
        let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c / 2.0;
        [r + m, g + m, b + m]
    }

    /// Which face of the drawn cube a point (in 0..1 icon units) is on: 0 top, 1 left, 2 right.
    fn cube_face(x: f64, y: f64) -> Option<usize> {
        // An isometric cube centred in the icon: a hexagon of radius 0.34 around (0.5, 0.53).
        let (cx, cy, r) = (0.5, 0.53, 0.34);
        let (dx, dy) = (x - cx, y - cy);
        let half = r * 0.866_025_403_784_438_6;
        if dx.abs() > half {
            return None;
        }
        // The hexagon's slanted edges: |dy| + |dx| * tan(30°) <= r.
        if dy.abs() + dx.abs() * 0.577_350_269_189_625_8 > r {
            return None;
        }
        // The top face lies above the two edges from the centre to the upper corners.
        if dy < -dx.abs() * 0.577_350_269_189_625_8 {
            return Some(0);
        }
        Some(if dx < 0.0 { 1 } else { 2 })
    }

    /// An original icon for a game: a rounded tile in a colour taken from the name, with a shaded
    /// isometric cube (every object in a SolidCraft game is a solid), as a 256-pixel PNG.
    pub fn default_icon(name: &str) -> Result<Vec<u8>, BuildError> {
        let h = hue(name);
        let bg_top = hsl(h, 0.55, 0.42);
        let bg_bottom = hsl(h, 0.6, 0.24);
        let faces = [hsl((h + 30.0) % 360.0, 0.25, 0.92), hsl((h + 30.0) % 360.0, 0.2, 0.72), hsl((h + 30.0) % 360.0, 0.2, 0.55)];
        let n = SIZE as usize;
        let mut rgba = vec![0u8; n * n * 4];
        const SS: usize = 4;
        for py in 0..n {
            for px in 0..n {
                let mut acc = [0.0f64; 4];
                for sy in 0..SS {
                    for sx in 0..SS {
                        let x = (px as f64 + (sx as f64 + 0.5) / SS as f64) / n as f64;
                        let y = (py as f64 + (sy as f64 + 0.5) / SS as f64) / n as f64;
                        // A rounded square with a 0.18 corner radius and a 0.03 margin.
                        let (m, rr) = (0.03, 0.18);
                        let qx = ((x - 0.5).abs() - (0.5 - m - rr)).max(0.0);
                        let qy = ((y - 0.5).abs() - (0.5 - m - rr)).max(0.0);
                        if qx * qx + qy * qy > rr * rr {
                            continue;
                        }
                        let c = match cube_face(x, y) {
                            Some(f) => faces.get(f).copied().unwrap_or([1.0; 3]),
                            None => {
                                let t = y;
                                [0, 1, 2].map(|i| bg_top[i] * (1.0 - t) + bg_bottom[i] * t)
                            }
                        };
                        acc[0] += c[0];
                        acc[1] += c[1];
                        acc[2] += c[2];
                        acc[3] += 1.0;
                    }
                }
                let samples = (SS * SS) as f64;
                let a = acc[3] / samples;
                let i = (py * n + px) * 4;
                if let Some(px) = rgba.get_mut(i..i + 4) {
                    if acc[3] > 0.0 {
                        for k in 0..3 {
                            px[k] = ((acc[k] / acc[3]).clamp(0.0, 1.0) * 255.0).round() as u8;
                        }
                    }
                    px[3] = (a * 255.0).round() as u8;
                }
            }
        }
        encode_png(SIZE, SIZE, &rgba)
    }

    /// RGBA8 pixels as a PNG.
    pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, BuildError> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, width, height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().map_err(|e| BuildError::Bundle(format!("icon: {e}")))?;
            w.write_image_data(rgba).map_err(|e| BuildError::Bundle(format!("icon: {e}")))?;
            w.finish().map_err(|e| BuildError::Bundle(format!("icon: {e}")))?;
        }
        Ok(out)
    }

    /// The PNG's width and height from its header.
    fn png_size(png: &[u8]) -> Option<(u32, u32)> {
        let w = u32::from_be_bytes(png.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(png.get(20..24)?.try_into().ok()?);
        Some((w, h))
    }

    /// A Windows `.ico` holding the PNG as its one image (Windows Vista and later read these).
    pub fn ico_from_png(png: &[u8]) -> Result<Vec<u8>, BuildError> {
        let (w, h) = png_size(png).ok_or_else(|| BuildError::Refused("the icon is not a PNG".into()))?;
        let dim = |v: u32| if v >= 256 { 0u8 } else { v as u8 };
        let len = u32::try_from(png.len()).map_err(|_| BuildError::Refused("the icon is too large".into()))?;
        let mut out = Vec::with_capacity(22 + png.len());
        out.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        out.extend_from_slice(&[dim(w), dim(h), 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&22u32.to_le_bytes());
        out.extend_from_slice(png);
        Ok(out)
    }

    /// A macOS `.icns` holding the PNG (as the 256-pixel `ic08` image).
    pub fn icns_from_png(png: &[u8]) -> Vec<u8> {
        let entry = (png.len() + 8) as u32;
        let mut out = Vec::with_capacity(png.len() + 16);
        out.extend_from_slice(b"icns");
        out.extend_from_slice(&(entry + 8).to_be_bytes());
        out.extend_from_slice(b"ic08");
        out.extend_from_slice(&entry.to_be_bytes());
        out.extend_from_slice(png);
        out
    }
}
