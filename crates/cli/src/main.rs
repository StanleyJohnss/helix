//! `helix` in a terminal. It starts tasks and reads their results through the
//! service. The service owns the task, so closing the terminal never stops it.
mod link;

use anyhow::{Context, Result, bail, ensure};
use link::{Link, Lost};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fmt::Write as _,
    io::{IsTerminal, Read, Write},
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};

const HELP: &str = "\
Start a Helix task from the terminal and print its answer.

  helix \"task\"               Run a task in the current folder
  helix -c CHAT \"message\"    Continue a chat
  helix wait CHAT            Wait for a chat's task and print its answer
  helix status [CHAT]        Show active chats, or one chat
  helix open [CHAT]          Open the app, or one of its chats

Options
  -b, --background           Print the chat ID and return at once
      --after-turn           With -c, queue until the current task finishes
  -f, --file PATH            Attach a file (up to 8 times)
  -C, --folder PATH          Use another folder
      --no-folder            Start a chat without a project folder
      --model MODEL          Use this model from your ChatGPT catalog
      --effort LEVEL         Use this reasoning effort
      --json                 Print JSON (before or after the command)
  --                         Treat everything after this as the task

Text piped to standard input is added to the task. A new folder becomes a
Helix project, and tasks edit a copy of it until you trust the folder in the
app. Ctrl-C stops waiting, not the task.

Exit codes: 0 finished, 1 failed or stopped, 2 wrong usage, 3 paused or needs
your answer.
";

#[derive(Debug, Default, PartialEq)]
struct Options {
    action: Action,
    words: Vec<String>,
    chat: Option<String>,
    background: bool,
    after_turn: bool,
    files: Vec<PathBuf>,
    folder: Option<PathBuf>,
    no_folder: bool,
    model: Option<String>,
    effort: Option<String>,
    json: bool,
}

#[derive(Debug, Default, PartialEq)]
enum Action {
    #[default]
    Task,
    Wait,
    Status,
    Open,
    Help,
}

fn parse(args: &[OsString]) -> Result<Options> {
    let mut options = Options::default();
    let mut args = args.iter();
    let mut first = true;
    while let Some(arg) = args.next() {
        let text = arg.to_str().context("Use UTF-8 arguments.")?;
        let mut value = || {
            args.next()
                .with_context(|| format!("{text} needs a value."))
        };
        let word = |value: &OsString| -> Result<String> {
            Ok(value.to_str().context("Use UTF-8 arguments.")?.to_owned())
        };
        match text {
            "-h" | "--help" => options.action = Action::Help,
            "-b" | "--background" => options.background = true,
            // Output format alone does not turn a command into a task.
            "--json" => {
                options.json = true;
                continue;
            }
            "--no-folder" => options.no_folder = true,
            "--after-turn" => options.after_turn = true,
            "-c" | "--chat" => options.chat = Some(word(value()?)?),
            "-f" | "--file" => options.files.push(value()?.into()),
            "-C" | "--folder" => options.folder = Some(value()?.into()),
            "--model" => options.model = Some(word(value()?)?),
            "--effort" => options.effort = Some(word(value()?)?),
            "--" => {
                for rest in args.by_ref() {
                    options.words.push(word(rest)?);
                }
            }
            // Only a bare first word is a command. After -- it is task text.
            "wait" | "status" | "open" | "help" if first => {
                options.action = match text {
                    "wait" => Action::Wait,
                    "status" => Action::Status,
                    "open" => Action::Open,
                    _ => Action::Help,
                }
            }
            _ if text.starts_with('-') && text.len() > 1 => {
                bail!("Unknown option {text}. Put -- before a task that starts with a dash.")
            }
            _ => options.words.push(text.to_owned()),
        }
        first = false;
    }
    if options.after_turn && options.action != Action::Help {
        ensure!(
            options.action == Action::Task && options.chat.is_some(),
            "Use --after-turn with -c CHAT and a message."
        );
    }
    if options.action == Action::Task {
        ensure!(
            options.chat.is_none() || (options.folder.is_none() && !options.no_folder),
            "A chat keeps its own folder. Remove -C or --no-folder."
        );
        ensure!(
            options.folder.is_none() || !options.no_folder,
            "Choose either -C or --no-folder."
        );
    } else if options.action != Action::Help {
        ensure!(
            options.words.len() <= 1
                && (options.action != Action::Wait || options.words.len() == 1),
            "Pass one chat ID."
        );
    }
    Ok(options)
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::exit(command(&args));
}

