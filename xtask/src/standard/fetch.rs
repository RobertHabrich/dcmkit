//! `cargo xtask standard fetch <edition>`: vendor the parts of one edition of the standard.
//!
//! Every part is downloaded into a staging directory under `target/`, checked (a well-formed
//! DocBook document whose subtitle names the part and the edition), and listed in a new
//! `SHA256SUMS` and in the table of `standard/README.md`. Only then does the staging directory
//! take the place of the vendored edition, so that a failure leaves `standard/` as it was.
//!
//! A part comes from the edition's own folder, `/medical/dicom/<edition>/`. NEMA serves the newest
//! edition only under `/medical/dicom/current/`, and its numbered folder answers 404 until a newer
//! edition is out: in that case alone the part is fetched from `/current/`, where the subtitle
//! tells whether it is the edition asked for.
//!
//! Transport is the system `curl`, as for the corpus (`corpus/harness/src/fetch.rs`), which keeps
//! an HTTP and TLS stack out of the build.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use roxmltree::Document;
use sha2::{Digest as _, Sha256};

use super::{check_subtitle, is_edition, part_file};

/// The parts that are vendored: those `codegen` reads and those the code cites.
const PARTS: [u8; 10] = [3, 4, 5, 6, 7, 8, 10, 15, 16, 18];

const BASE_URL: &str = "https://dicom.nema.org/medical/dicom";

/// What a request for a URL came to, when the server answered it with the file or with "not
/// there". Anything else is an error.
enum Download {
    Saved,
    NotFound,
}

/// How files are downloaded.
trait Transport {
    /// Saves the file at `url` to `to`.
    fn get(&self, url: &str, to: &Path) -> Result<Download, String>;
}

/// `std::fs::rename`, or what a test fails in its place.
type Rename<'a> = dyn Fn(&Path, &Path) -> io::Result<()> + 'a;

