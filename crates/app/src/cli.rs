//! `reqlo run` and `reqlo send`: the Collection Runner, and Send, without
//! the window, for a terminal, a shell script or CI. Requests go through
//! the same steps as in the app.

use std::io::{IsTerminal as _, Write as _};
use std::time::Duration;

use reqlo_core::model::{ApiRequest, AssertionRule, Auth, Environment, OAuth2CachedToken, Protocol};
use reqlo_core::template::VarMap;
use reqlo_core::{Ancestors, check, oauth2, resolve, runner, script};
use reqlo_store::{Store, WorkspaceData};

use crate::assertion_editor::Received;
use crate::net::{Net, Response};
use crate::workbench::{Main, history_entry, post_script_context, pre_script_context, read_token, token_renewal};

const RUN_USAGE: &str = "\
Usage: reqlo run <collection> [options]
       reqlo run <file or folder> [options]

Runs every request in a collection, or in one of its folders, the way the
Runner does. Exits 0 when all pass, 1 when any fails, 2 when it can't run.

The collection can be a file or folder instead of one in the app: a folder
Reqlo exported or synced for Git, a Bruno folder, or a Reqlo, Postman,
Insomnia or OpenAPI file. Nothing of the app is read or kept then, which
suits CI.

Options:
  -f, --folder <name>       Run only this folder of the collection
  -w, --workspace <name>    The collection's workspace (default: the one open last)
  -e, --env <name>          The environment (default: the one selected in the app;
                            \"none\" for none)
      --var <name=value>    Set a variable over everything else; repeatable
      --env-file <file>     Use a Postman environment or globals file, or a
                            .env file (with a file or folder to run)
  -c, --collection <name>   Which collection of a workspace file to run
  -d, --data <file>         A CSV or JSON file: one iteration per row, its
                            columns as variables
  -n, --iterations <n>      Run this many times, without a data file
      --delay <ms>          Wait between requests
      --retries <n>         Send a request again, up to n times (max 5), when
                            it gets no response, a 5xx or a 429
      --bail                Stop at the first failure
      --junit <file>        Write a JUnit XML report
      --json <file>         Write a JSON report
      --html <file>         Write an HTML report to read or share
  -h, --help                Show this

The run is kept under Past runs in the app, and each send in History. What
scripts and extracts set is used by the requests after it, but isn't saved
to the environment.";

const SEND_USAGE: &str = "\
Usage: reqlo send <request> [options]

Sends one saved request, the way Send does, and writes the response body to
stdout. Exits 0 when it passes its checks, 1 when it doesn't (or the server
couldn't be reached), 2 when it can't be sent.

Options:
  -c, --collection <name>   Look for the request in this collection
  -w, --workspace <name>    The request's workspace (default: the one open last)
  -e, --env <name>          The environment (default: the one selected in the app;
                            \"none\" for none)
      --var <name=value>    Set a variable over everything else; repeatable
  -i, --include             Write the status line and headers before the body
  -o, --output <file>       Write the body to a file instead
  -h, --help                Show this

The send is kept in History in the app; what its scripts and extracts set
isn't saved to the environment.";

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Run,
    Send,
}

#[derive(Default)]
struct Options {
    /// The collection to run, or the request to send.
    target: String,
    folder: Option<String>,
    collection: Option<String>,
    workspace: Option<String>,
    env: Option<String>,
    vars: Vec<(String, String)>,
    data: Option<String>,
    iterations: Option<usize>,
    delay: u64,
    bail: bool,
    junit: Option<String>,
    html: Option<String>,
    retries: u32,
    json: Option<String>,
    include: bool,
    output: Option<String>,
    env_file: Option<String>,
    /// The database to use instead of the app's.
    store: Option<std::path::PathBuf>,
}

fn parse(command: Command, args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    let mut positional = Vec::new();
    let run = command == Command::Run;
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut value =
            || inline.clone().or_else(|| it.next().cloned()).ok_or_else(|| format!("{flag} needs a value."));
        match flag {
            "-w" | "--workspace" => o.workspace = Some(value()?),
            "-e" | "--env" | "--environment" => o.env = Some(value()?),
            "--var" => {
                let text = value()?;
                match text.split_once('=') {
                    Some((k, v)) if !k.trim().is_empty() => o.vars.push((k.trim().to_string(), v.to_string())),
                    _ => return Err(format!("--var takes name=value, not “{text}”.")),
                }
            }
            "-f" | "--folder" if run => o.folder = Some(value()?),
            "-d" | "--data" if run => o.data = Some(value()?),
            "-n" | "--iterations" if run => {
                let text = value()?;
                match text.trim().parse::<usize>() {
                    Ok(n) if (1..=runner::MAX_ITERATIONS).contains(&n) => o.iterations = Some(n),
                    _ => return Err(format!("--iterations takes 1 to {}, not “{text}”.", runner::MAX_ITERATIONS)),
                }
            }
            "--delay" if run => {
                let text = value()?;
                o.delay =
                    text.trim().parse::<u64>().map_err(|_| format!("--delay takes milliseconds, not “{text}”."))?;
                o.delay = o.delay.min(runner::MAX_DELAY_MS);
            }
            "--bail" if run => o.bail = true,
            "--retries" if run => {
                let text = value()?;
                o.retries = match text.trim().parse::<u32>() {
                    Ok(n) if n <= runner::MAX_RETRIES => n,
                    _ => return Err(format!("--retries takes 0 to {}, not “{text}”.", runner::MAX_RETRIES)),
                };
            }
            "--junit" if run => o.junit = Some(value()?),
            "--json" if run => o.json = Some(value()?),
            "--html" if run => o.html = Some(value()?),
            "-c" | "--collection" => o.collection = Some(value()?),
            "--env-file" if run => o.env_file = Some(value()?),
            "-i" | "--include" if !run => o.include = true,
            "-o" | "--output" if !run => o.output = Some(value()?),
            f if f.starts_with('-') && f.len() > 1 => return Err(format!("Unknown option {f}.")),
            _ => positional.push(arg.clone()),
        }
    }
    let what = if run { "collection to run" } else { "request to send" };
    match positional.as_slice() {
        [one] => o.target = one.clone(),
        [] => return Err(format!("Name the {what}.")),
        [_, extra, ..] => return Err(format!("Unexpected “{extra}”: name one {what}.")),
    }
    if o.data.is_some() && o.iterations.is_some() {
        return Err("Use --data or --iterations, not both.".into());
    }
    Ok(o)
}

