//! Self-update from the repository's GitHub Releases
//! (`docs/specs/self-update.md`).
//!
//! A release carries one binary per platform (`pi-desktop-linux-x86_64`,
//! `pi-desktop-macos-aarch64`) and `SHA256SUMS`. [`check`] reports a release
//! newer than this build; [`install`] downloads the platform binary, checks it
//! against `SHA256SUMS` (integrity, not a signature) and only then renames it
//! over the executable; [`restart`] runs the new executable in this process.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context as _, Result, bail};
use ring::digest::{SHA256, digest};
use serde::Deserialize;

/// The latest release of the repository this app is built from.
pub const RELEASES_API: &str = "https://api.github.com/repos/Osso/pi-desktop/releases/latest";

const SUMS_ASSET: &str = "SHA256SUMS";

/// Release Manager owns the installed tree and restarts its user service.
pub fn asset_name() -> Option<&'static str> {
    let executable = current_exe()
        .inspect_err(|error| log::warn!("self-update: {error:#}"))
        .ok()?;
    asset_for_install(&executable)
}

pub(crate) fn managed_install(executable: &Path) -> bool {
    executable.ends_with(".local/libexec/pi-desktop/pi-desktop")
}

fn asset_for_install(executable: &Path) -> Option<&'static str> {
    if managed_install(executable) {
        return None;
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("pi-desktop-linux-x86_64"),
        ("macos", "aarch64") => Some("pi-desktop-macos-aarch64"),
        _ => None,
    }
}

/// A release newer than this build, with the URLs [`install`] needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    /// The release version without the leading `v`, e.g. `0.2.1`.
    pub version: String,
    binary_url: String,
    sums_url: String,
}

/// What the sidebar can offer while it checks for and installs releases.
#[derive(Debug, Default, PartialEq)]
pub enum UpdateState {
    #[default]
    Current,
    Available(Update),
    Installing(String),
    Failed(Update, String),
}

