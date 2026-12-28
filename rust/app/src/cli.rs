//! The `download` commands of the Kotlin CLI (`desktop/app/.../cli/download`, Clikt + Mordant),
//! with the same arguments, texts and tables. Captured from the Kotlin build on 2026-12-09.
//!
//! Output rules taken from the Kotlin build:
//! - Lines are joined with `\n`; the last one ends with the platform line separator (Java
//!   `println`), `\r\n` on Windows.
//! - Piped output is 79 columns wide and in the Windows ANSI code page, so the table's box
//!   characters come out as `?`. The port writes ASCII when piped and turns other characters
//!   into `?`; non-ASCII letters of a code page are a known difference.
//! - On a terminal the table uses the box characters, the terminal width and colors (unless
//!   `NO_COLOR` is set). This mode was not captured from Kotlin.

use std::io::{IsTerminal, Write};

use crate::ipc::{AddRequest, AddResponse, Client, IdsRequest, ShownDownload};
use crate::paths::Paths;

pub const PROGRAM: &str = "AtlasDownloadManagerCli";

/// Whether the arguments are a CLI command rather than an app start.
pub fn wants_cli(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    match first.as_str() {
        "download" | "native-messaging" | "--version" | "-h" | "--help" => true,
        // `gui run` is the app itself.
        "gui" => !matches!(parse_gui(args), Ok(Gui::Run)),
        _ => false,
    }
}

const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };

const ROOT_USAGE: &str = "[<options>] <command> [<args>]...";
const ROOT_HELP: &str = "Options:
  --version   Show the version and exit
  -h, --help  Show this message and exit

Commands:
  gui               GUI options
  download          Commands related to downloads
  native-messaging";

const GUI_USAGE: &str = "gui [<options>] <command> [<args>]...";
const GUI_HELP: &str = "  GUI options

Options:
  -h, --help  Show this message and exit

Commands:
  run
  integration
  start-if-not-started
  exit";

const INTEGRATION_USAGE: &str = "gui integration\n    [<options>] <command> [<args>]...";
const INTEGRATION_HELP: &str = "Options:
  -h, --help  Show this message and exit

Commands:
  show  Show integration port and exit";

const ONLY_HELP: &str = "Options:
  -h, --help  Show this message and exit";

/// The commands of `Gui`.
#[derive(Debug, PartialEq)]
enum Gui {
    Run,
    ShowPort,
    StartIfNotStarted,
    Exit,
}

fn parse_gui(args: &[String]) -> Result<Gui, Parsed> {
    // args[0] is "gui".
    let subs = ["run", "integration", "start-if-not-started", "exit"];
    let (sub, rest) = group(&args[1..], GUI_USAGE, GUI_HELP, &subs)?;
    let (gui, name, body, flag, rest) = match sub {
        "run" => (
            Gui::Run,
            "run",
            "Options:\n  --background\n  -h, --help    Show this message and exit".to_string(),
            "--background",
            rest,
        ),
        "integration" => {
            let (_, rest) = group(rest, INTEGRATION_USAGE, INTEGRATION_HELP, &["show"])?;
            let body = format!("  Show integration port and exit\n\n{ONLY_HELP}");
            (Gui::ShowPort, "integration show", body, "", rest)
        }
        "exit" => (Gui::Exit, "exit", ONLY_HELP.to_string(), "", rest),
        _ => (Gui::StartIfNotStarted, "start-if-not-started", ONLY_HELP.to_string(), "", rest),
    };
    let usage = format!("gui {name} [<options>]");
    for token in rest {
        if token == "-h" || token == "--help" {
            return Err(help(&usage, &body));
        }
        if token == flag {
            continue;
        }
        let name = option_name(token);
        return Err(if !flag.is_empty() && name == flag {
            error(&usage, &format!("option {name} does not take a value"))
        } else if token.starts_with('-') && token.len() > 1 {
            error(&usage, &format!("no such option {name}"))
        } else {
            error(&usage, &format!("got unexpected extra argument ({token})"))
        });
    }
    Ok(gui)
}