/// Runs `reqlo run …`, or `reqlo send …` when `send`, returning the exit
/// code.
pub fn main(args: &[String], send: bool) -> i32 {
    attach_console();
    let (command, usage) = if send { (Command::Send, SEND_USAGE) } else { (Command::Run, RUN_USAGE) };
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{usage}");
        return 0;
    }
    let options = match parse(command, args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("reqlo: {e}\n\n{usage}");
            return 2;
        }
    };
    let outcome = match command {
        Command::Run => run(options),
        Command::Send => send_one(options),
    };
    match outcome {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("reqlo: {e}");
            2
        }
    }
}

const MOCK_USAGE: &str = "\
Usage: reqlo mock <collection> [options]

Serves a collection's mocks on 127.0.0.1 until stopped (Ctrl-C), matching
each request's method and path, and prints every request it answers.

Options:
  -w, --workspace <name>    The collection's workspace (default: the one open last)
  -p, --port <port>         The port to try first (default: 4010; the next free
                            one is taken when it's in use)
  -r, --record <url>        Send what no mock answers to the real API at <url>
                            and keep its answer in the collection as a new mock,
                            so the same call is answered without it next time
  -h, --help                Show this";

/// Runs `reqlo mock …`, returning the exit code.
pub fn mock(args: &[String]) -> i32 {
    attach_console();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{MOCK_USAGE}");
        return 0;
    }
    match serve_mocks(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("reqlo: {e}\n\n{MOCK_USAGE}");
            2
        }
    }
}

