//! The local gate (`cargo xtask check`): the checks of `.github/workflows/ci.yml` in one command,
//! run before a push (#109). The workflow runs the same steps, split into jobs and steps for
//! readable logs: a step added to one is added to the other.
//!
//! The gate stops at the first failing step. A step whose tool or data this machine lacks is
//! skipped, and the summary names it with what it needs:
//! - the coverage floor needs `cargo-llvm-cov`; without it the tests run uninstrumented;
//! - the conformance corpus needs its cache (`cargo xtask corpus fetch`), and its comparison with
//!   DCMTK, text as stored and decoded (`dcmdump +U8`), needs `DCMTK_DCMDUMP` set to the
//!   `dcmdump` of DCMTK 3.7.0, the build CI pins, and for its Linux build `DCMDICTPATH` and
//!   `DCMICONVPATH`, where its dictionary and character set tables are (`corpus/README.md`); the
//!   same run compares the DICOM JSON Model with that DCMTK's `dcm2json`, from `DCMTK_DCM2JSON`,
//!   else beside `DCMTK_DCMDUMP`, else the PATH, and is skipped where none is found;
//! - having DCMTK and pydicom read the files the corpus run writes (`--interop`) needs, besides
//!   that `dcmdump`, DCMTK's `dcmftest` beside it (or `DCMTK_DCMFTEST`), and a Python that imports
//!   pydicom: `PYTHON`, else `python3` or `python`. CI runs it on every run; this gate whenever
//!   the tools are there;
//! - the reference decoders that the corpus run asks of `--interop` for the images of the codecs
//!   (#687, #894) need, besides that, DCMTK's `dcmdrle`, `dcmdjpeg` and `dcmdjpls` beside `dcmdump`
//!   (and the decoders later codecs add), and the same Python importing `gdcm`, the `python-gdcm`
//!   wheel of `corpus/interop-requirements.txt`. Each stage of the run asks for its own set
//!   (`corpus/harness`, `Peers::find` of `pixel_parity`, `encoded`, `transcode_peers` and
//!   `refragment`): the comparison of decoded frames for all four, of the frames the library
//!   encodes for `dcmdjpeg`, `dcmdjpls` and GDCM, of transcoded images for all four and pydicom, and
//!   of frames cut into fragments for `dcmdjpeg` and `dcmdjpls` and pydicom. Without one of
//!   them the rest of `--interop` runs, and the summary names each missing program with the stages
//!   it leaves out, where CI (`CI` set) fails them;
//! - C-ECHO between `dcmkit echo` and `dcmkit listen` and other toolkits, and `dcmkit probe`
//!   against their SCPs (`cargo xtask corpus net`, which needs no corpus file for these) needs
//!   DCMTK's `echoscu`, `storescp` and `dcmrecv`
//!   (`DCMTK_ECHOSCU`, `DCMTK_STORESCP` and `DCMTK_DCMRECV`, else beside `DCMTK_DCMDUMP`, else
//!   on the PATH), or a Python that
//!   imports pynetdicom (as for pydicom, `corpus/interop-requirements.txt`); it runs with the
//!   peers found, the cases of a missing one skipped and named. Its storage services (#550) also
//!   need DCMTK's `storescu`, `findscu`, `movescu`, `getscu`, `dcmqrscp` and `dcmqridx`, the
//!   corpus cache, Docker on Linux for Orthanc, and the example `query_retrieve_scp` of
//!   `dcmkit`, which the harness builds; their cases skip, named, without them. CI runs it
//!   with every peer, in the corpus job, where a missing one fails it (`--require-peers`);
//! - comparing the validator's value-format and enumerated-value findings with dicom3tools'
//!   dciodvfy (`--dciodvfy`) needs it in `DCIODVFY` or on the PATH; CI runs it in
//!   `dciodvfy.yml`, weekly and on changes to what it compares, this gate whenever it is there;
//! - checking the workflow files needs `actionlint` on the PATH, the version that
//!   `.github/scripts/check-workflows.sh` pins, with which CI checks them in two workflows (#822);
//! - the vendored standard's checksums need `sha256sum` (Git for Windows ships one);
//! - building the user guide (`docs/book`) needs `mdbook` on the PATH, the version CI pins;
//! - building the library for the browser (`wasm32-unknown-unknown`, #708) needs that target:
//!   `rustup target add wasm32-unknown-unknown`.
//!
//! The API docs of the library are built with rustdoc's warnings denied, as `pages.yml`
//! builds them for the site, so that a broken intra-doc link fails before it merges.
//!
//! Clippy, the tests, the doc tests and the API docs run with `--all-features`, and cargo-deny
//! checks the dependencies of every feature (`deny.toml`): the code behind the optional features
//! of `dcmkit`, `tokio`, `jiff` and `jpeg-xl`, is checked as the rest is.
//!
//! What `--all-features` cannot see is checked apart, on `dcmkit` alone (ADR 0009, point 3).
//! Without any feature, as an application that asks for none has it: clippy over every target, the
//! doc tests, the API docs, and the tests of `net`, the one module that has code without `tokio`
//! that is used otherwise with it, so that no pure module comes to use the driver or tokio, and those of
//! `codecs`, of which `jpeg-xl` changes what a registry has (#698). With each
//! feature alone: clippy over the library. The other tests do not run again: a feature adds
//! modules and conversions, and changes nothing else they see.
//!
//! The packages of crates.io, `dcmkit` and `dcmkit-cli`, are put together as a publish does it, and
//! the library is built from its package, so that a file or a dependency the package lacks fails
//! here (#817). CI builds the command from its package too, against the packaged library. This gate
//! does not: Cargo 1.95 unpacks the packaged library once per version and target directory, and a
//! second run would build the command against the library of the first.
//!
//! The library is built, not run, for `wasm32-unknown-unknown` with the feature `jpeg-xl`, so that
//! every codec is checked there (ADR 0008, point 3). `getrandom` 0.4 has no source of randomness
//! on that target unless its feature `wasm_js` is on, which only a final package should do: the
//! step picks its opt-in backend `unsupported` instead, with `RUSTFLAGS`, for this build alone
//! (it is only a library, never linked or run).
//!
//! The Windows, macOS and ARM64 Linux test legs (`.github/workflows/cross.yml`), Miri and fuzzing
//! (`hardening.yml`) are not part of this gate: it runs the tests on this machine only.
//!
//! The steps ask a [`Machine`] to do their work and whether it has a tool, so that the tests check
//! the order of the steps and what is skipped without running them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::{codegen, lint, run_cargo, run_corpus, run_trace};