impl UpdateState {
    /// Reconcile a successful check without interrupting an install or hiding
    /// a retry for the same download.
    pub fn apply_release_check(&mut self, latest: Option<Update>) -> bool {
        match (&*self, &latest) {
            (Self::Installing(_), _) | (Self::Current, None) => return false,
            (Self::Available(old) | Self::Failed(old, _), Some(new)) if old == new => return false,
            _ => {}
        }
        *self = latest.map_or(Self::Current, Self::Available);
        true
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(concat!("pi-desktop/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

fn get(url: &str, timeout: Duration) -> Result<Vec<u8>> {
    let response = client(timeout)?
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .with_context(|| format!("GET {url}"))?;
    Ok(response
        .bytes()
        .with_context(|| format!("read {url}"))?
        .to_vec())
}

/// The release at `api` when it is newer than `current` and has `asset`.
pub fn check(api: &str, current: &str, asset: &str) -> Result<Option<Update>> {
    let release: Release = serde_json::from_slice(&get(api, Duration::from_secs(30))?)
        .context("read the latest release")?;
    let version = release.tag_name.trim_start_matches('v');
    if !is_newer(version, current)? {
        return Ok(None);
    }
    let url = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.clone())
            .with_context(|| format!("release {} has no {name}", release.tag_name))
    };
    Ok(Some(Update {
        version: version.to_owned(),
        binary_url: url(asset)?,
        sums_url: url(SUMS_ASSET)?,
    }))
}

fn parse_version(version: &str) -> Result<Vec<u64>> {
    version
        .split('.')
        .map(|part| part.parse::<u64>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("version {version:?} is not numeric x.y.z"))
}

fn is_newer(candidate: &str, current: &str) -> Result<bool> {
    Ok(parse_version(candidate)? > parse_version(current)?)
}

/// `sha256sum` separates the digest and filename with a space and a mode marker.
fn expected_digest(sums: &str, asset: &str) -> Result<String> {
    sums.lines()
        .find_map(|line| {
            let (digest, marked_name) = line.split_once(' ')?;
            let name = marked_name.strip_prefix([' ', '*'])?;
            (name == asset).then(|| digest.to_ascii_lowercase())
        })
        .with_context(|| format!("{SUMS_ASSET} lists no {asset}"))
}

fn hex_digest(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Download `update`'s `asset`, verify it against the release's
/// `SHA256SUMS`, and replace `exe` with it. On any error `exe` is unchanged.
pub fn install(update: &Update, asset: &str, exe: &Path) -> Result<()> {
    let sums = String::from_utf8(get(&update.sums_url, Duration::from_secs(30))?)
        .context("SHA256SUMS is not text")?;
    let expected = expected_digest(&sums, asset)?;
    let binary = get(&update.binary_url, Duration::from_secs(600))?;
    let actual = hex_digest(&binary);
    if actual != expected {
        bail!("checksum mismatch for {asset}: expected {expected}, downloaded {actual}");
    }
    replace_executable(exe, &binary).with_context(|| format!("replace {}", exe.display()))
}

/// Write `binary` next to `exe`, then rename it over `exe` (atomic on one
/// filesystem, and allowed while `exe` runs).
fn replace_executable(exe: &Path, binary: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = exe.parent().context("executable has no parent directory")?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    staged.write_all(binary)?;
    staged
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o755))?;
    staged.as_file().sync_all()?;
    staged.persist(exe)?;
    Ok(())
}

/// The running executable, resolved before [`install`] renames over it (on
/// Linux the process's own link then names the deleted file).
pub fn current_exe() -> Result<PathBuf> {
    std::env::current_exe()?
        .canonicalize()
        .context("resolve the running executable")
}

/// Replace this process with `exe` and the same arguments; returns only on failure.
pub fn restart(exe: &Path) -> anyhow::Error {
    use std::os::unix::process::CommandExt as _;
    let err = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .exec();
    anyhow::Error::new(err).context(format!("restart {}", exe.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        io::{BufRead as _, BufReader},
        net::{SocketAddr, TcpListener, TcpStream},
        os::unix::fs::PermissionsExt as _,
        sync::mpsc,
        thread::JoinHandle,
    };

    const ASSET: &str = "pi-desktop-linux-x86_64";

    #[test]
    fn managed_desktop_never_offers_an_in_place_update() {
        let managed = Path::new("/home/example/.local/libexec/pi-desktop/pi-desktop");
        assert_eq!(asset_for_install(managed), None);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        assert_eq!(
            asset_for_install(Path::new("/home/example/.local/bin/pi-desktop")),
            Some(ASSET)
        );
    }

    pub(crate) struct ReleaseFixture {
        pub url: String,
        addr: SocketAddr,
        stop: mpsc::Sender<()>,
        worker: Option<JoinHandle<()>>,
    }

    impl Drop for ReleaseFixture {
        fn drop(&mut self) {
            // If the receiver has already exited, join reports its result.
            let _ = self.stop.send(());
            let joined = self.worker.take().unwrap().join();
            if !std::thread::panicking() {
                joined.expect("release fixture worker failed");
            }
        }
    }

    /// Serve release metadata, its binary and checksums until the fixture is dropped.
    pub(crate) fn release(tag: &str, binary: &[u8], digest: &str) -> ReleaseFixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let json = serde_json::json!({"tag_name": tag, "assets": [
            {"name": ASSET, "browser_download_url": format!("{base}/dl/{ASSET}")},
            {"name": "SHA256SUMS", "browser_download_url": format!("{base}/dl/SHA256SUMS")},
        ]});
        let files: HashMap<String, Vec<u8>> = HashMap::from([
            ("/latest".to_owned(), json.to_string().into_bytes()),
            (format!("/dl/{ASSET}"), binary.to_vec()),
            (
                "/dl/SHA256SUMS".to_owned(),
                format!("{digest}  {ASSET}\n0000  pi-desktop-macos-aarch64\n").into_bytes(),
            ),
        ]);
        listener.set_nonblocking(true).unwrap();
        let (stop, shutdown) = mpsc::channel();
        let worker = std::thread::spawn(move || serve_release(listener, files, shutdown));
        ReleaseFixture {
            url: format!("{base}/latest"),
            addr,
            stop,
            worker: Some(worker),
        }
    }

    fn serve_release(
        listener: TcpListener,
        files: HashMap<String, Vec<u8>>,
        shutdown: mpsc::Receiver<()>,
    ) {
        loop {
            match listener.accept() {
                Ok((stream, _)) => serve_request(stream, &files),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if shutdown.recv_timeout(Duration::from_millis(5)).is_ok() {
                        break;
                    }
                }
                Err(err) => panic!("accept release fixture connection: {err}"),
            }
        }
    }

    fn serve_request(mut stream: TcpStream, files: &HashMap<String, Vec<u8>>) {
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        // Read the whole request head: closing with unread bytes resets the connection.
        let mut reader = BufReader::new(&stream);
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        let mut header = String::new();
        while reader.read_line(&mut header).unwrap() > 2 {
            header.clear();
        }
        let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
        let (status, body) = match files.get(&path) {
            Some(body) => ("200 OK", body.clone()),
            None => ("404 Not Found", Vec::new()),
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
    }

    fn installed(dir: &Path) -> PathBuf {
        let exe = dir.join("pi-desktop");
        std::fs::write(&exe, b"old build").unwrap();
        exe
    }

    #[test]
    fn dropping_a_release_fixture_closes_its_listener() {
        let api = release("v0.2.1", b"build", "unused");
        let addr = api.addr;
        assert!(check(&api.url, "0.2.0", ASSET).unwrap().is_some());
        drop(api);
        let result = TcpStream::connect(addr);
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::ConnectionRefused
        );
    }