fn serve_mocks(args: &[String]) -> Result<(), String> {
    let (mut collection, mut workspace, mut port, mut upstream) = (None, None, 4010u16, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value."));
        match arg.as_str() {
            "-w" | "--workspace" => workspace = Some(value(arg)?),
            "-p" | "--port" => port = value(arg)?.parse().map_err(|_| "--port needs a number from 0 to 65535.")?,
            "-r" | "--record" => upstream = Some(value(arg)?),
            a if a.starts_with('-') => return Err(format!("Unknown option {a}.")),
            a if collection.is_none() => collection = Some(a.to_owned()),
            a => return Err(format!("One collection at a time, so {a} is one too many.")),
        }
    }
    let collection = collection.ok_or("Which collection? Give its name.")?;
    let options = Options { target: collection.clone(), workspace, ..Options::default() };
    let session = Session::open(&options)?;
    let c = find(&session.data.collections, &collection, "collection", |c| &c.id, |c| &c.name)?.clone();
    let routes = reqlo_core::mock_server::routes(
        session.data.requests.iter().filter(|r| r.collection_id.as_deref() == Some(c.id.as_str())),
    );
    if routes.is_empty() && upstream.is_none() {
        return Err(format!(
            "No request in “{}” has a mock. Turn one on in a request's Mock tab first, or record them from the real \
             API with --record <url>.",
            c.name
        ));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let listener = runtime.block_on(crate::mock_server::bind(port))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    println!("Serving the mocks of “{}” on http://127.0.0.1:{port}", c.name);
    for r in &routes {
        println!("  {:<7} {}  ({})", r.method, r.path, r.name);
    }
    if let Some(url) = &upstream {
        println!("Recording what they don't answer from {url}");
    }
    let _ = std::io::stdout().flush();
    let shared = std::sync::Arc::new(std::sync::RwLock::new(routes));
    let (tx, rx) = std::sync::mpsc::channel();
    runtime.spawn(crate::mock_server::serve(
        listener,
        shared.clone(),
        std::sync::Arc::new(std::sync::RwLock::new(upstream)),
        move |hit| {
            let label = match (&hit.route, &hit.recorded) {
                (Some(r), _) => format!("→ {r}"),
                (None, Some(_)) => "→ recorded".to_owned(),
                (None, None) => String::new(),
            };
            println!("{} {:<7} {} {label}", hit.status, hit.method, hit.target);
            let _ = std::io::stdout().flush();
            if let Some(call) = hit.recorded {
                let _ = tx.send(call);
            }
        },
    ));
    // Keep each recorded call, unless one before it already covers it.
    let mut requests = session.data.requests;
    for call in rx {
        let path = reqlo_core::mock_server::path_of(&call.url);
        let covered =
            shared.read().is_ok_and(|r| reqlo_core::mock_server::answer(&r, &call.method, &path, None).route.is_some());
        let Some(mut request) = reqlo_core::record::request(&call).filter(|_| !covered) else { continue };
        request.workspace_id = c.workspace_id.clone();
        request.collection_id = Some(c.id.clone());
        request.position = requests
            .iter()
            .filter(|r| r.collection_id.as_deref() == Some(c.id.as_str()) && r.folder_id.is_none())
            .map(|r| r.position)
            .fold(-1.0f64, f64::max)
            + 1.0;
        if let Err(e) = session.store.put(&request) {
            eprintln!("Couldn't keep {} {path}: {e}", call.method);
            continue;
        }
        requests.push(request);
        if let Ok(mut live) = shared.write() {
            *live = reqlo_core::mock_server::routes(
                requests.iter().filter(|r| r.collection_id.as_deref() == Some(c.id.as_str())),
            );
        }
    }
    Ok(())
}

/// One thing to find by name or id, which must match just one.
fn find<'a, T>(
    items: &'a [T],
    wanted: &str,
    what: &str,
    id: impl Fn(&T) -> &str,
    name: impl Fn(&T) -> &str,
) -> Result<&'a T, String> {
    if let Some(item) = items.iter().find(|i| id(i) == wanted) {
        return Ok(item);
    }
    let matches: Vec<&T> = items.iter().filter(|i| name(i).trim().eq_ignore_ascii_case(wanted.trim())).collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => {
            let names: Vec<String> = items.iter().map(|i| format!("“{}”", name(i))).collect();
            Err(match names.is_empty() {
                true => format!("There's no {what} “{wanted}”, nor any {what}."),
                false => format!("There's no {what} “{wanted}”. There are: {}.", names.join(", ")),
            })
        }
        _ => Err(format!("{} {what}s are called “{wanted}”: use the id instead.", matches.len())),
    }
}

struct Session {
    store: Store,
    data: WorkspaceData,
    env: Option<Environment>,
    /// `--var` values, over everything else.
    overrides: Vec<(String, String)>,
    net: Net,
}

impl Session {
    /// The workspace and environment the options name, and a client set up
    /// with the saved proxy, certificates and cookies.
    fn open(options: &Options) -> Result<Self, String> {
        let store = match &options.store {
            Some(path) => Store::open(path),
            None => Store::open_sealed(&Store::default_path()),
        }
        .map_err(|e| format!("can't open the database: {e}"))?;
        let workspaces = store.workspaces().map_err(|e| e.to_string())?;
        let workspace = match &options.workspace {
            Some(w) => find(&workspaces, w, "workspace", |w| &w.id, |w| &w.name)?.clone(),
            None => {
                let last = store.setting("activeWorkspace").ok().flatten();
                workspaces
                    .iter()
                    .find(|w| Some(&w.id) == last.as_ref())
                    .or(workspaces.first())
                    .cloned()
                    .ok_or("There's no workspace yet: open the app to make one.")?
            }
        };
        let data = store.load(workspace).map_err(|e| e.to_string())?;
        let env = match options.env.as_deref() {
            Some(e) if e.eq_ignore_ascii_case("none") => None,
            Some(e) => Some(find(&data.environments, e, "environment", |x| &x.id, |x| &x.name)?.clone()),
            None => {
                let saved = store.setting(&format!("activeEnvironment:{}", data.workspace.id)).ok().flatten();
                data.environments.iter().find(|e| Some(&e.id) == saved.as_ref()).cloned()
            }
        };
        let mut net = Net::new();
        if let Err(e) = net.set_proxy(crate::workbench::proxy::saved(&store)) {
            eprintln!("reqlo: the saved proxy can't be used, so the system's is: {e}");
        }
        if let Err(e) = net.set_certs(crate::workbench::certs::saved(&store)) {
            eprintln!("reqlo: the saved client certificates can't be used: {e}");
        }
        net.cookies.load(&data.workspace.id, crate::workbench::cookies::saved(&store, &data.workspace.id));
        Ok(Session { store, data, env, overrides: options.vars.clone(), net })
    }
}

/// A database of its own, for running a file or folder, gone once the run
/// is.
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        for end in ["", "-wal", "-shm", "-journal"] {
            let mut path = self.0.clone().into_os_string();
            path.push(end);
            let _ = std::fs::remove_file(path);
        }
    }
}

