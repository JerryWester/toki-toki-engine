//! Compares files with those of a release and replaces them.

use std::fs::{self, File};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// The list of the release's files and their checksums, as `sha256sum` writes it.
const SUMS: &str = "SHA256SUMS";

/// A release is taken down for a few seconds while the next one goes up.
const TRIES: u32 = 4;

pub struct Release {
    url: String,
    agent: Agent,
    /// Between two tries.
    pause: Duration,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Current,
    Updated,
}

impl Release {
    pub fn new(url: String) -> Self {
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(15 * 60)))
            .build()
            .into();
        Self {
            url,
            agent,
            pause: Duration::from_secs(8),
        }
    }

    /// Makes the file at `path` the same as the one with this name in the
    /// release. If anything goes wrong, the file stays as it was.
    pub fn update(&self, name: &str, path: &Path) -> Result<Outcome, String> {
        // Left by the last update, when the program may still have been running.
        let _ = fs::remove_file(with_ending(path, "old"));
        let mut tried = 1;
        loop {
            match self.try_update(name, path) {
                Err(e) if tried < TRIES => {
                    println!("{e}");
                    println!("Trying again in {} seconds.", self.pause.as_secs());
                    std::thread::sleep(self.pause);
                    tried += 1;
                }
                result => return result,
            }
        }
    }

    fn try_update(&self, name: &str, path: &Path) -> Result<Outcome, String> {
        let mut sums = String::new();
        self.get(SUMS)?
            .1
            .read_to_string(&mut sums)
            .map_err(|e| format!("{SUMS}: {e}"))?;
        let wanted = sum_of(&sums, name).ok_or_else(|| format!("the release has no {name}"))?;
        if checksum(path).is_some_and(|sum| sum == wanted) {
            return Ok(Outcome::Current);
        }
        let new = with_ending(path, "new");
        let result = self
            .download(name, &new, &wanted)
            .and_then(|()| replace(path, &new).map_err(|e| format!("{}: {e}", path.display())));
        if result.is_err() {
            let _ = fs::remove_file(&new);
        }
        result.map(|()| Outcome::Updated)
    }

    /// The length, if the server says it, and the contents.
    fn get(&self, name: &str) -> Result<(Option<u64>, impl Read), String> {
        let url = format!("{}/{name}", self.url);
        let response = self.agent.get(&url).call();
        let body = response.map_err(|e| format!("{url}: {e}"))?.into_body();
        Ok((body.content_length(), body.into_reader()))
    }

    fn download(&self, name: &str, to: &Path, wanted: &str) -> Result<(), String> {
        let (length, mut from) = self.get(name)?;
        let failed = |e: std::io::Error| format!("{}: {e}", to.display());
        let mut file = File::create(to).map_err(failed)?;
        let mut hash = Sha256::new();
        let mut progress = Progress::new(name, length);
        let mut part = vec![0; 1 << 16];
        loop {
            let read = from.read(&mut part).map_err(|e| format!("{name}: {e}"))?;
            if read == 0 {
                break;
            }
            hash.update(&part[..read]);
            file.write_all(&part[..read]).map_err(failed)?;
            progress.add(read);
        }
        progress.end();
        file.sync_all().map_err(failed)?;
        if hex(&hash.finalize()) != wanted {
            return Err(format!("{name} did not arrive as it was published"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(to, fs::Permissions::from_mode(0o755)).map_err(failed)?;
        }
        Ok(())
    }
}

/// Windows lets nobody overwrite or delete a program that is running, but it
/// can be renamed.
fn replace(path: &Path, new: &Path) -> std::io::Result<()> {
    let old = with_ending(path, "old");
    let had_one = path.exists();
    if had_one {
        fs::rename(path, &old)?;
    }
    if let Err(e) = fs::rename(new, path) {
        if had_one {
            fs::rename(&old, path)?;
        }
        return Err(e);
    }
    let _ = fs::remove_file(&old);
    Ok(())
}

/// `game.exe` becomes `game.exe.new`.
fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(ending);
    name.into()
}

