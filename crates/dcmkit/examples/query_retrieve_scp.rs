//! A Query/Retrieve SCP that serves the DICOM files of a directory by C-FIND, C-MOVE and C-GET
//! (PS3.4 Annex C), on the query model's in-memory matcher.
//!
//! Each Part-10 file of the directory (not of its subdirectories) is read once, up to its Pixel
//! Data, as a record for the matcher of `dcmkit::query`: [`Records`] answers C-FIND with it, and
//! the retrieve handler, [`Archive`], selects the files whose record matches the query of a C-MOVE
//! or a C-GET. A file goes out as it is stored, its data set the bytes of the file after its File
//! Meta Information; C-GET converts one stored in Explicit or Implicit VR Little Endian into the
//! other where the peer accepted only that one, unless `--as-stored` is given.
//!
//! Usage:
//!
//! ```text
//! cargo run -p dcmkit --features tokio --example query_retrieve_scp -- \
//!     [--listen ADDR:PORT] [--destination AE=HOST:PORT]... [--as-stored] <dir>
//! ```
//!
//! - `--listen`: where it listens, `127.0.0.1:11112` by default; port 0 lets the operating system
//!   choose one.
//! - `--destination`: a Move Destination, the AE title of a Storage SCP and its address
//!   (repeatable). A C-MOVE to another AE title is refused with A801H.
//! - `--as-stored`: C-GET sends each file as stored or not at all ([`Conversion::AsStored`]).
//!
//! It prints `listening on <address>` once it listens, and serves until it is stopped. It is an
//! example, not a tool: `dcmkit listen` is the Storage SCP of the `dcmkit` command.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use dcmkit::dictionary::tags;
use dcmkit::net::server::{Server, ServerOptions};
use dcmkit::object::Dataset;
use dcmkit::parser::{Implementation, ReadOptions, read_file_from};
use dcmkit::services::query_retrieve::{
    AeRegistry, Conversion, Find, Get, Move, Records, RetrieveFailure, RetrieveHandler,
    RetrieveRequest,
};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::Instance;

/// The files served: each one's record, its attributes for the matcher, and the instance it sends.
#[derive(Clone)]
struct Archive(Arc<[(Dataset<'static>, Instance)]>);

impl RetrieveHandler for Archive {
    /// The files whose record matches the query of the C-MOVE or C-GET, by its Unique Keys.
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        let query = request.query();
        Ok(self
            .0
            .iter()
            .filter(|(record, _)| query.matches(record))
            .map(|(_, instance)| instance.clone())
            .collect())
    }
}

/// What the command line asks for.
struct Options {
    listen: String,
    registry: AeRegistry,
    conversion: Conversion,
    dir: PathBuf,
}

const USAGE: &str = "usage: query_retrieve_scp [--listen ADDR:PORT] [--destination AE=HOST:PORT]... \
                     [--as-stored] <dir>";

fn options() -> Result<Options, String> {
    let mut options = Options {
        listen: "127.0.0.1:11112".to_owned(),
        registry: AeRegistry::new(),
        conversion: Conversion::default(),
        dir: PathBuf::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => options.listen = args.next().ok_or("--listen needs an address")?,
            "--destination" => {
                let value = args.next().ok_or("--destination needs AE=HOST:PORT")?;
                let (ae_title, address) = value
                    .split_once('=')
                    .ok_or_else(|| format!("{value}: not AE=HOST:PORT"))?;
                let ae_title = ae_title.parse().map_err(|e| format!("{ae_title}: {e}"))?;
                options.registry = options.registry.with(ae_title, address);
            }
            "--as-stored" => options.conversion = Conversion::AsStored,
            _ if arg.starts_with('-') || !options.dir.as_os_str().is_empty() => {
                return Err(format!("unexpected argument {arg}"));
            }
            _ => options.dir = PathBuf::from(arg),
        }
    }
    if options.dir.as_os_str().is_empty() {
        return Err("no directory".to_owned());
    }
    Ok(options)
}

/// The files of `dir` that read as Part-10 files, in the order of their names, each as a record
/// and an instance; a message for each other file.
async fn archive(dir: &Path) -> std::io::Result<Archive> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_file())
        .collect();
    paths.sort();
    let mut files = Vec::new();
    for path in paths {
        // The UIDs of the File Meta Information, and where the stored data set starts.
        let instance = match Instance::open(&path).await {
            Ok(instance) => instance,
            Err(e) => {
                eprintln!("{}: skipped: {e}", path.display());
                continue;
            }
        };
        // The record: the data set up to its Pixel Data, which no query matches on.
        let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
        let read = File::open(&path)
            .map_err(|e| e.to_string())
            .and_then(|file| {
                read_file_from(&mut BufReader::new(file), options).map_err(|e| e.to_string())
            });
        match read {
            Ok(file) => files.push((file.dataset, instance)),
            Err(e) => eprintln!("{}: skipped: {e}", path.display()),
        }
    }
    Ok(Archive(files.into()))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let options = match options() {
        Ok(options) => options,
        Err(e) => {
            eprintln!("query_retrieve_scp: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let archive = match archive(&options.dir).await {
        Ok(archive) => archive,
        Err(e) => {
            eprintln!("query_retrieve_scp: {}: {e}", options.dir.display());
            return ExitCode::FAILURE;
        }
    };
    let records = Records::new(archive.0.iter().map(|(record, _)| record.clone()));
    let scp = Scp::new(Implementation::LIBRARY)
        .with_service(Find::new(records))
        .with_service(Move::new(archive.clone(), options.registry))
        .with_service(Get::new(archive).with_conversion(options.conversion));

    let server = match Server::bind(&options.listen, ServerOptions::new()).await {
        Ok(server) => server,
        Err(e) => {
            eprintln!(
                "query_retrieve_scp: cannot listen on {}: {e}",
                options.listen
            );
            return ExitCode::FAILURE;
        }
    };
    match server.local_addr() {
        Ok(address) => println!("listening on {address}"),
        Err(e) => eprintln!("query_retrieve_scp: {e}"),
    }
    server.serve(scp, std::future::pending()).await;
    ExitCode::SUCCESS
}