/// When the collection named is a file or folder, brings it into a scratch
/// database and points `options` at it.
fn from_files(options: &mut Options) -> Result<Option<Scratch>, String> {
    use reqlo_core::export::Export;
    use reqlo_core::model::{Collection, Workspace};

    let at = std::path::Path::new(&options.target);
    if !at.exists() {
        if options.env_file.is_some() {
            return Err(format!("--env-file is for running a file or folder, and there's no “{}”.", options.target));
        }
        return Ok(None);
    }
    let (export, mut environments, warnings) = if at.is_dir() {
        let files = reqlo_core::git_sync::folder_files(at);
        if reqlo_core::git_export::looks_like(&files) {
            let (export, warnings) = reqlo_core::git_export::read(&files)?;
            (Export::Collection(export), Vec::new(), warnings)
        } else if files.iter().any(|(p, _)| p.ends_with(".bru")) {
            let mut c = reqlo_core::bruno::parse_folder(&files);
            if let Export::Collection(col) = &mut c.export
                && col.collection.name.is_empty()
            {
                col.collection.name = at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            }
            (c.export, c.environments, c.warnings)
        } else {
            return Err(format!(
                "{} isn't a collection folder: it has neither a _collection.json nor .bru files.",
                at.display()
            ));
        }
    } else {
        let text = std::fs::read_to_string(at).map_err(|e| format!("can't read {}: {e}", at.display()))?;
        let imported = reqlo_core::import::parse(&text).map_err(|e| format!("{}: {e}", at.display()))?;
        (imported.export, imported.environments, imported.warnings)
    };
    for w in &warnings {
        eprintln!("reqlo: {w}");
    }

    let path =
        std::env::temp_dir().join(format!("reqlo-run-{}-{}.db", std::process::id(), reqlo_core::model::new_id()));
    let scratch = Scratch(path.clone());
    let store = Store::open(&path).map_err(|e| format!("can't make a scratch database: {e}"))?;
    let failed = |e: reqlo_store::StoreError| e.to_string();
    let workspace = Workspace { name: "CI".into(), ..Workspace::default() };
    store.put(&workspace).map_err(failed)?;
    let ws = store.import(export, &workspace.id).map_err(failed)?;
    let mut globals = Vec::new();
    if let Some(file) = &options.env_file {
        let text = std::fs::read_to_string(file).map_err(|e| format!("can't read {file}: {e}"))?;
        let name = std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match reqlo_core::postman_env::read(&text) {
            Some(p) if p.globals => globals = p.variables,
            Some(p) => {
                environments.push(Environment { name: p.name, variables: p.variables, ..Environment::default() })
            }
            None => environments.push(Environment {
                name: reqlo_core::dotenv::environment_name(&name),
                variables: reqlo_core::dotenv::variables(&reqlo_core::dotenv::parse(&text).pairs),
                ..Environment::default()
            }),
        }
        // The file's environment is the one used, unless --env names another.
        if options.env.is_none() {
            options.env = environments.last().map(|e| e.id.clone());
        }
    }
    for mut env in environments {
        env.workspace_id = ws.clone();
        store.put(&env).map_err(failed)?;
    }
    if !globals.is_empty() {
        let mut w = store.workspaces().map_err(failed)?.into_iter().find(|w| w.id == ws).ok_or("the workspace went")?;
        w.globals = globals;
        store.put(&w).map_err(failed)?;
    }
    let imported = store.workspaces().map_err(failed)?.into_iter().find(|w| w.id == ws).ok_or("the workspace went")?;
    let collections: Vec<Collection> = store.load(imported).map_err(failed)?.collections;
    let collection = match (&options.collection, collections.as_slice()) {
        (Some(c), _) => find(&collections, c, "collection", |x| &x.id, |x| &x.name)?,
        (None, [one]) => one,
        (None, []) => return Err(format!("There's no collection in {}.", at.display())),
        (None, _) => {
            let names: Vec<String> = collections.iter().map(|c| format!("“{}”", c.name)).collect();
            return Err(format!(
                "{} holds {} collections: pick one with --collection ({}).",
                at.display(),
                names.len(),
                names.join(", ")
            ));
        }
    };
    options.target = collection.id.clone();
    options.workspace = Some(ws);
    options.store = Some(path);
    Ok(Some(scratch))
}