/// Finds a file in the output of `sha256sum`, which marks some with a star.
fn sum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(' ')?;
        (file.trim_start_matches([' ', '*']) == name).then(|| sum.to_ascii_lowercase())
    })
}

fn checksum(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut part = vec![0; 1 << 16];
    loop {
        match file.read(&mut part).ok()? {
            0 => return Some(hex(&hash.finalize())),
            read => hash.update(&part[..read]),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Shows how far a download is, on one line of the console.
struct Progress<'a> {
    name: &'a str,
    length: Option<u64>,
    done: u64,
    percent: Option<u64>,
}

impl<'a> Progress<'a> {
    fn new(name: &'a str, length: Option<u64>) -> Self {
        println!("Downloading {name}.");
        Self {
            name,
            length: length.filter(|&l| l > 0 && std::io::stdout().is_terminal()),
            done: 0,
            percent: None,
        }
    }

    fn add(&mut self, bytes: usize) {
        self.done += bytes as u64;
        let percent = self.length.map(|length| self.done * 100 / length);
        if let Some(now) = percent.filter(|_| percent != self.percent) {
            print!("\r{}: {now}%", self.name);
            let _ = std::io::stdout().flush();
            self.percent = percent;
        }
    }

    fn end(&self) {
        if self.percent.is_some() {
            println!();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    /// Serves these files until the test ends.
    fn serve(files: &[(&str, &[u8])]) -> Release {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let files: HashMap<String, Vec<u8>> = files
            .iter()
            .map(|(name, data)| (format!("/{name}"), data.to_vec()))
            .collect();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| !l.unwrap().is_empty()) {}
                let file = files.get(request.split(' ').nth(1).unwrap());
                let status = if file.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let data = file.map_or(&[][..], |f| f);
                let length = data.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(data);
            }
        });
        Release {
            pause: Duration::ZERO,
            ..Release::new(url)
        }
    }

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("toki-updater-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        folder
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn downloads_once_and_leaves_other_files_alone() {
        let sums = format!("{} *game\n", hex(&Sha256::digest(b"new game")));
        let release = serve(&[("game", b"new game"), (SUMS, sums.as_bytes())]);
        let folder = folder("once");
        let game = folder.join("toki-desktop");
        fs::write(folder.join("settings.txt"), "mine").unwrap();
        fs::write(folder.join("toki-desktop.old"), "from last time").unwrap();
        fs::write(&game, "old game").unwrap();

        assert_eq!(release.update("game", &game), Ok(Outcome::Updated));
        assert_eq!(fs::read(&game).unwrap(), b"new game");
        assert_eq!(release.update("game", &game), Ok(Outcome::Current));
        assert_eq!(names(&folder), ["settings.txt", "toki-desktop"]);
        assert_eq!(fs::read(folder.join("settings.txt")).unwrap(), b"mine");

        // Also where there was no game yet.
        fs::remove_file(&game).unwrap();
        assert_eq!(release.update("game", &game), Ok(Outcome::Updated));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_failed_download_keeps_the_game() {
        let sums = format!("{}  game\n", hex(&Sha256::digest(b"new game")));
        let release = serve(&[("game", b"new ga"), (SUMS, sums.as_bytes())]);
        let folder = folder("failed");
        let game = folder.join("toki-desktop");
        fs::write(&game, "old game").unwrap();

        let broken = release.update("game", &game).unwrap_err();
        assert!(broken.contains("did not arrive"), "{broken}");
        let missing = release.update("other", &game).unwrap_err();
        assert!(missing.contains("has no other"), "{missing}");
        assert!(serve(&[]).update("game", &game).is_err());
        assert_eq!(fs::read(&game).unwrap(), b"old game");
        assert_eq!(names(&folder), ["toki-desktop"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