async fn run_gui(gui: Gui, paths: &Paths) -> i32 {
    let running = Client::running(&paths.config()).await;
    match gui {
        // `main` starts the app and does not come here.
        Gui::Run => {}
        Gui::ShowPort => {
            let unknown = crate::api_server::UNKNOWN_PORT;
            let port = match running {
                Some(app) => app.call("/integration-port", &()).await.map_or(unknown, |(_, p)| p),
                None => unknown,
            };
            print_out(&i32::to_string(&port));
        }
        Gui::Exit => {
            if let Some(app) = running {
                let _ = app.call::<(), bool>("/exit", &()).await;
            }
        }
        Gui::StartIfNotStarted => {
            if running.is_some() {
                print_out("AlreadyRunning");
            } else if let Err(e) = Client::connect(&paths.config()).await {
                print_err(&format!("we can't start the app: {e}"));
                return 1;
            } else {
                print_out("Started");
            }
        }
    }
    0
}

const DOWNLOAD_USAGE: &str = "download [<options>] <command> [<args>]...";
const DOWNLOAD_HELP: &str = "  Commands related to downloads

Options:
  -h, --help  Show this message and exit

Commands:
  add     Add new download
  show    Show download(s)
  remove  Remove download(s)
  pause   Pause download(s)
  resume  Resume download(s)";

const ADD_USAGE: &str = "download add [<options>] <command> [<args>]...";
const ADD_HELP: &str = "  Add new download

Options:
  -h, --help  Show this message and exit

Commands:
  http
  hls";

const NEW_HELP: &str = "Options:
  --folder=<path>
  --name=<text>
  --download-page=<text>
  --start                 also start the download
  --start-queue           also start the download queue
  --category=<int>
  --queue=<int>
  --link=<text>
  -h, --header=<value>
  --help                  Show this message and exit";

const SHOW_HELP: &str = "  Show download(s)

Options:
  --watch     Track the download progress
  -h, --help  Show this message and exit";

const PAUSE_HELP: &str = "  Pause download(s)

Options:
  -h, --help  Show this message and exit";

const RESUME_HELP: &str = "  Resume download(s)

Options:
  -h, --help  Show this message and exit";

const REMOVE_HELP: &str = "  Remove download(s)

Options:
  --remove-file
  -h, --help     Show this message and exit";

const NATIVE_USAGE: &str = "native-messaging\n    [<options>] <command> [<args>]...";
const NATIVE_HELP: &str = "Options:
  -h, --help  Show this message and exit

Commands:
  install    Installs the native messaging host manifest file
  uninstall  Uninstalls the native messaging host manifest file
  run        Native Messaging Host: Runs the native messaging host directly.
             This is intended for testing purposes only. Do not use it.";
const NATIVE_COMMANDS: [(&str, &str); 3] = [
    ("install", "Installs the native messaging host manifest file"),
    ("uninstall", "Uninstalls the native messaging host manifest file"),
    ("run", "Native Messaging Host: Runs the native messaging host directly. This is
  intended for testing purposes only. Do not use it."),
];

/// `NativeMessagingCommand`: the command to run.
fn parse_native(args: &[String]) -> Result<&str, Parsed> {
    // args[0] is "native-messaging".
    let (sub, rest) = group(&args[1..], NATIVE_USAGE, NATIVE_HELP, &NATIVE_COMMANDS.map(|(name, _)| name))?;
    let usage = format!("native-messaging {sub} [<options>]");
    let Some(first) = rest.first() else {
        return Ok(sub);
    };
    Err(if first == "-h" || first == "--help" {
        let text = NATIVE_COMMANDS.iter().find(|(name, _)| *name == sub).map_or("", |(_, text)| text);
        help(&usage, &format!("  {text}\n\nOptions:\n  -h, --help  Show this message and exit"))
    } else if first.starts_with('-') && first.len() > 1 {
        error(&usage, &format!("no such option {}", option_name(first)))
    } else {
        error(&usage, &format!("got unexpected extra argument ({first})"))
    })
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Add(Box<AddRequest>),
    Show { ids: Vec<i64>, watch: bool },
    Pause(Vec<i64>),
    Resume(Vec<i64>),
    Remove { ids: Vec<i64>, remove_file: bool },
}

impl PartialEq for AddRequest {
    fn eq(&self, o: &Self) -> bool {
        (&self.kind, &self.link, &self.headers, &self.folder, &self.name, self.start)
            == (&o.kind, &o.link, &o.headers, &o.folder, &o.name, o.start)
    }
}

/// What parsing gives: a command, a help text for stdout, or a usage error for stderr.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    Run(Command),
    Help(String),
    Error(String),
}

fn help(usage: &str, body: &str) -> Parsed {
    Parsed::Help(format!("Usage: {PROGRAM} {usage}\n\n{body}"))
}