pub(super) fn run(root: &Path, edition: &str) -> ExitCode {
    let today = date(SystemTime::now());
    match fetch(root, edition, &Curl, &today, &|from, to| {
        fs::rename(from, to)
    }) {
        Ok(()) => {
            println!(
                "standard/{edition}/ and standard/README.md are written; now run \
                 `cargo xtask codegen` and review the diff"
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("standard fetch: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Why nothing was vendored.
#[derive(Debug)]
struct Failure {
    message: String,
    /// Whether the staging directory holds files of `standard/` that could not be moved back.
    keep_staging: bool,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure {
            message,
            keep_staging: false,
        }
    }
}

fn fetch(
    root: &Path,
    edition: &str,
    transport: &dyn Transport,
    today: &str,
    rename: &Rename<'_>,
) -> Result<(), String> {
    if !is_edition(edition) {
        return Err(format!(
            "{edition:?} is not an edition: four digits and a lowercase letter, such as 2026c"
        ));
    }
    let staging = root
        .join("target")
        .join(format!("standard-fetch-{}", std::process::id()));
    remove_dir(&staging)?;
    let result = stage_and_swap(root, &staging, edition, transport, today, rename);
    if !result.as_ref().is_err_and(|failure| failure.keep_staging)
        && let Err(e) = remove_dir(&staging)
    {
        // The result stands either way.
        eprintln!("standard fetch: {e}");
    }
    result.map_err(|failure| failure.message)
}

fn stage_and_swap(
    root: &Path,
    staging: &Path,
    edition: &str,
    transport: &dyn Transport,
    today: &str,
    rename: &Rename<'_>,
) -> Result<(), Failure> {
    let standard = root.join("standard");
    let readme_path = standard.join("README.md");
    let mut readme = read_to_string(&readme_path)?;
    // Before the downloads, so that a table that cannot be rewritten costs none.
    for part in PARTS {
        row_index(&readme, part)?;
    }

    let new_dir = staging.join("new").join(edition);
    create_dir(&new_dir)?;
    create_dir(&staging.join("old"))?;
    let mut sums = String::new();
    for part in PARTS {
        let file = part_file(part);
        let staged = new_dir.join(&file);
        let url = download(transport, edition, &file, &staged)?;
        let xml = read_to_string(&staged)?;
        Document::parse(&xml).map_err(|e| format!("{url}: not well-formed XML: {e}"))?;
        check_subtitle(&xml, part, edition).map_err(|e| format!("{url}: {e}"))?;
        let _ = writeln!(sums, "{} *{file}", sha256_hex(xml.as_bytes()));
        let unchanged = fs::read(standard.join(edition).join(&file))
            .is_ok_and(|vendored| vendored == xml.as_bytes());
        readme = with_row(&readme, part, edition, unchanged, &url, today)?;
    }
    write(&new_dir.join("SHA256SUMS"), &sums)?;
    let new_readme = staging.join("new").join("README.md");
    write(&new_readme, &readme)?;

    // The vendored editions make way (there is one, unless someone added another), the new one
    // moves in, and the README, which a rename replaces in one step, comes last.
    let mut moves: Vec<(PathBuf, PathBuf)> = editions(&standard)?
        .into_iter()
        .map(|name| (standard.join(&name), staging.join("old").join(&name)))
        .collect();
    moves.push((new_dir, standard.join(edition)));
    moves.push((new_readme, readme_path));
    move_all(&moves, rename)
}

/// Downloads `file` of `edition` to `to`, and returns the URL it came from.
fn download(
    transport: &dyn Transport,
    edition: &str,
    file: &str,
    to: &Path,
) -> Result<String, String> {
    let stem = file.trim_end_matches(".xml");
    let url = |folder: &str| format!("{BASE_URL}/{folder}/source/docbook/{stem}/{file}");
    for folder in [edition, "current"] {
        let url = url(folder);
        println!("fetching {url}");
        match transport.get(&url, to) {
            Ok(Download::Saved) => return Ok(url),
            Ok(Download::NotFound) => println!("  not found (404)"),
            Err(e) => return Err(format!("{url}: {e}")),
        }
    }
    Err(format!(
        "{file} of edition {edition} is not there, neither in its folder nor in current/"
    ))
}

/// The names of the edition directories under `standard/`.
fn editions(standard: &Path) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = fs::read_dir(standard)
        .map_err(|e| format!("{}: {e}", standard.display()))?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_edition(name))
        .collect();
    names.sort();
    Ok(names)
}

/// Renames each `from` to its `to`, in order. If one fails, the ones done are renamed back.
fn move_all(moves: &[(PathBuf, PathBuf)], rename: &Rename<'_>) -> Result<(), Failure> {
    for (done, (from, to)) in moves.iter().enumerate() {
        let Err(e) = rename(from, to) else { continue };
        let mut message = format!("cannot move {} to {}: {e}", from.display(), to.display());
        let mut keep_staging = false;
        for (from, to) in moves[..done].iter().rev() {
            if let Err(e) = rename(to, from) {
                keep_staging = true;
                let _ = write!(
                    message,
                    "; and cannot move {} back to {}: {e}",
                    to.display(),
                    from.display()
                );
            }
        }
        return Err(Failure {
            message,
            keep_staging,
        });
    }
    Ok(())
}

/// The index of the line of the README's table that describes `part`: a row
/// ``| edition | `partNN.xml` (title) | source |``.
fn row_index(readme: &str, part: u8) -> Result<usize, String> {
    let file = format!("`{}`", part_file(part));
    let rows: Vec<usize> = readme
        .lines()
        .enumerate()
        .filter(|(_, line)| cells(line).is_some_and(|[_, name, _]| name.starts_with(&file)))
        .map(|(i, _)| i)
        .collect();
    match rows.as_slice() {
        [row] => Ok(*row),
        _ => Err(format!(
            "standard/README.md needs exactly one table row for {file}, and has {}",
            rows.len()
        )),
    }
}

/// The edition, file and source cells of a table row.
fn cells(line: &str) -> Option<[&str; 3]> {
    let inner = line.trim_end().strip_prefix('|')?.strip_suffix('|')?;
    let mut cells = inner.split('|').map(str::trim);
    let row = [cells.next()?, cells.next()?, cells.next()?];
    cells.next().is_none().then_some(row)
}

/// `readme` with the row of `part` naming `edition`, `url` and `today`. A row of the same edition
/// whose file has not changed stays as it is, with its date and notes.
fn with_row(
    readme: &str,
    part: u8,
    edition: &str,
    unchanged: bool,
    url: &str,
    today: &str,
) -> Result<String, String> {
    let row = row_index(readme, part)?;
    let mut out = String::with_capacity(readme.len());
    for (i, line) in readme.split_inclusive('\n').enumerate() {
        match cells(line) {
            Some([old_edition, file, _]) if i == row && !(unchanged && old_edition == edition) => {
                let ending = &line[line.trim_end_matches(['\r', '\n']).len()..];
                let _ = write!(
                    out,
                    "| {edition} | {file} | `{url}` (fetched {today}) |{ending}"
                );
            }
            _ => out.push_str(line),
        }
    }
    Ok(out)
}

/// The UTC date of `time`, as `YYYY-MM-DD`.
fn date(time: SystemTime) -> String {
    let days = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400);
    let (mut year, mut days) = (1970_u64, days);
    let leap =
        |year: u64| year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
    loop {
        let length = if leap(year) { 366 } else { 365 };
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let february = if leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    format!("{year:04}-{month:02}-{:02}", days + 1)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_to_string(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn create_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Removes `path` and what is in it, if it is there.
fn remove_dir(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// The system `curl`.
struct Curl;

impl Transport for Curl {
    fn get(&self, url: &str, to: &Path) -> Result<Download, String> {
        // `-q`, which has to come first, keeps a `.curlrc` from adding options such as
        // `--location`: without it no redirect is followed, and one is an error like any other
        // status.
        let output = Command::new("curl")
            .args(["-q", "--silent", "--show-error", "--proto", "=https"])
            .args(["--retry", "3", "--retry-delay", "2", "--max-time", "1800"])
            .args(["--write-out", "%{http_code}", "--output"])
            .arg(to)
            .arg(url)
            .output()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        if output.status.success() {
            outcome(String::from_utf8_lossy(&output.stdout).trim())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    }
}

/// What the HTTP status of a completed transfer means.
fn outcome(status: &str) -> Result<Download, String> {
    match status {
        "200" => Ok(Download::Saved),
        "404" => Ok(Download::NotFound),
        _ => Err(format!("HTTP status {status}")),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, UNIX_EPOCH};

    use super::super::{check_subtitles, part_file, part_number};
    use super::{Download, PARTS, Transport, cells, date, fetch, outcome, row_index, sha256_hex};

    const TODAY: &str = "2030-01-02";

    /// A server: the body of each URL it has, the URLs that fail, and those asked for. Every
    /// other URL is a 404.
    #[derive(Default)]
    struct Server {
        files: BTreeMap<String, String>,
        broken: Vec<String>,
        asked: RefCell<Vec<String>>,
    }

    impl Server {
        /// Serves every part of `edition` from `folder`.
        fn serving(folder: &str, edition: &str) -> Server {
            let mut server = Server::default();
            for part in PARTS {
                server
                    .files
                    .insert(url(folder, part), document(part, edition));
            }
            server
        }
    }

    impl Transport for Server {
        fn get(&self, url: &str, to: &Path) -> Result<Download, String> {
            self.asked.borrow_mut().push(url.to_owned());
            if self.broken.iter().any(|broken| broken == url) {
                return Err("connection reset".to_owned());
            }
            match self.files.get(url) {
                Some(body) => {
                    fs::write(to, body).map_err(|e| e.to_string())?;
                    Ok(Download::Saved)
                }
                None => Ok(Download::NotFound),
            }
        }
    }

    fn url(folder: &str, part: u8) -> String {
        format!(
            "https://dicom.nema.org/medical/dicom/{folder}/source/docbook/part{part:02}/part{part:02}.xml"
        )
    }

    fn document(part: u8, edition: &str) -> String {
        format!("<book>\n<subtitle>DICOM PS3.{part} {edition} - Title</subtitle>\n</book>\n")
    }

    fn row(edition: &str, part: u8) -> String {
        format!(
            "| {edition} | `part{part:02}.xml` (PS3.{part}) | `old-url` (fetched 2000-01-01 by hand) |"
        )
    }

    /// A repository with edition `edition` vendored, removed when dropped.
    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str, edition: &str) -> Repo {
            let root =
                std::env::temp_dir().join(format!("xtask-fetch-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let dir = root.join("standard").join(edition);
            fs::create_dir_all(&dir).expect("a temporary directory");
            let mut readme = "# Vendored\r\n\r\n| Edition | File | Source |\r\n".to_owned();
            for part in PARTS {
                readme += &format!("{}\r\n", row(edition, part));
                fs::write(dir.join(part_file(part)), document(part, edition)).expect("a part");
            }
            readme += "\r\nAfter the table.\r\n";
            fs::write(root.join("standard").join("README.md"), readme).expect("a README");
            fs::write(dir.join("SHA256SUMS"), "old sums\n").expect("sums");
            Repo(root)
        }

        fn fetch(&self, edition: &str, server: &Server) -> Result<(), String> {
            fetch(&self.0, edition, server, TODAY, &|from, to| {
                fs::rename(from, to)
            })
        }

        fn readme(&self) -> String {
            fs::read_to_string(self.0.join("standard").join("README.md")).expect("a README")
        }

        /// Every file under `standard/`, with its contents.
        fn standard(&self) -> BTreeMap<PathBuf, String> {
            let mut files = BTreeMap::new();
            let mut dirs = vec![self.0.join("standard")];
            while let Some(dir) = dirs.pop() {
                for entry in fs::read_dir(dir).expect("a directory") {
                    let path = entry.expect("an entry").path();
                    if path.is_dir() {
                        dirs.push(path);
                    } else {
                        let text = fs::read_to_string(&path).expect("a file");
                        files.insert(path, text);
                    }
                }
            }
            files
        }

        fn staging_is_gone(&self) -> bool {
            fs::read_dir(self.0.join("target")).map_or(true, |mut entries| entries.next().is_none())
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn replaces_the_vendored_edition_from_the_numbered_folder() {
        let repo = Repo::new("replace", "2026b");
        let server = Server::serving("2026c", "2026c");
        repo.fetch("2026c", &server).expect("fetched");

        let standard = repo.0.join("standard");
        assert!(!standard.join("2026b").exists());
        assert_eq!(check_subtitles(&standard.join("2026c"), "2026c"), Ok(()));
        let sums = fs::read_to_string(standard.join("2026c").join("SHA256SUMS")).expect("sums");
        let expected: String = PARTS
            .iter()
            .map(|&part| {
                let hash = sha256_hex(document(part, "2026c").as_bytes());
                format!("{hash} *part{part:02}.xml\n")
            })
            .collect();
        assert_eq!(sums, expected);
        let readme = repo.readme();
        for part in PARTS {
            let row = format!(
                "| 2026c | `part{part:02}.xml` (PS3.{part}) | `{}` (fetched {TODAY}) |\r\n",
                url("2026c", part)
            );
            assert!(readme.contains(&row), "{readme}");
        }
        assert!(
            readme.starts_with("# Vendored\r\n") && readme.ends_with("\r\nAfter the table.\r\n")
        );
        assert!(server.asked.borrow().iter().all(|u| !u.contains("current")));
        assert!(repo.staging_is_gone());
    }

    #[test]
    fn fetching_the_vendored_edition_again_keeps_its_rows() {
        let repo = Repo::new("again", "2026c");
        let readme = repo.readme();
        repo.fetch("2026c", &Server::serving("2026c", "2026c"))
            .expect("fetched");
        assert_eq!(repo.readme(), readme);
    }

    #[test]
    fn a_changed_file_gets_a_new_row() {
        let repo = Repo::new("changed", "2026c");
        let mut server = Server::serving("2026c", "2026c");
        let body = server.files.get_mut(&url("2026c", 5)).expect("part 5");
        *body = body.replace("Title", "Another title");
        repo.fetch("2026c", &server).expect("fetched");
        let readme = repo.readme();
        assert!(readme.contains(&format!("`{}` (fetched {TODAY})", url("2026c", 5))));
        assert!(readme.contains(&row("2026c", 6)));
        assert!(!readme.contains(&row("2026c", 5)));
    }

    #[test]
    fn falls_back_to_current_when_the_numbered_folder_is_not_there() {
        let repo = Repo::new("current", "2026c");
        let server = Server::serving("current", "2026e");
        repo.fetch("2026e", &server).expect("fetched");
        let readme = repo.readme();
        assert!(readme.contains(&format!("`{}` (fetched {TODAY})", url("current", 3))));
        assert_eq!(
            server.asked.borrow()[..2],
            [url("2026e", 3), url("current", 3)]
        );
    }

    /// What `current/` serves is another edition; or a page that is not the standard; or one part
    /// is cut short; or a part is nowhere.
    #[test]
    fn a_file_that_is_not_the_requested_part_changes_nothing() {
        let mut other_edition = Server::serving("2026e", "2026e");
        other_edition.files.remove(&url("2026e", 18));
        other_edition
            .files
            .insert(url("current", 18), document(18, "2027a"));
        let mut other_part = Server::serving("2026e", "2026e");
        other_part
            .files
            .insert(url("2026e", 18), document(16, "2026e"));
        let mut truncated = Server::serving("2026e", "2026e");
        let body = truncated.files.get_mut(&url("2026e", 18)).expect("part 18");
        body.truncate(body.len() - 8);
        let mut nowhere = Server::serving("2026e", "2026e");
        nowhere.files.remove(&url("2026e", 18));

        for (name, server, says) in [
            ("edition", &other_edition, "2027a"),
            ("part", &other_part, "PS3.16"),
            ("truncated", &truncated, "not well-formed"),
            ("nowhere", &nowhere, "not there"),
        ] {
            let repo = Repo::new(&format!("wrong-{name}"), "2026c");
            let before = repo.standard();
            let error = repo.fetch("2026e", server).expect_err(name);
            assert!(error.contains(says), "{name}: {error}");
            assert_eq!(repo.standard(), before, "{name}");
            assert!(repo.staging_is_gone(), "{name}");
        }
    }

    #[test]
    fn a_failed_download_changes_nothing_and_does_not_fall_back() {
        let repo = Repo::new("network", "2026c");
        let mut server = Server::serving("2026e", "2026e");
        server.broken.push(url("2026e", 6));
        let before = repo.standard();
        let error = repo.fetch("2026e", &server).expect_err("a network failure");
        assert!(error.contains("connection reset"), "{error}");
        assert_eq!(repo.standard(), before);
        assert_eq!(server.asked.borrow().last(), Some(&url("2026e", 6)));
        assert!(repo.staging_is_gone());
    }

    #[test]
    fn refuses_what_is_not_an_edition_without_asking_the_server() {
        let repo = Repo::new("argument", "2026c");
        let server = Server::default();
        for bad in ["current", "2026c/../..", "2026"] {
            assert!(repo.fetch(bad, &server).is_err(), "{bad}");
        }
        assert!(server.asked.borrow().is_empty());
    }

    /// Whichever move of the swap fails, the old edition and README are back.
    #[test]
    fn a_failed_swap_restores_the_old_edition() {
        // The old edition out, the new one in, the README.
        for failing in 0..3 {
            let repo = Repo::new(&format!("swap-{failing}"), "2026b");
            let before = repo.standard();
            let moves = Cell::new(0);
            let server = Server::serving("2026c", "2026c");
            let error = fetch(&repo.0, "2026c", &server, TODAY, &|from, to| {
                let n = moves.replace(moves.get() + 1);
                if n == failing {
                    Err(io::Error::other("in use"))
                } else {
                    fs::rename(from, to)
                }
            })
            .expect_err("a failed move");
            assert!(error.contains("in use"), "{error}");
            assert_eq!(repo.standard(), before, "move {failing}");
            assert!(repo.staging_is_gone());
        }
    }

    #[test]
    fn keeps_the_staging_directory_when_the_old_edition_cannot_be_moved_back() {
        let repo = Repo::new("stuck", "2026b");
        let moves = Cell::new(0);
        let server = Server::serving("2026c", "2026c");
        let error = fetch(&repo.0, "2026c", &server, TODAY, &|from, to| {
            // The old edition moves out; nothing moves after that.
            if moves.replace(moves.get() + 1) == 0 {
                fs::rename(from, to)
            } else {
                Err(io::Error::other("in use"))
            }
        })
        .expect_err("a failed move");
        assert!(error.contains("back to"), "{error}");
        let staging = repo
            .0
            .join("target")
            .join(format!("standard-fetch-{}", std::process::id()));
        assert!(
            staging
                .join("old")
                .join("2026b")
                .join("part06.xml")
                .is_file()
        );
    }

    /// The parts fetched are those vendored, and the README has a row for each.
    #[test]
    fn the_parts_are_those_of_the_vendored_edition() {
        let standard = crate::repo_root().join("standard");
        let editions = super::editions(&standard).expect("standard/");
        let [edition] = editions.as_slice() else {
            panic!("one vendored edition, not {editions:?}");
        };
        let sums = fs::read_to_string(standard.join(edition).join("SHA256SUMS")).expect("sums");
        let listed: Vec<u8> = sums
            .lines()
            .map(|line| {
                let (_, name) = line.split_once(" *").expect("`<hex> *<file>`");
                part_number(name).expect("a part")
            })
            .collect();
        assert_eq!(listed, PARTS);
        let readme = fs::read_to_string(standard.join("README.md")).expect("README");
        for part in PARTS {
            let row = row_index(&readme, part).expect("a row");
            let line = readme.lines().nth(row).expect("the row");
            assert_eq!(cells(line).expect("cells")[0], edition);
        }
    }

    #[test]
    fn needs_one_row_per_part() {
        assert_eq!(row_index(&row("2026c", 3), 3), Ok(0));
        assert!(row_index("", 3).is_err());
        assert!(row_index(&format!("{0}\n{0}", row("2026c", 3)), 3).is_err());
    }

    #[test]
    fn only_200_and_404_are_answers() {
        assert!(matches!(outcome("200"), Ok(Download::Saved)));
        assert!(matches!(outcome("404"), Ok(Download::NotFound)));
        for status in ["000", "206", "301", "302", "403", "500", "503"] {
            assert!(outcome(status).is_err(), "{status}");
        }
    }

    #[test]
    fn formats_utc_dates() {
        let at = |seconds| date(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "1970-01-01");
        assert_eq!(at(951_782_399), "2000-02-28");
        assert_eq!(at(951_782_400), "2000-02-29");
        assert_eq!(at(1_798_761_599), "2026-12-31");
        assert_eq!(at(1_798_761_600), "2027-01-01");
        assert_eq!(at(4_107_542_400), "2100-03-01");
    }
}