fn run(mut options: Options) -> Result<bool, String> {
    let _scratch = from_files(&mut options)?;
    let mut session = Session::open(&options)?;
    let data = &session.data;
    let collection = find(&data.collections, &options.target, "collection", |c| &c.id, |c| &c.name)?.clone();
    let folder = match &options.folder {
        Some(f) => {
            let folders: Vec<_> = data.folders.iter().filter(|x| x.collection_id == collection.id).cloned().collect();
            Some(find(&folders, f, "folder", |x| &x.id, |x| &x.name)?.clone())
        }
        None => None,
    };
    let passes: Vec<(Option<usize>, runner::Iteration)> = match (&options.data, options.iterations) {
        (Some(file), _) => {
            let text = std::fs::read_to_string(file).map_err(|e| format!("can't read {file}: {e}"))?;
            let rows = runner::parse_data(file, &text)?;
            rows.into_iter().enumerate().map(|(ix, row)| (Some(ix + 1), row)).collect()
        }
        (None, Some(n)) if n > 1 => (1..=n).map(|ix| (Some(ix), Vec::new())).collect(),
        _ => vec![(None, Vec::new())],
    };

    let (requests, skipped) = runner::requests_in_order(
        &collection.id,
        folder.as_ref().map(|f| f.id.as_str()),
        &data.requests,
        &data.folders,
    );
    let requests: Vec<ApiRequest> = requests.into_iter().cloned().collect();
    if requests.is_empty() {
        return Err(format!("“{}” has no requests to run.", folder.as_ref().map_or(&collection.name, |f| &f.name)));
    }
    let (kind, label, target_id) = match &folder {
        Some(f) => ("Folder", f.name.clone(), f.id.clone()),
        None => ("Collection", collection.name.clone(), collection.id.clone()),
    };
    let iterations = if passes[0].0.is_some() { passes.len() } else { 0 };

    let paint = Paint(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    let env_name = session.env.as_ref().map_or("no environment".to_string(), |e| format!("“{}”", e.name));
    println!("{} · {env_name}", paint.bold(&label));
    if skipped > 0 {
        println!("{}", paint.dim(&format!("{skipped} WebSocket request(s) left out")));
    }

    let mut rows: Vec<runner::RecordRow> = Vec::new();
    for (iteration, _) in &passes {
        for r in &requests {
            rows.push(runner::RecordRow {
                request_id: r.id.clone(),
                name: r.name.clone(),
                method: method_of(r),
                iteration: *iteration,
                result: None,
                passed: false,
            });
        }
    }
    let mut stopped = None;
    let mut ix = 0;
    'passes: for (iteration, values) in &passes {
        if let Some(n) = iteration {
            println!("\n{}", paint.dim(&format!("Iteration {n} of {}", passes.len())));
        }
        let pass = (iteration.unwrap_or(1), values.clone());
        for r in &requests {
            if ix > 0 && options.delay > 0 {
                std::thread::sleep(Duration::from_millis(options.delay));
            }
            let mut attempt = 1;
            let (mut result, rules) = loop {
                let (result, rules) = match session.run_one(&r.id, &pass) {
                    Ok((result, rules, _)) => (result, rules),
                    Err(e) => (runner::Result::failed(e), Vec::new()),
                };
                if attempt > options.retries || !runner::worth_retrying(&result) {
                    break (result, rules);
                }
                println!("{}", paint.dim(&format!("  … {}, trying again", runner::failure(&result))));
                std::thread::sleep(Duration::from_millis(runner::retry_wait_ms(attempt)));
                attempt += 1;
            };
            runner::record_attempts(&mut result, attempt);
            let passed = result.passed(&rules);
            print_row(&paint, &rows[ix], &result, passed);
            rows[ix].result = Some(result);
            rows[ix].passed = passed;
            ix += 1;
            if options.bail && !passed && ix < rows.len() {
                stopped = Some("Stopped at the first failure.".to_string());
                break 'passes;
            }
        }
    }

    let record = runner::Record {
        id: reqlo_core::model::new_id(),
        workspace_id: session.data.workspace.id.clone(),
        kind: kind.into(),
        target_id,
        label: label.clone(),
        finished_at: reqlo_core::model::now_ms(),
        iterations,
        skipped,
        stopped: stopped.clone(),
        rows,
    };
    let (passed, failed) = record.counts();
    let not_run = record.rows.len() - passed - failed;
    println!();
    if let Some(why) = &stopped {
        println!("{}", paint.dim(why));
    }
    let mut summary = vec![paint.green(&format!("{passed} passed"))];
    if failed > 0 {
        summary.push(paint.red(&format!("{failed} failed")));
    }
    if not_run > 0 {
        summary.push(paint.dim(&format!("{not_run} not run")));
    }
    println!("{}", summary.join(", "));

    if let Ok(Some(before)) = session.store.run_before(&record) {
        let changes = runner::compare(&before, &record);
        for (row, change) in record.rows.iter().zip(changes) {
            let Some(change) = change else { continue };
            let what = match change {
                runner::Change::Broke => paint.red("newly failing"),
                runner::Change::Fixed => paint.green("fixed"),
            };
            println!("  {what}  {}", title(row));
        }
    }
    if let Err(e) = session.store.add_run(&record) {
        eprintln!("reqlo: the run wasn't kept: {e}");
    }

    let entries: Vec<runner::Entry> = record
        .rows
        .iter()
        .map(|r| runner::Entry {
            name: &r.name,
            method: &r.method,
            iteration: r.iteration,
            outcome: r.result.as_ref().map(|res| (res, r.passed)),
        })
        .collect();
    for (file, text) in [
        (&options.junit, options.junit.as_ref().map(|_| runner::report_junit(&label, &entries))),
        (&options.json, options.json.as_ref().map(|_| runner::report_json(&label, &entries))),
        (
            &options.html,
            options.html.as_ref().map(|_| reqlo_core::run_html::report_html(&label, record.finished_at, &entries)),
        ),
    ] {
        if let (Some(file), Some(text)) = (file, text) {
            std::fs::write(file, text).map_err(|e| format!("can't write {file}: {e}"))?;
        }
    }
    let _ = std::io::stdout().flush();
    Ok(failed == 0 && not_run == 0)
}