fn command(args: &[OsString]) -> i32 {
    // Reading `helix … | head` must not end in a panic.
    // SAFETY: called before any other thread exists.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let options = match parse(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("helix: {error}\nSee helix --help.");
            return 2;
        }
    };
    match run(&options) {
        Ok(code) => code,
        Err(error) => {
            if options.json {
                println!("{}", json!({"error":format!("{error:#}")}));
            } else {
                eprintln!("helix: {error:#}");
            }
            1
        }
    }
}

fn run(options: &Options) -> Result<i32> {
    if options.action == Action::Help {
        print!("{HELP}");
        return Ok(0);
    }
    let link = Link::new()?;
    let chat = options.words.first().map(String::as_str);
    match options.action {
        Action::Open => open(
            &link,
            chat.map(|id| find(&link, id)).transpose()?.as_deref(),
        ),
        Action::Status => status(&link, chat, options.json),
        Action::Wait => {
            let id = chat.context("Pass one chat ID.")?;
            // A full ID needs no lookup, so waiting can begin while the
            // service is away. Neither starts it.
            let thread = if uuid::Uuid::parse_str(id).is_ok() {
                id.to_lowercase()
            } else {
                let list = link
                    .read("snapshot", json!({"windowed":true,"draft":true}))
                    .context("Helix Service is not running. Open Helix first.")?;
                matching(&list, id)?
            };
            wait(&link, &thread, options.json)
        }
        _ => {
            let text = message(options)?;
            if text.trim().is_empty() && options.files.is_empty() {
                if options.chat.is_none() && std::io::stdin().is_terminal() {
                    return open(&link, None);
                }
                bail!("Write a task. See helix --help.");
            }
            let thread = start(&link, options, &text)?;
            if options.background {
                if options.json {
                    println!("{}", json!({"thread":thread}));
                } else {
                    println!("{thread}");
                }
                return Ok(0);
            }
            wait(&link, &thread, options.json)
        }
    }
}

fn message(options: &Options) -> Result<String> {
    let mut text = options.words.join(" ");
    let mut stdin = std::io::stdin();
    // Read a pipe or a file. A terminal, /dev/null or a closed descriptor
    // must not hold the task up.
    let mut meta = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat fills the buffer when it returns zero.
    let kind = unsafe {
        (libc::fstat(0, meta.as_mut_ptr()) == 0).then(|| meta.assume_init().st_mode & libc::S_IFMT)
    };
    let piped = matches!(kind, Some(libc::S_IFIFO | libc::S_IFSOCK | libc::S_IFREG));
    // Editors and scripts often leave an unused pipe open. A task that already
    // has its text does not wait for one.
    let mut ready = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid entry for the length of the call.
    if piped && !text.is_empty() && unsafe { libc::poll(&mut ready, 1, 3000) } == 0 {
        eprintln!("Nothing arrived on standard input. Starting without it.");
    } else if piped {
        let mut piped = String::new();
        stdin
            .by_ref()
            .take(256 * 1024 + 1)
            .read_to_string(&mut piped)
            .context("Pipe UTF-8 text, or attach the file with -f.")?;
        ensure!(
            piped.len() <= 256 * 1024,
            "The piped text exceeds 256 KiB. Attach it with -f."
        );
        if !piped.trim().is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&piped);
        }
    }
    Ok(text)
}