fn error(usage: &str, message: &str) -> Parsed {
    Parsed::Error(format!("Usage: {PROGRAM} {usage}\n\nError: {message}"))
}

fn option_name(token: &str) -> &str {
    token.split_once('=').map_or(token, |(n, _)| n)
}

/// A command group: help with no arguments or `-h`, else one of `subs`.
fn group<'a>(args: &'a [String], usage: &str, body: &str, subs: &[&str]) -> Result<(&'a str, &'a [String]), Parsed> {
    let Some(first) = args.first() else {
        return Err(help(usage, body));
    };
    if first == "-h" || first == "--help" {
        return Err(help(usage, body));
    }
    if first.starts_with('-') && first.len() > 1 {
        return Err(error(usage, &format!("no such option {}", option_name(first))));
    }
    match subs.iter().find(|s| **s == first) {
        Some(_) => Ok((first.as_str(), &args[1..])),
        None => Err(error(usage, &format!("no such subcommand {first}"))),
    }
}

pub fn parse(args: &[String]) -> Parsed {
    // args[0] is "download".
    let (sub, rest) = match group(&args[1..], DOWNLOAD_USAGE, DOWNLOAD_HELP, &["add", "show", "remove", "pause", "resume"]) {
        Ok(v) => v,
        Err(p) => return p,
    };
    match sub {
        "add" => match group(rest, ADD_USAGE, ADD_HELP, &["http", "hls"]) {
            Ok((kind, rest)) => parse_new(kind, rest),
            Err(p) => p,
        },
        "show" => parse_ids("show", SHOW_HELP, rest, &["--watch"]).map_or_else(
            |p| p,
            |(ids, flags)| Parsed::Run(Command::Show { ids, watch: flags[0] }),
        ),
        "pause" => parse_ids("pause", PAUSE_HELP, rest, &[])
            .map_or_else(|p| p, |(ids, _)| Parsed::Run(Command::Pause(ids))),
        "resume" => parse_ids("resume", RESUME_HELP, rest, &[])
            .map_or_else(|p| p, |(ids, _)| Parsed::Run(Command::Resume(ids))),
        _ => parse_ids("remove", REMOVE_HELP, rest, &["--remove-file"]).map_or_else(
            |p| p,
            |(ids, flags)| {
                Parsed::Run(Command::Remove {
                    ids,
                    remove_file: flags[0],
                })
            },
        ),
    }
}

/// `show`, `pause`, `resume`, `remove`: `[<id>]...` (Clikt `.long().multiple()`) and flags.
fn parse_ids(name: &str, body: &str, args: &[String], flag_names: &[&str]) -> Result<(Vec<i64>, Vec<bool>), Parsed> {
    let usage = format!("download {name} [<options>] [<id>]...");
    let mut flags = vec![false; flag_names.len()];
    let mut words = Vec::new();
    let mut only_words = false;
    for token in args {
        if only_words {
            words.push(token);
            continue;
        }
        if token == "--" {
            only_words = true;
        } else if token == "-h" || token == "--help" {
            return Err(help(&usage, body));
        } else if token.starts_with('-') && token.len() > 1 {
            let name = option_name(token);
            match flag_names.iter().position(|f| *f == name) {
                Some(_) if name != token => {
                    return Err(error(&usage, &format!("option {name} does not take a value")));
                }
                Some(i) => flags[i] = true,
                None => return Err(error(&usage, &format!("no such option {name}"))),
            }
        } else {
            words.push(token);
        }
    }
    let mut ids = Vec::new();
    for w in words {
        match w.parse::<i64>() {
            Ok(id) => ids.push(id),
            Err(_) => {
                return Err(error(&usage, &format!("invalid value for <id>: {w} is not a valid integer")));
            }
        }
    }
    Ok((ids, flags))
}