fn send_one(options: Options) -> Result<bool, String> {
    let mut session = Session::open(&options)?;
    let data = &session.data;
    let candidates: Vec<&ApiRequest> = match &options.collection {
        Some(c) => {
            let collection = find(&data.collections, c, "collection", |x| &x.id, |x| &x.name)?;
            data.requests.iter().filter(|r| r.collection_id.as_ref() == Some(&collection.id)).collect()
        }
        None => data.requests.iter().collect(),
    };
    let request = find(&candidates, &options.target, "request", |r| &r.id, |r| &r.name)?;
    if request.protocol != Protocol::Http {
        let kind = if request.protocol == Protocol::Grpc { "gRPC" } else { "WebSocket" };
        return Err(format!("“{}” is a {kind} request: open it in the app.", request.name));
    }
    let id = request.id.clone();
    let (result, rules, response) = session.run_one(&id, &(1, Vec::new()))?;
    let passed = result.passed(&rules);

    let mut out: Vec<u8> = Vec::new();
    if options.include && response.error.is_none() {
        out.extend(format!("HTTP {} {}", response.status, response.status_text).trim_end().as_bytes());
        out.push(b'\n');
        for (k, v) in &response.headers {
            out.extend(format!("{k}: {v}\n").as_bytes());
        }
        out.push(b'\n');
    }
    if let Some(file) = &options.output {
        std::fs::write(file, &response.body).map_err(|e| format!("can't write {file}: {e}"))?;
    } else {
        out.extend(&response.body);
    }
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&out).and_then(|_| stdout.flush()).map_err(|e| e.to_string())?;
    drop(stdout);

    // What happened goes to stderr, beside the body.
    let paint = Paint(std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    if response.truncated {
        eprintln!("{}", paint.dim(&format!("Only the first {} MB of the body was kept.", crate::net::MAX_BODY >> 20)));
    }
    if !passed {
        eprintln!("{}", paint.red(&runner::failure(&result)));
    }
    if let Some(note) = &result.note {
        eprintln!("{}", paint.dim(note));
    }
    Ok(passed)
}

fn method_of(r: &ApiRequest) -> String {
    match r.protocol {
        reqlo_core::model::Protocol::Websocket => "WS".into(),
        reqlo_core::model::Protocol::Grpc => "gRPC".into(),
        reqlo_core::model::Protocol::Http => r.method.as_str().into(),
    }
}

fn title(row: &runner::RecordRow) -> String {
    let name = if row.name.trim().is_empty() { "Untitled request" } else { &row.name };
    match row.iteration {
        Some(n) => format!("{} {name} (#{n})", row.method),
        None => format!("{} {name}", row.method),
    }
}

fn print_row(paint: &Paint, row: &runner::RecordRow, result: &runner::Result, passed: bool) {
    let name = if row.name.trim().is_empty() { "Untitled request" } else { &row.name };
    let mark = if passed { paint.green("✓") } else { paint.red("✗") };
    let status = result.status.map(|s| format!("{s} {}", result.status_text).trim().to_string());
    let timing = status.map_or(String::new(), |s| format!("{s} · {} ms", result.duration_ms));
    println!("  {mark} {:<7} {name}  {}", row.method, paint.dim(&timing));
    if !passed {
        println!("      {}", paint.red(&runner::failure(result)));
    }
    if let Some(note) = &result.note {
        println!("      {}", paint.dim(note));
    }
}

/// ANSI colors, when writing to a terminal.
struct Paint(bool);

impl Paint {
    fn wrap(&self, code: &str, text: &str) -> String {
        if self.0 { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() }
    }
    fn bold(&self, t: &str) -> String {
        self.wrap("1", t)
    }
    fn dim(&self, t: &str) -> String {
        self.wrap("2", t)
    }
    fn green(&self, t: &str) -> String {
        self.wrap("32", t)
    }
    fn red(&self, t: &str) -> String {
        self.wrap("31", t)
    }
}