/// The workflow that holds the coverage floor, which this gate applies as well.
const CI_WORKFLOW: &str = ".github/workflows/ci.yml";

/// The variable of [`CI_WORKFLOW`] that holds the floor, in percent of lines.
const FLOOR_VARIABLE: &str = "COVERAGE_MIN_LINES:";

/// The flags of `actionlint`, which finds the workflow files itself. It runs shellcheck and pyflakes
/// on the `run:` scripts wherever they are installed: switched off, so that the result does not
/// depend on the machine. `.github/scripts/check-workflows.sh` passes the same ones to CI's, and
/// a test here compares them.
const ACTIONLINT_FLAGS: [&str; 2] = ["-shellcheck=", "-pyflakes="];

/// The optional features of `dcmkit`, each of which is checked alone too. ci.yml names the same
/// ones, and a test here compares them with the manifest.
const FEATURES: [&str; 3] = ["jiff", "jpeg-xl", "tokio"];

pub fn run(root: &Path) -> ExitCode {
    run_on(root, &mut Local { root })
}

/// Runs the gate on `machine`, and prints its summary.
fn run_on(root: &Path, machine: &mut impl Machine) -> ExitCode {
    let mut gate = Gate::default();
    match steps(root, machine, &mut gate) {
        Ok(()) => {
            println!("\ncheck OK: {} step(s) passed", gate.passed);
            if !gate.skipped.is_empty() {
                println!("skipped ({}):", gate.skipped.len());
                for skipped in &gate.skipped {
                    println!("  - {skipped}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(failed) => {
            eprintln!("\ncheck failed: {failed}");
            ExitCode::FAILURE
        }
    }
}

/// The steps of the gate, in the order of the CI jobs' steps, cheapest first.
fn steps(root: &Path, machine: &mut impl Machine, gate: &mut Gate) -> Result<(), String> {
    gate.step(machine, "deferred-work markers", Task::Markers)?;
    if machine.has(Need::Actionlint) {
        gate.step(machine, "workflow files", Task::Workflows)?;
    } else {
        gate.skip(
            "the workflow files: needs actionlint on the PATH, the version that \
             .github/scripts/check-workflows.sh pins (https://github.com/rhysd/actionlint)",
        );
    }
    gate.step(machine, "format", cargo(&["fmt", "--all", "--check"]))?;
    gate.step(
        machine,
        "clippy",
        cargo(&[
            "clippy",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ]),
    )?;
    gate.step(machine, "clippy, dcmkit without features", clippy_bare())?;
    for feature in FEATURES {
        let name = format!("clippy, dcmkit with {feature} alone");
        gate.step(machine, &name, clippy_with(feature))?;
    }
    gate.step(
        machine,
        "licenses and advisories",
        cargo(&["deny", "check"]),
    )?;
    gate.step(machine, "traceability", Task::Trace)?;
    if machine.has(Need::Sha256sum) {
        for edition in standard_editions(root) {
            let name = edition.file_name().unwrap_or_default().to_string_lossy();
            let name = format!("vendored standard {name}");
            gate.step(machine, &name, Task::Checksums(edition))?;
        }
    } else {
        gate.skip("the vendored standard's checksums: needs sha256sum on the PATH");
    }
    gate.step(machine, "generated tables", Task::Codegen)?;
    gate.step(machine, "standard tags", Task::Tags)?;
    gate.step(machine, "standard UIDs", Task::Uids)?;
    gate.step(machine, "crate layering", Task::Layers)?;
    gate.step(machine, "citations of the standard", Task::Citations)?;
    gate.step(machine, "packages", packages())?;
    gate.step(machine, PACKAGED_LIBRARY, packaged_library())?;
    if machine.has(Need::WasmTarget) {
        gate.step(machine, WASM_BUILD, Task::Wasm)?;
    } else {
        gate.skip(
            "the library built for wasm32-unknown-unknown: needs that target \
             (`rustup target add wasm32-unknown-unknown`)",
        );
    }
    // Before the API docs, which then leave `target/doc` with every feature.
    gate.step(
        machine,
        "API docs, dcmkit without features",
        docs(&["-p", "dcmkit"]),
    )?;
    gate.step(machine, "API docs", api_docs_task())?;
    if machine.has(Need::Mdbook) {
        gate.step(machine, "user guide", Task::Book)?;
    } else {
        gate.skip("building the user guide: needs mdbook on the PATH, the version ci.yml pins");
    }

    if machine.has(Need::LlvmCov) {
        let floor = coverage_floor(root)?;
        let instrumented = cargo(&["llvm-cov", "--no-report", "--workspace", "--all-features"]);
        gate.step(machine, "tests, instrumented", instrumented)?;
        gate.step(
            machine,
            "doc tests",
            cargo(&["test", "--workspace", "--all-features", "--doc"]),
        )?;
        gate.step(machine, TESTS_BARE, tests_bare())?;
        gate.step(machine, DOC_TESTS_BARE, doc_tests_bare())?;
        let report = cargo(&[
            "llvm-cov",
            "report",
            "--summary-only",
            "--fail-under-lines",
            &floor,
        ]);
        gate.step(machine, &format!("line coverage at least {floor}%"), report)?;
    } else {
        let tests = cargo(&["test", "--workspace", "--all-targets", "--all-features"]);
        gate.step(machine, "tests", tests)?;
        gate.step(
            machine,
            "doc tests",
            cargo(&["test", "--workspace", "--all-features", "--doc"]),
        )?;
        gate.step(machine, TESTS_BARE, tests_bare())?;
        gate.step(machine, DOC_TESTS_BARE, doc_tests_bare())?;
        gate.skip("the coverage floor: needs cargo-llvm-cov (`cargo install cargo-llvm-cov`)");
    }

    if machine.has(Need::CorpusCache) {
        let parity = machine.has(Need::Dcmtk);
        let interop = parity && machine.has(Need::Interop);
        let mut args = vec!["test".to_string()];
        if parity {
            args.push("--parity".into());
        }
        if interop {
            args.push("--interop".into());
        }
        let dciodvfy = machine.has(Need::Dciodvfy);
        if dciodvfy {
            args.push("--dciodvfy".into());
        }
        gate.step(machine, "conformance corpus", Task::Corpus(args))?;
        if !parity {
            gate.skip(
                "the corpus's parity with DCMTK, dcmdump text as stored and decoded (+U8) and \
                 dcm2json: needs DCMTK_DCMDUMP, the dcmdump of DCMTK 3.7.0, and its dcm2json \
                 (DCMTK_DCM2JSON, else beside DCMTK_DCMDUMP, else on the PATH; its Linux build \
                 also DCMDICTPATH and DCMICONVPATH: see corpus/README.md)",
            );
        }
        if !interop {
            gate.skip(
                "DCMTK and pydicom reading the files the corpus run writes: needs DCMTK_DCMDUMP \
                 with dcmftest beside it (or DCMTK_DCMFTEST), and a Python with pydicom \
                 (PYTHON, else python3 or python)",
            );
        }
        if interop {
            for decoder in DECODERS {
                if !machine.has(decoder.need) {
                    gate.skip(&format!(
                        "the corpus's {} against {}: needs {}",
                        decoder.stages, decoder.peer, decoder.needs
                    ));
                }
            }
        }
        if !dciodvfy {
            gate.skip(
                "the validator's findings against dicom3tools' dciodvfy: needs DCIODVFY, or \
                 dciodvfy on the PATH (corpus/README.md)",
            );
        }
    } else {
        gate.skip("the conformance corpus: needs its cache (`cargo xtask corpus fetch`)");
    }

    let net_dcmtk = machine.has(Need::NetDcmtk);
    let net_pynetdicom = machine.has(Need::NetPynetdicom);
    if net_dcmtk || net_pynetdicom {
        gate.step(machine, "network interop", Task::Corpus(vec!["net".into()]))?;
    }
    if !net_dcmtk {
        gate.skip(
            "network interop with DCMTK (`corpus net`): needs its echoscu, storescp and dcmrecv \
             (DCMTK_ECHOSCU, DCMTK_STORESCP and DCMTK_DCMRECV, else beside DCMTK_DCMDUMP, else \
             on the PATH); its storage services also need storescu, findscu, movescu, getscu, \
             dcmqrscp and dcmqridx (DCMTK_<TOOL>, found the same way), the corpus cache \
             (`cargo xtask corpus fetch`), Docker on Linux for Orthanc, and the example \
             query_retrieve_scp, which the step builds",
        );
    }
    if !net_pynetdicom {
        gate.skip(
            "network interop with pynetdicom (`corpus net`): needs a Python that imports pynetdicom \
             (PYTHON, else python3 or python; corpus/interop-requirements.txt); its C-GET cases \
             also need the corpus cache (`cargo xtask corpus fetch`) and the example \
             query_retrieve_scp, which the step builds",
        );
    }
    Ok(())
}

/// The work of one step.
#[derive(Debug, Clone, PartialEq)]
enum Task {
    /// `cargo` with these arguments.
    Cargo(Vec<String>),
    Markers,
    /// `actionlint` over the files of `.github/workflows`.
    Workflows,
    Trace,
    /// The files of one edition of `standard/` against its `SHA256SUMS`.
    Checksums(PathBuf),
    Codegen,
    Tags,
    Uids,
    /// `lint-layers`: the paths of each layer against the layering.
    Layers,
    /// `lint-citations`: the PS3.x citations against the vendored edition.
    Citations,
    /// The library with every codec built for the browser: [`WASM_ARGS`] with [`WASM_RUSTFLAGS`].
    Wasm,
    /// `cargo doc` with these arguments, without the dependencies, with rustdoc's warnings denied.
    Docs(Vec<String>),
    /// `mdbook build` of the user guide, `docs/book`.
    Book,
    /// The corpus harness with these arguments.
    Corpus(Vec<String>),
}

fn cargo(args: &[&str]) -> Task {
    Task::Cargo(args.iter().map(|arg| (*arg).to_string()).collect())
}

/// The documentation of the packages and features `args` select.
fn docs(args: &[&str]) -> Task {
    Task::Docs(args.iter().map(|arg| (*arg).to_string()).collect())
}

/// The published API docs: the library with every feature.
fn api_docs_task() -> Task {
    docs(&["--all-features", "-p", "dcmkit"])
}

/// Clippy over every target of `dcmkit` without any feature.
fn clippy_bare() -> Task {
    cargo(&[
        "clippy",
        "-p",
        "dcmkit",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ])
}

/// Clippy over the library with `feature` alone.
fn clippy_with(feature: &str) -> Task {
    cargo(&[
        "clippy",
        "-p",
        "dcmkit",
        "--features",
        feature,
        "--",
        "-D",
        "warnings",
    ])
}

/// The packages of crates.io, put together and checked as for a publish, without building or
/// uploading them. The gate runs before the commit, hence `--allow-dirty`.
fn packages() -> Task {
    cargo(&[
        "publish",
        "--workspace",
        "--dry-run",
        "--no-verify",
        "--allow-dirty",
    ])
}

/// The name of the step of [`packaged_library`].
const PACKAGED_LIBRARY: &str = "the library built from its package";

/// The library built from what its package holds, with every feature.
fn packaged_library() -> Task {
    cargo(&["package", "-p", "dcmkit", "--all-features", "--allow-dirty"])
}

/// The name of the step of [`Task::Wasm`].
const WASM_BUILD: &str = "dcmkit with every codec built for wasm32-unknown-unknown";

/// The target of the browser build, which `rustup target add` installs.
const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// The arguments of the browser build, ci.yml's the same: `dcmkit` with the one feature that adds a
/// codec, the library only, with the versions of `Cargo.lock`.
const WASM_ARGS: [&str; 8] = [
    "build",
    "-p",
    "dcmkit",
    "--features",
    "jpeg-xl",
    "--target",
    WASM_TARGET,
    "--locked",
];

/// `getrandom` 0.4 does not build for `wasm32-unknown-unknown` without a backend; its opt-in
/// backend `unsupported` builds, and fails at run time, which a build never reaches. Only the
/// step sets it: `RUSTFLAGS` with `--target` changes the target's artifacts alone.
const WASM_RUSTFLAGS: &str = "--cfg getrandom_backend=\"unsupported\"";

/// The name of the step of [`tests_bare`].
const TESTS_BARE: &str = "tests of net and codecs, dcmkit without features";

/// The unit and integration tests of the module `net`, its protocol parts, without the feature
/// `tokio`, and of `codecs` without the decoder that `jpeg-xl` brings: those whose name holds `net::`
/// or `codecs::`.
fn tests_bare() -> Task {
    cargo(&[
        "test", "-p", "dcmkit", "--lib", "--tests", "--", "net::", "codecs::",
    ])
}

/// The name of the step of [`doc_tests_bare`].
const DOC_TESTS_BARE: &str = "doc tests, dcmkit without features";

/// The doc tests of `dcmkit` without any feature: seconds, so all of them.
fn doc_tests_bare() -> Task {
    cargo(&["test", "-p", "dcmkit", "--doc"])
}

/// A tool or data that a step needs and a machine may lack.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Need {
    Actionlint,
    Sha256sum,
    Mdbook,
    /// The standard library of `wasm32-unknown-unknown`, installed with rustup.
    WasmTarget,
    LlvmCov,
    CorpusCache,
    /// DCMTK's `dcmdump`, named in `DCMTK_DCMDUMP`, and its `dcm2json`: named in
    /// `DCMTK_DCM2JSON`, beside `dcmdump`, or on the PATH.
    Dcmtk,
    /// DCMTK's `dcmftest`, named in `DCMTK_DCMFTEST` or beside `dcmdump`, and a Python that
    /// imports pydicom.
    Interop,
    /// DCMTK's `dcmdrle`, beside `dcmdump`.
    Dcmdrle,
    /// DCMTK's `dcmdjpeg`, beside `dcmdump`.
    Dcmdjpeg,
    /// DCMTK's `dcmdjpls`, beside `dcmdump`.
    Dcmdjpls,
    /// A Python that imports `gdcm`.
    Gdcm,
    /// dicom3tools' `dciodvfy`, named in `DCIODVFY` or on the PATH.
    Dciodvfy,
    /// DCMTK's `echoscu`, `storescp` and `dcmrecv`: named in `DCMTK_ECHOSCU`, `DCMTK_STORESCP`
    /// and `DCMTK_DCMRECV`, beside `dcmdump`, or on the PATH.
    NetDcmtk,
    /// A Python that imports pynetdicom.
    NetPynetdicom,
}

/// A reference decoder that the stages of the corpus run under `--interop` ask for, and what the
/// run leaves out without it. Which stage asks for which is in the `Peers::find` of its module in
/// `corpus/harness`: `pixel_parity` (decoded frames) asks for all four, `encoded` for `dcmdjpeg`,
/// `dcmdjpls` and GDCM, `transcode_peers` (transcoded images) for the decoders of the transfer
/// syntaxes it targets, `dcmdrle`, `dcmdjpeg` and `dcmdjpls`, and for GDCM, and `refragment`
/// (frames cut into fragments, without an offset table) for `dcmdjpeg` and `dcmdjpls`.
struct Decoder {
    need: Need,
    /// The stages of the corpus run that skip without it.
    stages: &'static str,
    /// Its name as a peer.
    peer: &'static str,
    /// What it takes to have it.
    needs: &'static str,
}

/// The decoders of the corpus run, in the order the summary names them.
const DECODERS: [Decoder; 4] = [
    Decoder {
        need: Need::Dcmdrle,
        stages: "decoded frames and transcoded images",
        peer: "DCMTK's dcmdrle",
        needs: "dcmdrle beside dcmdump (DCMTK_DCMDUMP), DCMTK 3.7.0",
    },
    Decoder {
        need: Need::Dcmdjpeg,
        stages: "decoded frames, encoded frames, transcoded images and frames without a table",
        peer: "DCMTK's dcmdjpeg",
        needs: "dcmdjpeg beside dcmdump (DCMTK_DCMDUMP), DCMTK 3.7.0",
    },
    Decoder {
        need: Need::Dcmdjpls,
        stages: "decoded frames, encoded frames, transcoded images and frames without a table",
        peer: "DCMTK's dcmdjpls",
        needs: "dcmdjpls beside dcmdump (DCMTK_DCMDUMP), DCMTK 3.7.0",
    },
    Decoder {
        need: Need::Gdcm,
        stages: "decoded frames, encoded frames and transcoded images",
        peer: "GDCM",
        needs: "a Python that imports gdcm (PYTHON, else python3 or python; \
                corpus/interop-requirements.txt)",
    },
];

/// The machine the gate runs on: what it does for a step, and what it has.
trait Machine {
    fn run(&mut self, task: &Task) -> ExitCode;
    fn has(&self, need: Need) -> bool;
}

/// This machine, with the repository at `root`.
struct Local<'a> {
    root: &'a Path,
}

impl Machine for Local<'_> {
    fn run(&mut self, task: &Task) -> ExitCode {
        match task {
            Task::Cargo(args) => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                run_cargo(&args, &format!("cargo {}", args.join(" ")))
            }
            Task::Markers => lint::todo::run(self.root),
            Task::Workflows => lint_workflows(self.root),
            Task::Trace => run_trace(true),
            Task::Checksums(edition) => checksums(edition),
            Task::Codegen => codegen::run(self.root, true),
            Task::Tags => lint::tags::run(self.root),
            Task::Uids => lint::uids::run(self.root),
            Task::Layers => lint::layers::run(self.root),
            Task::Citations => lint::citations::run(self.root),
            Task::Wasm => build_wasm(),
            Task::Docs(args) => build_docs(self.root, args),
            Task::Book => build_book(self.root),
            Task::Corpus(args) => run_corpus(args),
        }
    }

    fn has(&self, need: Need) -> bool {
        match need {
            Need::Actionlint => runs("actionlint", &["-version"]),
            Need::Sha256sum => runs("sha256sum", &["--version"]),
            Need::Mdbook => runs("mdbook", &["--version"]),
            Need::WasmTarget => has_wasm_target(),
            Need::LlvmCov => runs(&cargo_program(), &["llvm-cov", "--version"]),
            Need::CorpusCache => corpus_dir(self.root).is_dir(),
            Need::Dcmtk => std::env::var_os("DCMTK_DCMDUMP").is_some() && has_dcm2json(),
            Need::Interop => has_dcmftest() && imports("pydicom"),
            Need::Dcmdrle => beside_dcmdump("dcmdrle").is_some_and(|path| path.is_file()),
            Need::Dcmdjpeg => beside_dcmdump("dcmdjpeg").is_some_and(|path| path.is_file()),
            Need::Dcmdjpls => beside_dcmdump("dcmdjpls").is_some_and(|path| path.is_file()),
            Need::Gdcm => imports("gdcm"),
            Need::Dciodvfy => has_dciodvfy(),
            Need::NetDcmtk => {
                has_net_tool("DCMTK_ECHOSCU", "echoscu")
                    && has_net_tool("DCMTK_STORESCP", "storescp")
                    && has_net_tool("DCMTK_DCMRECV", "dcmrecv")
            }
            Need::NetPynetdicom => imports("pynetdicom"),
        }
    }
}

