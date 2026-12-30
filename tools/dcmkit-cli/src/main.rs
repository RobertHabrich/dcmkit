//! `dcmkit` — the command-line tools of the library, one subcommand each.
//!
//! Usage: `dcmkit <command> [<args>]`, where the command is `dump` (print the elements of a
//! DICOM file, see [`dump`]), `conv` (convert a DICOM file to another uncompressed transfer
//! syntax, or write one from the DICOM JSON Model, see [`conv`]), `render` (write a frame of an
//! image as a PNG picture, see [`render`]), `encapsulate` (make a DICOM file of a JPEG file, see
//! [`encapsulate`]), `validate` (validate DICOM
//! files against the IOD of their SOP Class, see [`validate`]), `echo` (verify that a peer
//! answers a C-ECHO, see [`echo`]), `listen` (answer C-ECHO requests as a Verification SCP,
//! see [`listen`]), `probe` (tell what a peer accepts, see [`probe`]), `store` (send files to a
//! peer by C-STORE, see [`store`]), `find` (query a peer by C-FIND, see [`find`]), `move` (have
//! a peer send what a query selects to an AE title by C-MOVE, see [`move_to`]) or `get`
//! (retrieve what a query selects from a peer by C-GET, see [`get`]). `dcmkit help <command>` is
//! `dcmkit <command> --help`.
//!
//! `dcmkit --version` prints `dcmkit` and the version, which is also that of the library.
//!
//! Exit status: that of the command; 0 for `--help`, `help` and `--version`; 2 for a usage error, such as no
//! command or an unknown one.

use std::ffi::OsString;
use std::process::ExitCode;

mod args;
mod conv;
mod dump;
mod echo;
mod encapsulate;
mod find;
mod get;
mod json;
mod listen;
mod listen_naming;
mod move_to;
mod network;
mod out;
mod probe;
mod query_retrieve;
mod render;
mod store;
mod validate;

/// What `--version` prints.
const VERSION: &str = concat!("dcmkit ", env!("CARGO_PKG_VERSION"), "\n");

const USAGE: &str = "usage: dcmkit <command> [<args>]

Commands:
  dump          print the elements of a DICOM file
  conv          convert a DICOM file to another uncompressed transfer syntax, or write
                one from the DICOM JSON Model
  render        write a frame of a DICOM image as a PNG picture
  encapsulate   make a DICOM file of a JPEG file, its codestream as it is
  validate      validate DICOM files against the IOD of their SOP Class
  echo          verify that a DICOM application entity answers: an association and a
                C-ECHO
  listen        answer C-ECHO requests as a Verification SCP, until stopped
  probe         tell what a DICOM application entity accepts: presentation contexts,
                negotiation items, and a C-ECHO
  store         send DICOM files and directories to a DICOM application entity by
                C-STORE
  find          query a DICOM application entity by C-FIND
  move          have a DICOM application entity send what a query selects to an AE
                title by C-MOVE
  get           retrieve what a query selects from a DICOM application entity by
                C-GET, into a directory
  help [<command>]
                print this help, or that of a command
  --version     print the version

Run `dcmkit <command> --help` for the options of a command.";

/// The function that runs a subcommand on the arguments after its name.
type Command = fn(Vec<OsString>) -> ExitCode;

/// The subcommand named `name`, if there is one.
fn command(name: &str) -> Option<Command> {
    match name {
        "dump" => Some(dump::main),
        "conv" => Some(conv::main),
        "render" => Some(render::main),
        "encapsulate" => Some(encapsulate::main),
        "validate" => Some(validate::main),
        "echo" => Some(echo::main),
        "listen" => Some(listen::main),
        "probe" => Some(probe::main),
        "store" => Some(store::main),
        "find" => Some(find::main),
        "move" => Some(move_to::main),
        "get" => Some(get::main),
        _ => None,
    }
}

/// A usage error: `message` and the usage on stderr, exit status 2.
fn usage_error(message: &str) -> ExitCode {
    eprintln!("dcmkit: {message}\n{USAGE}");
    ExitCode::from(2)
}

/// Runs what `args`, the arguments after the program name, ask for.
fn run(mut args: Vec<OsString>) -> ExitCode {
    if args.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let rest = args.split_off(1);
    let name = args.swap_remove(0);
    let Some(name) = name.to_str() else {
        return usage_error(&format!("unknown command {}", name.to_string_lossy()));
    };
    let answer = match name {
        "-h" | "--help" => Some(format!("{USAGE}\n")),
        "help" if rest.is_empty() => Some(format!("{USAGE}\n")),
        "-V" | "--version" => Some(VERSION.to_owned()),
        _ => None,
    };
    if let Some(answer) = answer {
        let mut stdout = out::Stdout::new("dcmkit");
        stdout.write(&answer);
        return if stdout.failed() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    match name {
        "help" => {
            let [topic] = rest.as_slice() else {
                return usage_error("help takes one command");
            };
            let topic = topic.to_string_lossy();
            match command(&topic) {
                Some(command) => command(vec![OsString::from("--help")]),
                None => usage_error(&format!("unknown command {topic}")),
            }
        }
        option if option.starts_with('-') => usage_error(&format!("unknown option {option}")),
        name => match command(name) {
            Some(command) => command(rest),
            None => usage_error(&format!("unknown command {name}")),
        },
    }
}

fn main() -> ExitCode {
    run(std::env::args_os().skip(1).collect())
}