/// `NewHttpDownload` / `NewHlsDownload` (`BaseNewDownload`).
fn parse_new(kind: &str, args: &[String]) -> Parsed {
    let usage = format!("download add {kind} [<options>]");
    const VALUED: [&str; 7] = ["--folder", "--name", "--download-page", "--category", "--queue", "--link", "--header"];
    let mut values: Vec<(String, String)> = Vec::new();
    let mut start = false;
    let mut start_queue = false;
    let mut extra: Vec<&String> = Vec::new();
    let mut only_words = false;
    let mut i = 0;
    while i < args.len() {
        let token = &args[i];
        i += 1;
        if only_words {
            extra.push(token);
            continue;
        }
        if token == "--" {
            only_words = true;
            continue;
        }
        if token == "--help" {
            return help(&usage, NEW_HELP);
        }
        if let Some(rest) = token.strip_prefix("-h").filter(|_| !token.starts_with("--")) {
            let value = if rest.is_empty() {
                match args.get(i) {
                    Some(v) => {
                        i += 1;
                        v.clone()
                    }
                    None => return error(&usage, "option -h requires a value"),
                }
            } else {
                rest.to_string()
            };
            values.push(("--header".to_string(), value));
            continue;
        }
        if token.starts_with('-') && token.len() > 1 {
            let (name, inline) = match token.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (token.as_str(), None),
            };
            if name == "--start" || name == "--start-queue" {
                if inline.is_some() {
                    return error(&usage, &format!("option {name} does not take a value"));
                }
                if name == "--start" {
                    start = true;
                } else {
                    start_queue = true;
                }
                continue;
            }
            if !VALUED.contains(&name) {
                return error(&usage, &format!("no such option {name}"));
            }
            let value = match inline {
                Some(v) => v,
                None => match args.get(i) {
                    Some(v) => {
                        i += 1;
                        v.clone()
                    }
                    None => return error(&usage, &format!("option {name} requires a value")),
                },
            };
            values.push((name.to_string(), value));
            continue;
        }
        extra.push(token);
    }
    if !extra.is_empty() {
        let list: Vec<&str> = extra.iter().map(|s| s.as_str()).collect();
        let message = if list.len() == 1 {
            format!("got unexpected extra argument ({})", list[0])
        } else {
            format!("got unexpected extra arguments ({})", list.join(" "))
        };
        return error(&usage, &message);
    }
    // The last value of a repeated option wins, as in Clikt.
    let last = |n: &str| values.iter().rev().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    for n in ["--category", "--queue"] {
        if let Some(v) = last(n)
            && v.parse::<i64>().is_err()
        {
            return error(&usage, &format!("invalid value for {n}: {v} is not a valid integer"));
        }
    }
    let folder = last("--folder");
    if let Some(f) = &folder
        && std::path::Path::new(f).is_file()
    {
        return error(&usage, &format!("invalid value for --folder: file \"{f}\" is a file."));
    }
    let mut headers = Vec::new();
    for (_, h) in values.iter().filter(|(k, _)| k == "--header") {
        // `it.split('=', ':')` then the first two parts.
        let parts: Vec<&str> = h.split(['=', ':']).collect();
        if parts.len() < 2 {
            return error(&usage, &format!("invalid value for --header: {h}"));
        }
        headers.push((parts[0].to_string(), parts[1].to_string()));
    }
    let Some(link) = last("--link") else {
        return error(&usage, "missing option --link");
    };
    // `--name` and `--download-page` validators return a Boolean that Clikt ignores.
    Parsed::Run(Command::Add(Box::new(AddRequest {
        kind: kind.to_string(),
        link,
        headers,
        folder,
        name: last("--name"),
        download_page: None,
        start,
        queue: last("--queue").and_then(|q| q.parse().ok()),
        start_queue,
        category: last("--category").and_then(|c| c.parse().ok()),
        length: None,
        duration: None,
        ..AddRequest::default()
    })))
}

/// A stream as Mordant sees it: a terminal (box characters, its width, colors) or not.
struct Stream {
    terminal: bool,
    color: bool,
}