/// Whether the active toolchain has the standard library of `wasm32-unknown-unknown`: it is in the
/// list of installed targets of `rustup`, or, without rustup, in the sysroot of `rustc`.
fn has_wasm_target() -> bool {
    let listed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    if let Some(listed) = listed {
        return listed.lines().any(|line| line.trim() == WASM_TARGET);
    }
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    Command::new(rustc)
        .args(["--print", "target-libdir", "--target", WASM_TARGET])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .is_some_and(|dir| Path::new(dir.trim()).is_dir())
}

/// Builds the library for the browser, as ci.yml does.
fn build_wasm() -> ExitCode {
    let status = Command::new(cargo_program())
        .args(WASM_ARGS)
        .env("RUSTFLAGS", WASM_RUSTFLAGS)
        .current_dir(crate::repo_root())
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run cargo build: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Whether dicom3tools' `dciodvfy` is there, where the corpus harness looks for it: `DCIODVFY`,
/// else on the PATH.
fn has_dciodvfy() -> bool {
    let program = std::env::var_os("DCIODVFY").unwrap_or_else(|| "dciodvfy".into());
    // Without a file it reads its input, closed here, and fails; but it starts.
    Command::new(program).output().is_ok()
}

/// Whether DCMTK's `dcmftest` is there, where the corpus harness looks for it: `DCMTK_DCMFTEST`,
/// else beside `DCMTK_DCMDUMP`.
fn has_dcmftest() -> bool {
    if let Some(dcmftest) = std::env::var_os("DCMTK_DCMFTEST") {
        // Without files it fails, but it starts.
        return Command::new(dcmftest).output().is_ok();
    }
    beside_dcmdump("dcmftest").is_some_and(|dcmftest| dcmftest.is_file())
}

/// Whether DCMTK's `dcm2json` is there, where the corpus harness looks for it: `DCMTK_DCM2JSON`,
/// else beside `DCMTK_DCMDUMP`, else on the PATH.
fn has_dcm2json() -> bool {
    if let Some(dcm2json) = std::env::var_os("DCMTK_DCM2JSON") {
        // Without files it fails, but it starts.
        return Command::new(dcm2json).output().is_ok();
    }
    beside_dcmdump("dcm2json").is_some_and(|dcm2json| dcm2json.is_file())
        || Command::new("dcm2json").output().is_ok()
}

/// The DCMTK `tool` in the directory of `DCMTK_DCMDUMP`, with its extension, if that is set.
fn beside_dcmdump(tool: &str) -> Option<PathBuf> {
    std::env::var_os("DCMTK_DCMDUMP").map(|dcmdump| {
        let dcmdump = Path::new(&dcmdump);
        let mut beside = dcmdump.with_file_name(tool);
        if let Some(extension) = dcmdump.extension() {
            beside.set_extension(extension);
        }
        beside
    })
}

/// Whether the DCMTK `tool` of `corpus net` runs, where the harness looks for it: `variable`,
/// else beside `DCMTK_DCMDUMP`, else on the PATH.
fn has_net_tool(variable: &str, tool: &str) -> bool {
    let program = std::env::var_os(variable)
        .map(PathBuf::from)
        .or_else(|| beside_dcmdump(tool))
        .unwrap_or_else(|| PathBuf::from(tool));
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Whether the Python the corpus harness picks imports `module`, isolated (`-I`) as the harness
/// runs it: `PYTHON`, else the first of `python3` and `python` that runs.
fn imports(module: &str) -> bool {
    let statement = format!("import {module}");
    let import = ["-I", "-c", statement.as_str()];
    match std::env::var("PYTHON") {
        Ok(python) => runs(&python, &import),
        Err(_) => ["python3", "python"]
            .into_iter()
            .find(|python| runs(python, &["--version"]))
            .is_some_and(|python| runs(python, &import)),
    }
}

/// The steps passed so far, and those skipped, each with what it needs.
#[derive(Default)]
struct Gate {
    passed: usize,
    skipped: Vec<String>,
}

impl Gate {
    /// Runs one step on `machine`; its failure fails the gate, with the step's name.
    fn step(&mut self, machine: &mut impl Machine, name: &str, task: Task) -> Result<(), String> {
        println!("\n==> {name}");
        if machine.run(&task) == ExitCode::SUCCESS {
            self.passed += 1;
            Ok(())
        } else {
            Err(name.to_string())
        }
    }

    fn skip(&mut self, what: &str) {
        println!("\n==> skipped: {what}");
        self.skipped.push(what.to_string());
    }
}

fn cargo_program() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())
}