impl Session {
    fn context(
        &self,
        id: &str,
        (pass, values): &(usize, runner::Iteration),
    ) -> Result<(ApiRequest, Ancestors, VarMap), String> {
        let request = self.data.requests.iter().find(|r| r.id == id).cloned().ok_or("This request was deleted.")?;
        if request.url.trim().is_empty() && !request.mock.enabled {
            return Err("The request has no URL.".into());
        }
        let ancestors = Ancestors::of(
            request.collection_id.as_deref(),
            request.folder_id.as_deref(),
            &self.data.collections,
            &self.data.folders,
        );
        let mut vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.env.as_ref());
        vars.insert(reqlo_core::template::ITERATION.to_string(), pass.to_string());
        vars.extend(values.iter().cloned());
        vars.extend(self.overrides.iter().cloned());
        reqlo_core::secret_ref::read_all(&reqlo_core::secret_ref::unread(&vars))?;
        reqlo_core::secret_ref::fill(&mut vars);
        Ok((request, ancestors, vars))
    }

    /// Keeps what a script or extract set for the requests after it; false
    /// when there's no environment to keep it in.
    fn keep(&mut self, values: &[(String, String)]) -> bool {
        match &mut self.env {
            Some(env) => {
                check::merge_variables(&mut env.variables, values);
                true
            }
            None => values.is_empty(),
        }
    }

    /// Keeps a renewed token where the auth holding it lives, as the app
    /// does, so the next run needn't renew it again.
    fn store_token(&mut self, owner: Main, token: OAuth2CachedToken) {
        let set = |auth: &mut Auth| auth.oauth2.get_or_insert_default().cached_token = Some(token.clone());
        let saved = match &owner {
            Main::Request(id) => self.data.requests.iter_mut().find(|r| &r.id == id).map(|r| {
                set(&mut r.auth);
                self.store.put(&*r)
            }),
            Main::Folder(id) => self.data.folders.iter_mut().find(|f| &f.id == id).map(|f| {
                set(&mut f.defaults.auth);
                self.store.put(&*f)
            }),
            Main::Collection(id) => self.data.collections.iter_mut().find(|c| &c.id == id).map(|c| {
                set(&mut c.defaults.auth);
                self.store.put(&*c)
            }),
            _ => None,
        };
        if let Some(Err(e)) = saved {
            eprintln!("reqlo: the renewed token wasn't saved: {e}");
        }
    }

    /// One request of the run, through the Runner's steps.
    fn run_one(
        &mut self,
        id: &str,
        pass: &(usize, runner::Iteration),
    ) -> Result<(runner::Result, Vec<AssertionRule>, Response), String> {
        // An expired OAuth token first.
        let (request, ancestors, vars) = self.context(id, pass)?;
        if !request.mock.enabled
            && let Some(renewal) = token_renewal(&request, &ancestors, &vars)?
        {
            let (_flight, response) = self.net.send(oauth2::token_request(&renewal.token_url, &renewal.form));
            let response = self.net.wait(response).ok_or("The token request was cancelled.")?;
            let environment = self.env.as_ref().map(|e| e.id.clone());
            let token = read_token(&response, environment.as_deref(), renewal.previous.as_ref())
                .map_err(|e| format!("Couldn't renew the expired OAuth 2.0 token: {e}"))?;
            self.store_token(renewal.owner, token);
        }

        // The pre-request script.
        let (request, ancestors, mut vars) = self.context(id, pass)?;
        let mut unkept: Vec<String> = Vec::new();
        let mut script_headers = Vec::new();
        let script = &request.pre_request_script;
        if script.enabled && !script.source.trim().is_empty() {
            let context = pre_script_context(&request, &ancestors, &vars)?;
            let outcome = script::run_pre(&script.source, &context);
            if let Some(e) = outcome.error {
                return Err(format!("The pre-request script failed, so nothing was sent: {e}"));
            }
            vars.extend(outcome.environment.iter().cloned());
            script_headers = outcome.headers;
            if !self.keep(&outcome.environment) {
                unkept.extend(outcome.environment.iter().map(|(k, _)| k.clone()));
            }
        }

        // The request.
        let mut prepared =
            resolve::prepare_with(&request, &ancestors, &vars, reqlo_core::now_ms()).map_err(|e| e.to_string())?;
        for (key, value) in script_headers {
            resolve::set_header(&mut prepared.headers, &key, value);
        }
        if !prepared.missing_host.is_empty() && !request.mock.enabled {
            let names = prepared.missing_host.iter().map(|n| format!("{{{{{n}}}}}")).collect::<Vec<_>>().join(", ");
            let where_ = match &self.env {
                Some(e) => format!("the “{}” environment", e.name),
                None => "any environment (none is selected)".into(),
            };
            return Err(format!("{names} isn't defined in {where_}, so the URL has no host."));
        }
        let (_flight, response) = match request.mock.enabled {
            true => self.net.mock(&request.mock, prepared.url.clone()),
            false => self.net.send(prepared.clone()),
        };
        let response = self.net.wait(response).ok_or("The request was cancelled.")?;
        let env = self.env.as_ref().map(|e| (e.id.clone(), e.name.clone()));
        let entry = history_entry(&request, &prepared, &response, &self.data.workspace.id, env);
        if let Err(e) = self.store.add_history(&entry) {
            eprintln!("reqlo: history not saved: {e}");
        }

        // Extracts and checks.
        if check::active_extracts(&request.extracts).next().is_some() {
            let json = check::JsonBody::read(response.content_type(), &response.body);
            if json != check::JsonBody::NotJson {
                let extracted = check::extract(&request.extracts, &json);
                if !self.keep(&extracted.values) {
                    unkept.extend(extracted.values.iter().map(|(k, _)| k.clone()));
                }
            }
        }
        let received = Received::of(&response);
        let mut result = runner::Result {
            error: response.error.clone(),
            status: received.status.filter(|s| *s > 0),
            status_text: response.status_text.clone(),
            ok: response.is_ok(),
            duration_ms: received.duration_ms,
            assertions: check::evaluate(&request.assertions, &received.observed()),
            ..runner::Result::default()
        };
        let script = &request.post_response_script;
        if script.enabled && !script.source.trim().is_empty() {
            let (context, answer) = post_script_context(&prepared, &vars, &response);
            let outcome = script::run_post(&script.source, &context, &answer);
            result.tests = outcome.tests;
            result.script_error = outcome.error.clone();
            if outcome.error.is_none() && !self.keep(&outcome.environment) {
                unkept.extend(outcome.environment.iter().map(|(k, _)| k.clone()));
            }
        }
        unkept.dedup();
        if !unkept.is_empty() {
            result.note = Some(format!(
                "{} {} kept: pick an environment with --env to keep what requests set.",
                unkept.join(", "),
                if unkept.len() == 1 { "wasn't" } else { "weren't" }
            ));
        }
        Ok((result, request.assertions.clone(), response))
    }
}