impl Stream {
    fn stdout() -> Self {
        let terminal = std::io::stdout().is_terminal();
        Stream {
            terminal,
            color: terminal && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    fn stderr() -> Self {
        let terminal = std::io::stderr().is_terminal();
        Stream {
            terminal,
            color: terminal && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    /// Piped Kotlin output goes through the ANSI code page: what it cannot hold becomes `?`.
    fn encode(&self, text: &str) -> String {
        if self.terminal {
            text.to_string()
        } else {
            text.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect()
        }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[39m")
        } else {
            text.to_string()
        }
    }
}

fn print_out(text: &str) {
    let s = Stream::stdout();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "{}{LINE_END}", s.encode(text));
    let _ = out.flush();
}

fn print_err(text: &str) {
    let s = Stream::stderr();
    let mut err = std::io::stderr().lock();
    let _ = write!(err, "{}{LINE_END}", s.encode(text));
    let _ = err.flush();
}

/// The command to run, or the exit code after a help text or an error.
fn print_parsed(parsed: Parsed) -> Result<Command, i32> {
    match parsed {
        Parsed::Help(text) => {
            print_out(&text);
            Err(0)
        }
        Parsed::Error(text) => {
            print_err(&text);
            Err(1)
        }
        Parsed::Run(c) => Ok(c),
    }
}

/// Runs a CLI command and returns the exit code.
pub async fn run(args: &[String], paths: &Paths) -> i32 {
    let parsed = if args[0] == "--version" {
        Parsed::Help(format!("{PROGRAM} version {}", env!("CARGO_PKG_VERSION")))
    } else if args[0].starts_with('-') {
        help(ROOT_USAGE, ROOT_HELP)
    } else if args[0] == "gui" {
        match parse_gui(args) {
            Ok(gui) => return run_gui(gui, paths).await,
            Err(parsed) => parsed,
        }
    } else if args[0] == "native-messaging" {
        let done = match parse_native(args) {
            Ok("run") => return crate::native_messaging::run_host(paths).await,
            Ok("install") => crate::native_messaging::install(paths),
            Ok(_) => crate::native_messaging::uninstall(paths),
            Err(parsed) => return print_parsed(parsed).err().unwrap_or(0),
        };
        return match done {
            Ok(()) => 0,
            Err(e) => {
                print_err(&format!("Error: {e}"));
                1
            }
        };
    } else {
        parse(args)
    };
    let command = match print_parsed(parsed) {
        Ok(command) => command,
        Err(code) => return code,
    };
    let client = match Client::connect(&paths.config()).await {
        Ok(c) => c,
        Err(e) => {
            print_err(&format!("Error: {e}"));
            return 1;
        }
    };
    match execute(&client, command).await {
        Ok(()) => 0,
        Err(e) => {
            print_err(&format!("Error: {e}"));
            1
        }
    }
}

async fn execute(client: &Client, command: Command) -> Result<(), String> {
    match command {
        Command::Add(req) => {
            let (_, response): (u16, AddResponse) = client.call("/add", &req).await?;
            match (response.id, response.error) {
                (Some(id), _) => {
                    print_out(&id.to_string());
                    Ok(())
                }
                (None, e) => Err(e.unwrap_or_else(|| "unknown error".to_string())),
            }
        }
        Command::Show { ids, watch } => {
            if watch {
                return watch_downloads(client, ids).await;
            }
            let (_, shown): (u16, Vec<ShownDownload>) = client
                .call("/show", &IdsRequest { ids, remove_file: false })
                .await?;
            let s = Stream::stdout();
            if shown.is_empty() {
                print_out(&s.paint("33", "No downloads found."));
            } else {
                print_out(&show_table(&s, &shown));
            }
            Ok(())
        }
        Command::Pause(ids) => call_ids(client, "/pause", ids, false).await,
        Command::Resume(ids) => call_ids(client, "/resume", ids, false).await,
        Command::Remove { ids, remove_file } => call_ids(client, "/remove", ids, remove_file).await,
    }
}

async fn call_ids(client: &Client, path: &str, ids: Vec<i64>, remove_file: bool) -> Result<(), String> {
    let (_, ()): (u16, ()) = client.call(path, &IdsRequest { ids, remove_file }).await?;
    Ok(())
}

/// `show --watch`: Kotlin redraws a table with a `%` column on each change. The port prints
/// the table whenever it changes, until every download is finished or failed.
async fn watch_downloads(client: &Client, ids: Vec<i64>) -> Result<(), String> {
    let mut last = String::new();
    loop {
        let (_, shown): (u16, Vec<ShownDownload>) = client
            .call("/show", &IdsRequest { ids: ids.clone(), remove_file: false })
            .await?;
        let table = show_table(&Stream::stdout(), &shown);
        if table != last {
            print_out(&table);
            last = table;
        }
        if shown.iter().all(|d| d.status == "Finished" || d.status == "Error") {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

fn show_table(s: &Stream, shown: &[ShownDownload]) -> String {
    let rows: Vec<Vec<Cell>> = shown
        .iter()
        .map(|d| {
            let color = match d.status.as_str() {
                "PreparingFile" | "Resuming" | "Downloading" => "36",
                "Retrying" | "Paused" => "33",
                "Finished" => "32",
                _ => "31",
            };
            vec![
                Cell::plain(d.id.to_string()),
                Cell::colored(&d.status, color),
                Cell::plain(d.name.clone()),
                Cell::colored(&d.folder, "36"),
            ]
        })
        .collect();
    let header = ["ID", "Status", "Name", "Folder"].map(|h| Cell::plain(h.to_string()));
    render_table(s, &header, &rows, terminal_width(s))
}

struct Cell {
    text: String,
    color: Option<&'static str>,
}

impl Cell {
    fn plain(text: String) -> Self {
        Cell { text, color: None }
    }

    fn colored(text: &str, color: &'static str) -> Self {
        Cell {
            text: text.to_string(),
            color: Some(color),
        }
    }
}

/// Mordant's width for a non-terminal, and the console width otherwise.
fn terminal_width(s: &Stream) -> usize {
    if !s.terminal {
        return 79;
    }
    console_width().unwrap_or(79)
}

#[cfg(windows)]
fn console_width() -> Option<usize> {
    use windows_sys::Win32::System::Console::{CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE};
    // SAFETY: plain Win32 calls with a zeroed out-structure owned by this frame.
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(handle, &mut info) == 0 {
            return None;
        }
        let width = info.srWindow.Right as i32 - info.srWindow.Left as i32 + 1;
        (width > 0).then_some(width as usize)
    }
}

#[cfg(not(windows))]
fn console_width() -> Option<usize> {
    std::env::var("COLUMNS").ok()?.parse().ok()
}

/// `TableImpl.distributeWidths`: each share rounded down, the rest one by one from the left.
fn distribute(weights: &[f32], total: usize) -> Vec<usize> {
    if total == 0 {
        return vec![0; weights.len()];
    }
    let sum: f64 = weights.iter().map(|w| *w as f64).sum();
    let mut widths: Vec<usize> = weights
        .iter()
        .map(|w| ((*w as f64) / sum * total as f64) as i32 as usize)
        .collect();
    let rest = total as i64 - widths.iter().sum::<usize>() as i64;
    for w in widths.iter_mut().take(rest.max(0) as usize) {
        *w += 1;
    }
    widths
}

/// A `table { header; body }` of Mordant with `BorderType.SQUARE`, padding 1, a line after
/// every row, and columns shared by their widest cell (`calculateColumnWidths`).
fn render_table(s: &Stream, header: &[Cell], rows: &[Vec<Cell>], width: usize) -> String {
    let columns = header.len();
    let natural: Vec<usize> = (0..columns)
        .map(|c| {
            std::iter::once(&header[c])
                .chain(rows.iter().map(|r| &r[c]))
                .map(|cell| cell.text.chars().count() + 2)
                .max()
                .unwrap_or(2)
        })
        .collect();
    let available = width.saturating_sub(columns + 1);
    let total: usize = natural.iter().sum();
    let widths = distribute(
        &natural.iter().map(|n| *n as f32).collect::<Vec<_>>(),
        total.min(available),
    );
    let (h, v) = if s.terminal { ('─', '│') } else { ('?', '?') };
    let rule = |l: char, m: char, r: char| {
        let mut line = String::new();
        line.push(if s.terminal { l } else { '?' });
        for (i, w) in widths.iter().enumerate() {
            if i > 0 {
                line.push(if s.terminal { m } else { '?' });
            }
            line.extend(std::iter::repeat_n(h, *w));
        }
        line.push(if s.terminal { r } else { '?' });
        line
    };
    let row = |cells: &[Cell]| {
        let mut line = String::new();
        line.push(v);
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                line.push(v);
            }
            let w = widths[i];
            let padded: String = format!(" {} ", cell.text)
                .chars()
                .chain(std::iter::repeat(' '))
                .take(w)
                .collect();
            // Color the text, not the padding.
            match cell.color {
                Some(code) if s.color && w > 1 => {
                    let inner: String = padded.chars().skip(1).collect();
                    let trimmed = inner.trim_end();
                    let pad = inner.chars().count() - trimmed.chars().count();
                    line.push(' ');
                    line.push_str(&s.paint(code, trimmed));
                    line.extend(std::iter::repeat_n(' ', pad));
                }
                _ => line.push_str(&padded),
            }
        }
        line.push(v);
        line
    };
    let mut lines = vec![rule('┌', '┬', '┐'), row(header)];
    for r in rows {
        lines.push(rule('├', '┼', '┤'));
        lines.push(row(r));
    }
    lines.push(rule('└', '┴', '┘'));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_string).collect()
    }

    fn piped() -> Stream {
        Stream {
            terminal: false,
            color: false,
        }
    }

    fn shown(id: u64, status: &str, name: &str, folder: &str) -> ShownDownload {
        ShownDownload {
            id,
            status: status.to_string(),
            name: name.to_string(),
            folder: folder.to_string(),
        }
    }

    const DIR: &str = r"C:\Users\Atlas\AppData\Local\Temp\claude\s\571907645413\scratchpad\dl";

    /// Column widths read from the Kotlin build's tables (`download show`, 2026-12-09).
    fn widths_of(table: &str) -> Vec<usize> {
        let line = table.lines().nth(1).unwrap();
        line.split('?').skip(1).take(4).map(|c| c.chars().count()).collect()
    }

    #[test]
    fn tables_match_the_kotlin_build() {
        let s = piped();
        let t = show_table(&s, &[shown(0, "Finished", "1048576", DIR)]);
        assert_eq!(widths_of(&t), vec![4, 8, 7, 55]);
        let t = show_table(
            &s,
            &[shown(1, "Finished", "307200", DIR), shown(2, "Paused", "1048576_1", DIR)],
        );
        assert_eq!(widths_of(&t), vec![4, 8, 8, 54]);
        let t = show_table(
            &s,
            &[
                shown(3, "Paused", "1048576", r"C:\Users\Atlas\Downloads\Atlas"),
                shown(4, "Finished", "index.m3u8", DIR),
            ],
        );
        assert_eq!(widths_of(&t), vec![4, 7, 9, 54]);
        // The exact text of the first Kotlin table.
        let t = show_table(&s, &[shown(0, "Finished", "1048576", DIR)]);
        let expected = [
            "?".repeat(79),
            "? ID ? Status ? Name  ? Folder                                                ?".to_string(),
            "?".repeat(79),
            r"? 0  ? Finishe? 104857? C:\Users\Atlas\AppData\Local\Temp\claude\s\57190764541?".to_string(),
            "?".repeat(79),
        ]
        .join("\n");
        assert_eq!(t, expected);
    }

    #[test]
    fn a_narrow_table_keeps_its_natural_widths() {
        let t = show_table(&piped(), &[shown(7, "Error", "a.bin", r"C:\d")]);
        assert_eq!(t.lines().nth(1).unwrap(), "? ID ? Status ? Name  ? Folder ?");
        assert_eq!(t.lines().nth(3).unwrap(), r"? 7  ? Error  ? a.bin ? C:\d   ?");
    }

    #[test]
    fn parses_like_clikt() {
        match parse(&args("download add http --link http://h/a --folder C:\\d --start")) {
            Parsed::Run(Command::Add(r)) => {
                assert_eq!(r.link, "http://h/a");
                assert_eq!(r.folder.as_deref(), Some("C:\\d"));
                assert!(r.start);
                assert_eq!(r.kind, "http");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            parse(&args("download show 1 2")),
            Parsed::Run(Command::Show {
                ids: vec![1, 2],
                watch: false
            })
        );
        assert_eq!(
            parse(&args("download add http")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download add http [<options>]\n\nError: missing option --link"
            ))
        );
        assert_eq!(
            parse(&args("download add http --link")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download add http [<options>]\n\nError: option --link requires a value"
            ))
        );
        assert_eq!(
            parse(&args("download add http --link x --bogus")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download add http [<options>]\n\nError: no such option --bogus"
            ))
        );
        assert_eq!(
            parse(&args("download frob")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download [<options>] <command> [<args>]...\n\nError: no such subcommand frob"
            ))
        );
        assert_eq!(
            parse(&args("download add ftp")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download add [<options>] <command> [<args>]...\n\nError: no such subcommand ftp"
            ))
        );
        assert_eq!(
            parse(&args("download show abc")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download show [<options>] [<id>]...\n\nError: invalid value for <id>: abc is not a valid integer"
            ))
        );
        assert_eq!(
            parse(&args("download show 1 --bogus")),
            Parsed::Error(format!(
                "Usage: {PROGRAM} download show [<options>] [<id>]...\n\nError: no such option --bogus"
            ))
        );
        assert_eq!(parse(&args("download pause")), Parsed::Run(Command::Pause(vec![])));
        match parse(&args("download add hls -h a=b -hc:d --link=x")) {
            Parsed::Run(Command::Add(r)) => {
                assert_eq!(r.headers, vec![("a".into(), "b".into()), ("c".into(), "d".into())]);
                assert_eq!(r.link, "x");
            }
            other => panic!("{other:?}"),
        }
    }

    /// Captured from the Kotlin build on 2026-12-22.
    #[test]
    fn native_messaging_parses_like_clikt() {
        let of = |s: &str| parse_native(&args(s)).map(str::to_string);
        for name in ["install", "uninstall", "run"] {
            assert_eq!(of(&format!("native-messaging {name}")), Ok(name.to_string()));
        }
        let start = format!("Usage: {PROGRAM} native-messaging");
        let group = format!("{start}\n    [<options>] <command> [<args>]...\n\n");
        assert_eq!(of("native-messaging"), Err(Parsed::Help(format!("{group}{NATIVE_HELP}"))));
        assert_eq!(
            of("native-messaging frob"),
            Err(Parsed::Error(format!("{group}Error: no such subcommand frob")))
        );
        assert_eq!(
            of("native-messaging install -h"),
            Err(Parsed::Help(format!(
                "{start} install [<options>]\n\n  Installs the native messaging host manifest file\n\nOptions:\n  -h, --help  Show this message and exit"
            )))
        );
        assert_eq!(
            of("native-messaging install x"),
            Err(Parsed::Error(format!("{start} install [<options>]\n\nError: got unexpected extra argument (x)")))
        );
        assert_eq!(
            of("native-messaging install --bogus"),
            Err(Parsed::Error(format!("{start} install [<options>]\n\nError: no such option --bogus")))
        );
    }

    /// Captured from the Kotlin build on 2026-12-22.
    #[test]
    fn gui_parses_like_clikt() {
        let of = |s: &str| parse_gui(&args(s));
        assert_eq!(of("gui run"), Ok(Gui::Run));
        assert_eq!(of("gui run --background"), Ok(Gui::Run));
        assert_eq!(of("gui integration show"), Ok(Gui::ShowPort));
        assert_eq!(of("gui start-if-not-started"), Ok(Gui::StartIfNotStarted));
        assert_eq!(of("gui exit"), Ok(Gui::Exit));
        let start = format!("Usage: {PROGRAM} gui");
        let group = format!("{start} [<options>] <command> [<args>]...\n\n");
        assert_eq!(of("gui"), Err(Parsed::Help(format!("{group}{GUI_HELP}"))));
        assert_eq!(of("gui frob"), Err(Parsed::Error(format!("{group}Error: no such subcommand frob"))));
        let group = format!("{start} integration\n    [<options>] <command> [<args>]...\n\n");
        assert_eq!(of("gui integration"), Err(Parsed::Help(format!("{group}{INTEGRATION_HELP}"))));
        assert_eq!(
            of("gui integration show -h"),
            Err(Parsed::Help(format!(
                "{start} integration show [<options>]\n\n  Show integration port and exit\n\nOptions:\n  -h, --help  Show this message and exit"
            )))
        );
        assert_eq!(
            of("gui run -h"),
            Err(Parsed::Help(format!(
                "{start} run [<options>]\n\nOptions:\n  --background\n  -h, --help    Show this message and exit"
            )))
        );
        assert_eq!(
            of("gui exit x"),
            Err(Parsed::Error(format!("{start} exit [<options>]\n\nError: got unexpected extra argument (x)")))
        );
        assert_eq!(
            of("gui exit --bogus"),
            Err(Parsed::Error(format!("{start} exit [<options>]\n\nError: no such option --bogus")))
        );
    }

    #[test]
    fn only_commands_are_for_the_cli() {
        for s in ["download", "native-messaging run", "gui", "gui exit", "gui run -h", "--version", "--help"] {
            assert!(wants_cli(&args(s)), "{s}");
        }
        for s in ["gui run", "gui run --background", "--background"] {
            assert!(!wants_cli(&args(s)), "{s}");
        }
        assert!(!wants_cli(&[]));
    }

    #[test]
    fn help_texts_match_the_kotlin_build() {
        let Parsed::Help(h) = parse(&args("download")) else { panic!() };
        assert_eq!(
            h,
            format!("Usage: {PROGRAM} download [<options>] <command> [<args>]...\n\n{DOWNLOAD_HELP}")
        );
        let Parsed::Help(h) = parse(&args("download add http --help")) else { panic!() };
        assert!(h.starts_with(&format!("Usage: {PROGRAM} download add http [<options>]\n\nOptions:\n  --folder=<path>")));
        let Parsed::Help(h) = parse(&args("download remove -h")) else { panic!() };
        assert!(h.ends_with("  --remove-file\n  -h, --help     Show this message and exit"));
    }
}