/// Whether `program` with `args` runs and succeeds: whether the tool is there.
fn runs(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// The directories under `standard/` that hold an edition and its `SHA256SUMS`.
fn standard_editions(root: &Path) -> Vec<PathBuf> {
    let mut editions: Vec<PathBuf> = fs::read_dir(root.join("standard"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("SHA256SUMS").is_file())
        .collect();
    editions.sort();
    editions
}

/// Checks the files of one edition against its `SHA256SUMS`.
fn checksums(edition: &Path) -> ExitCode {
    let status = Command::new("sha256sum")
        .args(["--check", "--quiet", "SHA256SUMS"])
        .current_dir(edition)
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run sha256sum: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Checks every file of `.github/workflows` with `actionlint`.
fn lint_workflows(root: &Path) -> ExitCode {
    let status = Command::new("actionlint")
        .args(ACTIONLINT_FLAGS)
        .current_dir(root)
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run actionlint: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Builds the user guide, `docs/book`, into `docs/book/book` (ignored by git).
fn build_book(root: &Path) -> ExitCode {
    let status = Command::new("mdbook")
        .args(["build", "docs/book"])
        .current_dir(root)
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run mdbook: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Builds the API docs that `args` select into `target/doc`, failing on a rustdoc warning (a
/// broken intra-doc link, say), as ci.yml builds them and pages.yml the published ones.
fn build_docs(root: &Path, args: &[String]) -> ExitCode {
    let status = Command::new(cargo_program())
        .args(["doc", "--no-deps"])
        .args(args)
        .env("RUSTDOCFLAGS", "-D warnings")
        .current_dir(root)
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run cargo doc: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The corpus cache, found as the harness finds it.
fn corpus_dir(root: &Path) -> PathBuf {
    std::env::var_os("CORPUS_DIR").map_or_else(|| root.join("target").join("corpus"), PathBuf::from)
}

/// The coverage floor that CI applies, read from its workflow.
fn coverage_floor(root: &Path) -> Result<String, String> {
    let path = root.join(CI_WORKFLOW);
    let workflow =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    floor_in(&workflow)
        .map(str::to_string)
        .ok_or_else(|| format!("no `{FLOOR_VARIABLE} <percent>` in {CI_WORKFLOW}"))
}

/// The value of the floor variable in `workflow`, if it is a number.
fn floor_in(workflow: &str) -> Option<&str> {
    workflow
        .lines()
        .find_map(|line| line.trim().strip_prefix(FLOOR_VARIABLE))
        .map(|value| {
            value
                .split('#')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches('"')
        })
        .filter(|value| value.parse::<f64>().is_ok())
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use super::{
        ACTIONLINT_FLAGS, FEATURES, Gate, Machine, Need, Task, WASM_ARGS, WASM_RUSTFLAGS,
        WASM_TARGET, api_docs_task, cargo, cargo_program, clippy_bare, clippy_with, coverage_floor,
        doc_tests_bare, docs, floor_in, packaged_library, packages, run_on, runs,
        standard_editions, steps, tests_bare,
    };

    /// A machine that has what it is given, records what it is asked to do, and fails `fails`.
    struct Fake {
        has: Vec<Need>,
        fails: Option<Task>,
        ran: Vec<Task>,
    }

    impl Fake {
        fn with(has: &[Need]) -> Self {
            Self {
                has: has.to_vec(),
                fails: None,
                ran: Vec::new(),
            }
        }
    }

    impl Machine for Fake {
        fn run(&mut self, task: &Task) -> ExitCode {
            self.ran.push(task.clone());
            if self.fails.as_ref() == Some(task) {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }

        fn has(&self, need: Need) -> bool {
            self.has.contains(&need)
        }
    }

    fn clippy() -> Task {
        cargo(&[
            "clippy",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ])
    }

    /// The steps before the tests, which every machine runs; those that need a tool, the workflow
    /// files, the checksums and the user guide, only `with_tools`.
    fn static_steps(with_tools: bool) -> Vec<Task> {
        static_steps_with(with_tools, with_tools)
    }

    /// As [`static_steps`], the browser build present or not apart from the other tools.
    fn static_steps_with(with_tools: bool, with_wasm: bool) -> Vec<Task> {
        let mut tasks = vec![Task::Markers];
        if with_tools {
            tasks.push(Task::Workflows);
        }
        tasks.extend([
            cargo(&["fmt", "--all", "--check"]),
            clippy(),
            clippy_bare(),
            clippy_with("jiff"),
            clippy_with("jpeg-xl"),
            clippy_with("tokio"),
            cargo(&["deny", "check"]),
            Task::Trace,
        ]);
        if with_tools {
            let editions = standard_editions(&crate::repo_root());
            assert!(!editions.is_empty(), "no edition under standard/");
            tasks.extend(editions.into_iter().map(Task::Checksums));
        }
        tasks.extend([
            Task::Codegen,
            Task::Tags,
            Task::Uids,
            Task::Layers,
            Task::Citations,
            packages(),
            packaged_library(),
        ]);
        if with_wasm {
            tasks.push(Task::Wasm);
        }
        tasks.extend([docs(&["-p", "dcmkit"]), api_docs_task()]);
        if with_tools {
            tasks.push(Task::Book);
        }
        tasks
    }

    /// With every tool, the gate runs the steps of CI in CI's order, and skips none.
    #[test]
    fn with_every_tool_runs_the_steps_of_ci_in_order() {
        let root = crate::repo_root();
        let all = [
            Need::Actionlint,
            Need::Sha256sum,
            Need::Mdbook,
            Need::WasmTarget,
            Need::LlvmCov,
            Need::CorpusCache,
            Need::Dcmtk,
            Need::Interop,
            Need::Dcmdrle,
            Need::Dcmdjpeg,
            Need::Dcmdjpls,
            Need::Gdcm,
            Need::Dciodvfy,
            Need::NetDcmtk,
            Need::NetPynetdicom,
        ];
        let mut machine = Fake::with(&all);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");

        let floor = coverage_floor(&root).expect("a floor in ci.yml");
        let mut expected = static_steps(true);
        expected.extend([
            cargo(&["llvm-cov", "--no-report", "--workspace", "--all-features"]),
            cargo(&["test", "--workspace", "--all-features", "--doc"]),
            tests_bare(),
            doc_tests_bare(),
            cargo(&[
                "llvm-cov",
                "report",
                "--summary-only",
                "--fail-under-lines",
                &floor,
            ]),
            Task::Corpus(vec![
                "test".into(),
                "--parity".into(),
                "--interop".into(),
                "--dciodvfy".into(),
            ]),
            Task::Corpus(vec!["net".into()]),
        ]);
        assert_eq!(machine.ran, expected);
        assert_eq!(gate.passed, expected.len());
        assert!(gate.skipped.is_empty(), "{:?}", gate.skipped);
    }

    /// Without the optional tools the tests run uninstrumented, and the summary names each skip.
    #[test]
    fn without_the_optional_tools_skips_and_names_each() {
        let root = crate::repo_root();
        let mut machine = Fake::with(&[]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");

        let mut expected = static_steps(false);
        expected.extend([
            cargo(&["test", "--workspace", "--all-targets", "--all-features"]),
            cargo(&["test", "--workspace", "--all-features", "--doc"]),
            tests_bare(),
            doc_tests_bare(),
        ]);
        assert_eq!(machine.ran, expected);
        assert_eq!(gate.skipped.len(), 8, "{:?}", gate.skipped);
        assert!(
            gate.skipped.iter().all(|s| s.contains("needs")),
            "{:?}",
            gate.skipped
        );

        // The corpus without DCMTK: read, but not compared with DCMTK's listing.
        let mut machine = Fake::with(&[Need::CorpusCache]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        assert_eq!(machine.ran.last(), Some(&Task::Corpus(vec!["test".into()])));
        assert!(
            gate.skipped.iter().any(|s| s.contains("DCMTK_DCMDUMP")),
            "{:?}",
            gate.skipped
        );

        // DCMTK without pydicom: compared with DCMTK's listing, the outputs not read.
        let mut machine = Fake::with(&[Need::CorpusCache, Need::Dcmtk]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        let parity = Task::Corpus(vec!["test".into(), "--parity".into()]);
        assert_eq!(machine.ran.last(), Some(&parity));
        assert_eq!(gate.skipped.len(), 9, "{:?}", gate.skipped);
        assert!(
            gate.skipped.iter().any(|s| s.contains("pydicom")),
            "{:?}",
            gate.skipped
        );
        assert!(
            gate.skipped.iter().any(|s| s.contains("DCIODVFY")),
            "{:?}",
            gate.skipped
        );

        // The readers without the decoders of the frame comparison: read, and the comparison named.
        let mut machine = Fake::with(&[Need::CorpusCache, Need::Dcmtk, Need::Interop]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        let both = Task::Corpus(vec!["test".into(), "--parity".into(), "--interop".into()]);
        assert_eq!(machine.ran.last(), Some(&both));
        assert!(
            gate.skipped.iter().any(|s| s.contains("gdcm")),
            "{:?}",
            gate.skipped
        );

        // dciodvfy alone: the comparison with it needs no DCMTK.
        let mut machine = Fake::with(&[Need::CorpusCache, Need::Dciodvfy]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        let dciodvfy = Task::Corpus(vec!["test".into(), "--dciodvfy".into()]);
        assert_eq!(machine.ran.last(), Some(&dciodvfy));
        assert!(
            !gate.skipped.iter().any(|s| s.contains("DCIODVFY")),
            "{:?}",
            gate.skipped
        );

        // The readers without DCMTK's dcmdump: neither compared nor read.
        let mut machine = Fake::with(&[Need::CorpusCache, Need::Interop]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        assert_eq!(machine.ran.last(), Some(&Task::Corpus(vec!["test".into()])));
        assert!(
            gate.skipped.iter().any(|s| s.contains("pydicom")),
            "{:?}",
            gate.skipped
        );
    }

    /// A reference decoder that is missing is named, with the stages that skip without it, and no
    /// other is: the corpus run under `--interop` still runs, and a decoder that is there is not
    /// reported missing.
    #[test]
    fn names_each_missing_reference_decoder() {
        let root = crate::repo_root();
        let base = [Need::CorpusCache, Need::Dcmtk, Need::Interop];
        let decoders = [
            (Need::Dcmdrle, "dcmdrle"),
            (Need::Dcmdjpeg, "dcmdjpeg"),
            (Need::Dcmdjpls, "dcmdjpls"),
            (Need::Gdcm, "gdcm"),
        ];
        let both = Task::Corpus(vec!["test".into(), "--parity".into(), "--interop".into()]);
        for (missing, name) in decoders {
            let mut has = base.to_vec();
            has.extend(
                decoders
                    .iter()
                    .map(|(need, _)| *need)
                    .filter(|need| *need != missing),
            );
            let mut machine = Fake::with(&has);
            let mut gate = Gate::default();
            steps(&root, &mut machine, &mut gate).expect("every step passes");
            assert_eq!(machine.ran.last(), Some(&both));
            let named: Vec<_> = gate
                .skipped
                .iter()
                .filter(|skipped| skipped.contains("decoded frames"))
                .collect();
            assert_eq!(named.len(), 1, "{name}: {:?}", gate.skipped);
            assert!(named[0].contains(name), "{name}: {named:?}");
            for (_, other) in decoders.iter().filter(|(need, _)| *need != missing) {
                assert!(!named[0].contains(other), "{name}: {named:?}");
            }
            assert!(named[0].contains("needs"), "{name}: {named:?}");
        }

        // The stages of `encoded` and of frames cut into fragments are named with DCMTK's JPEG
        // decoders, that of the RLE ones is not.
        let mut has = base.to_vec();
        has.extend([Need::Dcmdrle, Need::Dcmdjpeg, Need::Gdcm]);
        let mut gate = Gate::default();
        steps(&root, &mut Fake::with(&has), &mut gate).expect("every step passes");
        let jpls = gate
            .skipped
            .iter()
            .find(|s| s.contains("dcmdjpls"))
            .unwrap();
        assert!(jpls.contains("frames without a table"), "{jpls}");
        assert!(jpls.contains("encoded frames"), "{jpls}");

        // `dcmdrle` is asked for by neither of those, nor GDCM by the frames cut into fragments.
        let stages_of = |missing: &[Need], name: &str| {
            let mut has = base.to_vec();
            has.extend(
                decoders
                    .iter()
                    .map(|(need, _)| *need)
                    .filter(|need| !missing.contains(need)),
            );
            let mut gate = Gate::default();
            steps(&root, &mut Fake::with(&has), &mut gate).expect("every step passes");
            gate.skipped
                .into_iter()
                .find(|s| s.contains(name))
                .expect("named")
        };
        let rle = stages_of(&[Need::Dcmdrle], "dcmdrle");
        assert!(
            rle.contains("decoded frames") && rle.contains("transcoded images"),
            "{rle}"
        );
        assert!(!rle.contains("encoded frames"), "{rle}");
        assert!(!rle.contains("frames without a table"), "{rle}");
        let gdcm = stages_of(&[Need::Gdcm], "gdcm");
        assert!(gdcm.contains("encoded frames"), "{gdcm}");
        assert!(!gdcm.contains("frames without a table"), "{gdcm}");

        // Without the interop readers the decoders are not asked for, nor named.
        let mut gate = Gate::default();
        let mut machine = Fake::with(&[Need::CorpusCache, Need::Dcmtk]);
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        assert!(
            !gate.skipped.iter().any(|s| s.contains("dcmdjpls")),
            "{:?}",
            gate.skipped
        );
    }

    /// The browser build runs where the target is, and is named as skipped where it is not, and
    /// CI builds the same way.
    #[test]
    fn builds_for_the_browser_where_the_target_is_installed() {
        let root = crate::repo_root();
        let mut machine = Fake::with(&[Need::WasmTarget]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        assert!(machine.ran.contains(&Task::Wasm), "{:?}", machine.ran);
        assert!(!gate.skipped.iter().any(|s| s.contains("wasm32")));

        let mut machine = Fake::with(&[]);
        let mut gate = Gate::default();
        steps(&root, &mut machine, &mut gate).expect("every step passes");
        assert!(!machine.ran.contains(&Task::Wasm));
        assert_eq!(
            machine.ran,
            [
                static_steps_with(false, false),
                vec![
                    cargo(&["test", "--workspace", "--all-targets", "--all-features"]),
                    cargo(&["test", "--workspace", "--all-features", "--doc"]),
                    tests_bare(),
                    doc_tests_bare(),
                ]
            ]
            .concat()
        );
        assert!(
            gate.skipped
                .iter()
                .any(|s| s.contains("wasm32-unknown-unknown") && s.contains("needs")),
            "{:?}",
            gate.skipped
        );

        // CI's step builds with the same command line, the codec features of the manifest included.
        let workflow = std::fs::read_to_string(root.join(super::CI_WORKFLOW)).expect("ci.yml");
        let lines: Vec<&str> = workflow.lines().map(str::trim).collect();
        let command = format!("run: cargo {}", WASM_ARGS.join(" "));
        assert!(
            lines.contains(&command.as_str()),
            "no `{command}` in ci.yml"
        );
        let flags = format!("RUSTFLAGS: {WASM_RUSTFLAGS}");
        assert!(lines.contains(&flags.as_str()), "no `{flags}` in ci.yml");
        let add = format!("rustup target add {WASM_TARGET}");
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("run: ") && line.contains(&add)),
            "no `{add}` in a run line of ci.yml"
        );
    }

    /// The network interop runs with either peer, needs no corpus cache, and names the peer it
    /// lacks.
    #[test]
    fn runs_the_network_interop_with_the_peers_it_finds() {
        let root = crate::repo_root();
        let net = Task::Corpus(vec!["net".into()]);
        for (has, missing) in [
            (Need::NetDcmtk, "pynetdicom"),
            (Need::NetPynetdicom, "echoscu"),
        ] {
            let mut machine = Fake::with(&[has]);
            let mut gate = Gate::default();
            steps(&root, &mut machine, &mut gate).expect("every step passes");
            assert_eq!(machine.ran.last(), Some(&net));
            let skipped: Vec<_> = gate
                .skipped
                .iter()
                .filter(|s| s.contains("corpus net"))
                .collect();
            assert!(
                skipped.len() == 1 && skipped[0].contains(missing),
                "{:?}",
                gate.skipped
            );
        }
        let mut machine = Fake::with(&[]);
        steps(&root, &mut machine, &mut Gate::default()).expect("every step passes");
        assert!(!machine.ran.contains(&net), "{:?}", machine.ran);
    }

    /// Every feature of the library's manifest is checked alone, and none is on by default.
    #[test]
    fn checks_each_feature_of_the_library() {
        let manifest = crate::repo_root().join("crates/dcmkit/Cargo.toml");
        let manifest = std::fs::read_to_string(manifest).expect("the library's manifest");
        let features: Vec<&str> = manifest
            .lines()
            .skip_while(|line| *line != "[features]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('='))
            .map(|(name, _)| name.trim())
            .collect();
        assert_eq!(features, FEATURES);
    }

    /// CI checks the workflow files as the gate does, and from two workflows, because an invalid
    /// one starts no job and cannot report itself (#822).
    #[test]
    fn two_workflows_check_the_workflow_files_with_the_flags_of_the_gate() {
        let github = crate::repo_root().join(".github");
        let read = |file: &str| std::fs::read_to_string(github.join(file)).expect(file);
        let command = format!("/actionlint\" {}", ACTIONLINT_FLAGS.join(" "));
        assert!(
            read("scripts/check-workflows.sh")
                .lines()
                .any(|line| line.ends_with(&command)),
            "no `{command}` in check-workflows.sh"
        );
        for workflow in ["workflows/ci.yml", "workflows/cross.yml"] {
            assert!(
                read(workflow)
                    .lines()
                    .any(|line| line.trim() == "run: .github/scripts/check-workflows.sh"),
                "{workflow} does not check the workflow files"
            );
        }
    }

    /// The gate stops at the first failing step, and fails.
    #[test]
    fn stops_at_the_first_failing_step() {
        let root = crate::repo_root();
        let mut machine = Fake::with(&[]);
        machine.fails = Some(clippy());
        assert_eq!(run_on(&root, &mut machine), ExitCode::FAILURE);
        assert_eq!(machine.ran.len(), 3, "{:?}", machine.ran);
        assert_eq!(machine.ran.last(), Some(&clippy()));

        assert_eq!(run_on(&root, &mut Fake::with(&[])), ExitCode::SUCCESS);
    }

    #[test]
    fn tells_a_tool_that_runs_from_one_that_is_not_there() {
        assert!(runs(&cargo_program(), &["--version"]));
        assert!(!runs("no-such-tool-of-the-dicom-xtask", &["--version"]));
    }

    #[test]
    fn reads_the_floor_of_a_workflow() {
        assert_eq!(floor_in("env:\n  COVERAGE_MIN_LINES: 85\n"), Some("85"));
        assert_eq!(
            floor_in("    COVERAGE_MIN_LINES: \"86.5\" # ratcheted\n"),
            Some("86.5")
        );
        assert_eq!(
            floor_in("run: --fail-under-lines \"$COVERAGE_MIN_LINES\"\n"),
            None
        );
        assert_eq!(floor_in("COVERAGE_MIN_LINES: lots\n"), None);
    }

    /// The gate and CI apply the same floor only while CI's workflow states it as the gate reads it.
    #[test]
    fn finds_the_floor_of_the_ci_workflow() {
        let floor = coverage_floor(&crate::repo_root()).expect("a floor in ci.yml");
        assert!(floor.parse::<f64>().is_ok_and(|f| f > 0.0), "{floor}");
    }
}