/// A release build on Windows has no console of its own: write to the one
/// it was started from.
#[cfg(windows)]
fn attach_console() {
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: no pointers; failing leaves things as they were.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn a_folder_in_the_repo_runs_without_the_app() {
        use reqlo_core::export::CollectionExport;
        use reqlo_core::model::Collection;
        let dir = std::env::temp_dir().join(format!("reqlo-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let collection = Collection { name: "Shop".into(), ..Collection::default() };
        let request = ApiRequest {
            name: "Ping".into(),
            url: "{{base}}/ping".into(),
            collection_id: Some(collection.id.clone()),
            ..ApiRequest::default()
        };
        let export = CollectionExport {
            schema: "reqlo.collection".into(),
            version: reqlo_core::export::SCHEMA_VERSION,
            exported_at: 0,
            collection,
            folders: Vec::new(),
            requests: vec![request],
        };
        for f in reqlo_core::git_export::files(&export) {
            let path = dir.join("api").join(&f.path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, f.content).unwrap();
        }
        std::fs::write(dir.join(".env.staging"), "base=http://localhost:9\n").unwrap();

        let mut o = parse(
            Command::Run,
            &args(&format!("{} --env-file {}", dir.join("api").display(), dir.join(".env.staging").display())),
        )
        .unwrap();
        let scratch = from_files(&mut o).unwrap().expect("a folder is read");
        let session = Session::open(&o).unwrap();
        assert_eq!(session.data.collections[0].name, "Shop");
        assert_eq!(session.data.requests[0].name, "Ping");
        let env = session.env.as_ref().expect("the file's environment is used");
        assert_eq!((env.name.as_str(), env.variables[0].value.as_str()), ("staging", "http://localhost:9"));
        let db = scratch.0.clone();
        drop(session);
        drop(scratch);
        assert!(!db.exists(), "the scratch database goes with the run");

        let mut o = parse(Command::Run, &args("Shop --env-file x.env")).unwrap();
        assert!(from_files(&mut o).is_err(), "--env-file needs a file or folder to run");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn options_are_read() {
        let o = parse(
            Command::Run,
            &args("Shop --folder Orders -e Staging --iterations 3 --delay=50 --bail --retries 2 --junit out.xml --html r.html"),
        )
        .unwrap();
        assert_eq!(o.target, "Shop");
        assert_eq!(o.folder.as_deref(), Some("Orders"));
        assert_eq!(o.env.as_deref(), Some("Staging"));
        assert_eq!(o.iterations, Some(3));
        assert_eq!(o.delay, 50);
        assert!(o.bail);
        assert_eq!(o.junit.as_deref(), Some("out.xml"));
        assert_eq!(o.html.as_deref(), Some("r.html"));
        assert_eq!(o.retries, 2);
    }

    #[test]
    fn bad_options_are_refused() {
        assert!(parse(Command::Run, &args("")).is_err());
        assert!(parse(Command::Run, &args("A B")).is_err());
        assert!(parse(Command::Run, &args("A --iterations 0")).is_err());
        assert!(parse(Command::Run, &args("A --env")).is_err());
        assert!(parse(Command::Run, &args("A --what")).is_err());
        assert!(parse(Command::Run, &args("A -n 2 -d rows.csv")).is_err());
    }

    #[test]
    fn send_takes_its_own_options() {
        let o = parse(Command::Send, &args("Login -c Shop -i -o out.json --var token=a=b")).unwrap();
        assert_eq!(o.target, "Login");
        assert_eq!(o.collection.as_deref(), Some("Shop"));
        assert!(o.include);
        assert_eq!(o.output.as_deref(), Some("out.json"));
        assert_eq!(o.vars, [("token".to_string(), "a=b".to_string())]);
        assert!(parse(Command::Send, &args("Login --bail")).is_err());
        assert!(parse(Command::Run, &args("Shop -i")).is_err());
        assert!(parse(Command::Run, &args("Shop --var =x")).is_err());
    }

    #[test]
    fn names_match_once_or_say_why_not() {
        let items = [("1", "Shop"), ("2", "Admin"), ("3", "admin")];
        let pick = |w: &str| find(&items, w, "collection", |i| i.0, |i| i.1).map(|i| i.0);
        assert_eq!(pick("shop"), Ok("1"));
        assert_eq!(pick("3"), Ok("3"));
        assert!(pick("Admin").unwrap_err().contains("use the id"));
        assert!(pick("Nope").unwrap_err().contains("“Shop”"));
    }
}