    #[test]
    fn a_newer_release_is_an_update_and_the_same_or_older_is_not() {
        let new = b"new build";
        let api = release("v0.2.1", new, &hex_digest(new));
        let update = check(&api.url, "0.2.0", ASSET)
            .unwrap()
            .expect("0.2.1 > 0.2.0");
        assert_eq!(update.version, "0.2.1");
        assert_eq!(check(&api.url, "0.2.1", ASSET).unwrap(), None);
        assert_eq!(
            check(&api.url, "0.10.0", ASSET).unwrap(),
            None,
            "numeric, not text, order"
        );
    }

    #[test]
    fn periodic_check_removes_withdrawn_offers_and_refreshes_retries() {
        let offer = |version: &str| Update {
            version: version.into(),
            binary_url: format!("https://example.test/{version}/{ASSET}"),
            sums_url: format!("https://example.test/{version}/{SUMS_ASSET}"),
        };
        let mut state = UpdateState::Available(offer("0.3.1"));
        assert!(state.apply_release_check(None));
        assert_eq!(state, UpdateState::Current);

        let retry = || UpdateState::Failed(offer("0.3.1"), "download failed".into());
        state = retry();
        assert!(!state.apply_release_check(Some(offer("0.3.1"))));
        assert_eq!(state, retry());
        assert!(state.apply_release_check(Some(offer("0.3.2"))));
        assert_eq!(state, UpdateState::Available(offer("0.3.2")));

        state = UpdateState::Installing("0.3.1".into());
        assert!(!state.apply_release_check(None));
        assert_eq!(state, UpdateState::Installing("0.3.1".into()));
    }

    #[test]
    fn missing_downloads_report_the_failed_url_and_preserve_the_executable() {
        let api = release("v0.2.1", b"new build", &hex_digest(b"new build"));
        let offer = check(&api.url, "0.2.0", ASSET).unwrap().unwrap();
        for missing in [SUMS_ASSET, ASSET] {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            let missing_url = format!("http://{}/withdrawn/{missing}", api.addr);
            let mut update = offer.clone();
            if missing == SUMS_ASSET {
                update.sums_url = missing_url.clone();
            } else {
                update.binary_url = missing_url.clone();
            }

            let err = install(&update, ASSET, &exe).unwrap_err();
            let detail = format!("{err:#}");
            assert!(detail.contains(&missing_url), "{detail}");
            let http_error = err.downcast_ref::<reqwest::Error>().unwrap();
            assert_eq!(http_error.status(), Some(reqwest::StatusCode::NOT_FOUND));
            assert_eq!(std::fs::read(exe).unwrap(), b"old build");
        }
    }

    #[test]
    fn a_bad_checksum_leaves_the_installed_executable_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let exe = installed(dir.path());
        let api = release("v0.2.1", b"tampered build", &hex_digest(b"new build"));
        let update = check(&api.url, "0.2.0", ASSET).unwrap().unwrap();
        let err = install(&update, ASSET, &exe).unwrap_err();
        assert!(err.to_string().contains("checksum mismatch"), "{err:#}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"old build");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no staged file left behind");
    }

    #[test]
    fn a_verified_download_replaces_only_the_executable() {
        let test_binary = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(test_binary.parent().unwrap()).unwrap();
        let exe = installed(dir.path());
        let neighbor = dir
            .path()
            .join(format!(".pi-desktop-update-{}", std::process::id()));
        std::fs::write(&neighbor, b"keep this file").unwrap();
        let new = b"#!/bin/sh\necho new build\n";
        let api = release("v0.2.1", new, &hex_digest(new).to_ascii_uppercase());
        let update = check(&api.url, "0.2.0", ASSET).unwrap().unwrap();
        install(&update, ASSET, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), new);
        assert_eq!(std::fs::read(&neighbor).unwrap(), b"keep this file");
        let mode = std::fs::metadata(&exe).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        let out = std::process::Command::new(&exe).output().unwrap();
        assert_eq!(out.stdout, b"new build\n");
    }

    #[test]
    fn checksum_lookup_preserves_the_filename_after_the_mode_marker() {
        let plain = hex_digest(b"plain");
        let star = hex_digest(b"star");
        let space = hex_digest(b"space");
        for mode in [' ', '*'] {
            let others = format!("{star} {mode}*note\n{space} {mode} note\n");
            assert!(expected_digest(&others, "note").is_err());
            let sums = format!("{others}{plain} {mode}note\n");
            assert_eq!(expected_digest(&sums, "note").unwrap(), plain);
            assert_eq!(expected_digest(&sums, "*note").unwrap(), star);
            assert_eq!(expected_digest(&sums, " note").unwrap(), space);
        }
    }

    #[test]
    fn the_sha256_of_known_bytes() {
        assert_eq!(
            hex_digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