fn start(link: &Link, options: &Options, text: &str) -> Result<String> {
    ensure!(
        std::env::var_os("HELIX_SCRATCH").is_none(),
        "This shell belongs to a Helix task. Use its agent tool to delegate work."
    );
    let files = options
        .files
        .iter()
        .map(|file| {
            let path = file
                .canonicalize()
                .with_context(|| format!("Cannot open {}", file.display()))?;
            Ok(json!(path.to_str().context("Choose a UTF-8 path.")?))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut args = json!({"text":text,"files":files,"mode":"local"});
    for (key, value) in [("model", &options.model), ("effort", &options.effort)] {
        if let Some(value) = value {
            args[key] = json!(value);
        }
    }
    if let Some(chat) = &options.chat {
        let thread = find(link, chat)?;
        args["thread"] = json!(thread);
        let current = link.send("thread.result", json!({"thread":thread}))?;
        if live(&current["status"]) {
            args["delivery"] = json!(if options.after_turn {
                "after_turn"
            } else {
                "next_safe"
            });
            for key in ["run", "revision", "account"] {
                args[key] = current[key].clone();
            }
            link.send("followup.queue", args)?;
        } else {
            // Keep how the chat works, as its message field in the app does.
            let mut keep = vec![];
            if options.effort.is_none() {
                keep.push("mode");
                if options.model.is_none() {
                    keep.push("effort");
                }
            }
            if options.model.is_none() {
                keep.push("speed");
            }
            for key in keep {
                if !current[key].is_null() {
                    args[key] = current[key].clone();
                }
            }
            if args["mode"] == "persistent" {
                args.as_object_mut()
                    .context("Expected task options")?
                    .remove("effort");
            }
            link.send("send", args)?;
        }
        return Ok(thread);
    }
    let thread = uuid::Uuid::new_v4().to_string();
    args["thread"] = json!(thread);
    args["auto_title"] = json!(true);
    args["project"] = if options.no_folder {
        Value::Null
    } else {
        let folder = options.folder.as_deref().unwrap_or(Path::new("."));
        let (project, place) = project(link, folder)?;
        if let Some(place) = place {
            args["text"] = json!(format!("{text}\n\n({place})"));
        }
        project
    };
    link.send("chat.start", args).map_err(|error| {
        if error.is::<Lost>() {
            error.context(format!(
                "The task may have started. Try helix wait {thread}"
            ))
        } else {
            error
        }
    })?;
    Ok(thread)
}

/// The project that contains this folder, and where in it the command was
/// started unless that is its main folder. A new project starts at the root of
/// the repository, so that commands from its subfolders share one.
fn project(link: &Link, folder: &Path) -> Result<(Value, Option<String>)> {
    let folder = folder
        .canonicalize()
        .with_context(|| format!("Cannot open {}", folder.display()))?;
    let home = std::env::home_dir().and_then(|home| home.canonicalize().ok());
    // A home folder kept in Git holds every project, and is never one.
    let repository = folder
        .ancestors()
        .find(|path| path.join(".git").exists() && Some(*path) != home.as_deref());
    let snapshot = snapshot(link)?;
    let projects = snapshot["projects"].as_array().cloned().unwrap_or_default();
    let known = projects.iter().find_map(|project| {
        let main = Path::new(project["path"].as_str()?);
        let linked = project["folders"].as_array().into_iter().flatten();
        std::iter::once(main)
            .chain(linked.filter_map(Value::as_str).map(Path::new))
            .find(|path| folder.starts_with(path))
            .map(|path| (project, main, path))
    });
    if let Some((project, main, path)) = known {
        let name = project["name"].as_str().unwrap_or_default();
        // For example a worktree inside its repository. The task would work on
        // the outer folder and leave this one alone.
        ensure!(
            repository.is_none_or(|root| path.starts_with(root)),
            "This folder is a separate repository inside the project {name}, where the task would run. Use -C with the project folder, or --no-folder."
        );
        if project["copy"] == true {
            eprintln!(
                "Working in a copy of {name}. Apply its changes in Helix, or trust the folder there."
            );
        }
        let place = if path != main {
            Some(format!(
                "Started in the linked folder {}.",
                folder.display()
            ))
        } else if folder != main {
            let inner = folder.strip_prefix(main)?;
            Some(format!("Started in the subfolder {}.", inner.display()))
        } else {
            None
        };
        return Ok((project["id"].clone(), place));
    }
    let root = repository.unwrap_or(&folder);
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .context("Choose a project folder, or pass --no-folder.")?;
    let path = root.to_str().context("Choose a UTF-8 path.")?;
    let created = link.send("project.create", json!({"name":name,"path":path}))?;
    eprintln!(
        "Added the project {name}. Tasks work in a copy of it. Apply their changes in Helix, or trust the folder there."
    );
    let place = folder
        .strip_prefix(root)
        .ok()
        .filter(|inner| !inner.as_os_str().is_empty())
        .map(|inner| format!("Started in the subfolder {}.", inner.display()));
    Ok((created["id"].clone(), place))
}

fn snapshot(link: &Link) -> Result<Value> {
    link.send("snapshot", json!({"windowed":true,"draft":true}))
}

/// Accept the start of an ID, as printed by `helix status`.
fn find(link: &Link, id: &str) -> Result<String> {
    matching(&snapshot(link)?, id)
}

fn matching(snapshot: &Value, id: &str) -> Result<String> {
    let mut found = snapshot["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| thread["id"].as_str())
        .filter(|known| !id.is_empty() && known.starts_with(id));
    let first = found
        .next()
        .with_context(|| format!("No chat starts with {id}."))?;
    ensure!(
        first == id || found.next().is_none(),
        "Several chats start with {id}. Use more characters."
    );
    Ok(first.to_owned())
}

fn status(link: &Link, chat: Option<&str>, json: bool) -> Result<i32> {
    if let Some(chat) = chat {
        let result = link.send("thread.result", json!({"thread":find(link, chat)?}))?;
        return Ok(print(&result, json));
    }
    let snapshot = snapshot(link)?;
    let active: Vec<_> = snapshot["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|thread| live(&thread["status"]))
        .collect();
    if json {
        println!("{}", json!(active));
    } else if active.is_empty() {
        println!("No active tasks.");
    } else {
        let mut out = String::new();
        for thread in active {
            let id = thread["id"].as_str().unwrap_or_default();
            writeln!(
                out,
                "{}  {:<8} {}",
                &id[..id.len().min(8)],
                thread["status"].as_str().unwrap_or_default(),
                plain(thread["title"].as_str().unwrap_or_default())
            )?;
        }
        print!("{out}");
    }
    Ok(0)
}

fn live(status: &Value) -> bool {
    matches!(
        status.as_str(),
        Some("ready" | "running" | "waiting" | "paused")
    )
}

fn wait(link: &Link, thread: &str, json: bool) -> Result<i32> {
    let short = &thread[..thread.len().min(8)];
    if !json && std::io::stderr().is_terminal() {
        eprintln!("Chat {short}. Ctrl-C stops waiting, not the task.");
    }
    let program = identity();
    let mut lost: Option<Instant> = None;
    loop {
        match link.read("thread.result", json!({"thread":thread})) {
            Ok(result) => {
                lost = None;
                let asked = waiting_for_owner(&result);
                // A running task may go on while a question is open.
                if !live(&result["status"])
                    || result["status"] == "paused"
                    || (asked && result["status"] == "waiting")
                {
                    return Ok(print(&result, json));
                }
            }
            // Reading is safe to repeat while the service restarts.
            Err(error) if error.is::<Lost>() => {
                // An update moved this program away, and the new service only
                // answers the new one. Continue as that one.
                if identity() != program {
                    let mut next = Command::new(std::env::current_exe()?);
                    next.arg0("helix").args(["wait", thread]);
                    if json {
                        next.arg("--json");
                    }
                    return Err(next.exec()).context("Couldn't continue after the update.");
                }
                let since = *lost.get_or_insert_with(Instant::now);
                ensure!(
                    since.elapsed() < Duration::from_secs(60),
                    "Helix Service is not running. The task continues when it starts. Then try helix wait {short}."
                );
            }
            Err(error) => {
                return Err(
                    error.context(format!("Couldn't follow the task. Try helix wait {short}."))
                );
            }
        }
        sleep(Duration::from_millis(500));
    }
}

/// The file behind the path this command was started with.
fn identity() -> Option<(u64, u64)> {
    let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    Some((meta.dev(), meta.ino()))
}

fn waiting_for_owner(result: &Value) -> bool {
    result["questions"]
        .as_array()
        .is_some_and(|q| !q.is_empty())
}

fn print(result: &Value, json: bool) -> i32 {
    let status = result["status"].as_str().unwrap_or_default();
    let questions: Vec<_> = result["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let asked = waiting_for_owner(result);
    let code = match status {
        "failed" | "cancelled" => 1,
        "completed" | "idle" => 0,
        "paused" => 3,
        _ if asked => 3,
        _ => 0,
    };
    if json {
        println!("{result}");
        return code;
    }
    if let Some(text) = result["text"].as_str().filter(|text| !text.is_empty()) {
        // Escape sequences in an answer must not reach the terminal.
        println!("{}", plain(text));
    }
    if status != "completed" {
        let id = result["thread"].as_str().unwrap_or_default();
        let id = &id[..id.len().min(8)];
        let _ = std::io::stdout().flush();
        eprintln!("Task {status}.");
        for message in result["followups"].as_array().into_iter().flatten() {
            let label = match message["status"].as_str() {
                Some("accepted") => "Steering Astra…",
                Some("steering") => "Sending to Astra…",
                _ if message["delivery"] == "after_turn" => "After this task",
                _ => "Waiting for next step…",
            };
            eprintln!("Follow-up · {label}");
        }
        if let Some(error) = result["error"].as_str() {
            eprintln!("{}", plain(error));
        }
        for question in &questions {
            eprintln!("? {}", plain(question));
        }
        if asked {
            eprintln!("Answer in Helix: helix open {id}");
        }
    }
    code
}

fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn open(link: &Link, thread: Option<&str>) -> Result<i32> {
    let mut command = Command::new("/usr/bin/open");
    command.arg("-a").arg(link.bundle()?);
    if let Some(thread) = thread {
        command.arg(format!("helix://chat/{thread}"));
    }
    ensure!(command.status()?.success(), "Couldn't open Helix.");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Result<Options> {
        parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn only_a_bare_first_word_is_a_command() -> Result<()> {
        assert_eq!(options(&["status"])?.action, Action::Status);
        let task = options(&["status of the build"])?;
        assert_eq!(task.action, Action::Task);
        assert_eq!(task.words, ["status of the build"]);
        let task = options(&["--", "status", "-b"])?;
        assert_eq!((task.action, task.background), (Action::Task, false));
        assert_eq!(task.words, ["status", "-b"]);
        let task = options(&["fix", "the", "wait", "-b", "--effort", "low"])?;
        assert_eq!(task.words, ["fix", "the", "wait"]);
        assert!(task.background && task.effort.as_deref() == Some("low"));
        Ok(())
    }

    #[test]
    fn json_does_not_turn_a_status_check_into_a_task() -> Result<()> {
        let status = options(&["--json", "status"])?;
        assert_eq!(status, options(&["status", "--json"])?);
        assert!(status.json && status.action == Action::Status);
        for args in [
            &["--json", "--", "status"][..],
            &["--json", "-c", "chat", "status"],
            &["--json", "status of the build"],
        ] {
            assert_eq!(options(args)?.action, Action::Task);
        }
        Ok(())
    }

    #[test]
    fn unusable_combinations_are_refused_before_anything_starts() {
        for args in [
            &["--bogus", "task"][..],
            &["-f"],
            &["--after-turn", "task"],
            &["-c", "id", "-C", "/tmp", "task"],
            &["-C", "/tmp", "--no-folder", "task"],
            &["wait"],
            &["status", "one", "two"],
        ] {
            assert!(options(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn an_answer_cannot_control_the_terminal() {
        assert_eq!(plain("a\u{1b}[2J\tb\r\nc\u{9b}"), "a[2J\tb\nc");
    }
}
