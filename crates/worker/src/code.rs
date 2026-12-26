use anyhow::{Context as _, Result, anyhow, ensure};
use rquickjs::{
    CatchResultExt, Context, Ctx, Exception, Function, Promise, Runtime, function::MutFn,
};
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read, Write},
    os::{fd::FromRawFd, unix::net::UnixStream},
    process::Stdio,
    rc::Rc,
};

fn channel() -> Result<Option<BufReader<UnixStream>>> {
    let Some(fd) = std::env::args().nth(3) else {
        return Ok(None);
    };
    let fd = fd.parse::<i32>()?;
    ensure!(fd > 2, "Invalid Code Mode socket");
    // SAFETY: the supervisor hands this worker a dedicated socket. Restore
    // close-on-exec before any script can launch a shell.
    unsafe {
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Some(BufReader::new(UnixStream::from_raw_fd(fd))))
    }
}

fn call(socket: Option<&mut BufReader<UnixStream>>, request: &str) -> Result<String> {
    let socket = socket.context("Code Mode has no Helix service connection")?;
    ensure!(!request.contains('\n'), "Invalid tool request");
    socket.get_mut().write_all(request.as_bytes())?;
    socket.get_mut().write_all(b"\n")?;
    let mut response = String::new();
    ensure!(
        socket.read_line(&mut response)? > 0,
        "Helix tool disconnected"
    );
    Ok(response)
}

// QuickJS and its nested Bash commands run in the same worker process group.
pub fn run(source: &str) -> Result<()> {
    let socket = Rc::new(RefCell::new(channel()?));
    let runtime = Runtime::new()?;
    let context = Context::full(&runtime)?;
    context.with(|ctx| -> Result<()> {
        // SAFETY: the context owns a live runtime for this whole callback.
        // This is a disposable worker process. An Atomics.wait between page
        // observations cannot block the service, its input lock or Stop.
        unsafe {
            let runtime = rquickjs::qjs::JS_GetRuntime(ctx.as_raw().as_ptr());
            rquickjs::qjs::JS_SetCanBlock(runtime, true);
        }
        let globals = ctx.globals();
        for (name, callback) in [("bash", shell as fn(&str) -> Result<String>),
            ("patch", super::local::patch)] {
            let socket = socket.clone();
            let operation = Function::new(ctx.clone(), move |context: Ctx<'_>, input: String| {
                let execute = || -> Result<String> {
                    if let Some(socket) = socket.borrow_mut().as_mut() {
                        let request = serde_json::json!({"local":[name, input]});
                        let reply = call(Some(socket), &request.to_string())?;
                        let (ok,error): (bool,String) = serde_json::from_str(&reply)?;
                        ensure!(ok, "{error}");
                    }
                    callback(&input)
                };
                execute().map_err(|e| Exception::throw_message(&context, &format!("{e:#}")))
            })?;
            globals.set(name, operation)?;
        }
        let dispatch = Function::new(ctx.clone(), MutFn::new(move |context: Ctx<'_>, request: String| {
            call(socket.borrow_mut().as_mut(), &request).map_err(|e| Exception::throw_message(&context, &format!("{e:#}")))
        }))?;
        globals.set("dispatchTool", dispatch)?;
        // Output may hold half of a character, for example after slice().
        globals.set("writeLine", Function::new(ctx.clone(), |line: rquickjs::String<'_>| -> rquickjs::Result<()> {
            println!("{}", line.to_string_lossy()?);
            Ok(())
        })?)?;
        ctx.eval::<(), _>(r#"
            ((dispatch) => {
                let captures;
                function call(name, args) {
                    const [ok, result, operation_id, images] = JSON.parse(dispatch(JSON.stringify([name, args ?? {}])));
                    if (!ok) throw Object.assign(new Error(result), {operation_id});
                    if (images && result?.source_id && typeof result.image_base64 === "string") {
                        (captures ??= new WeakMap()).set(result, [result.source_id, result.image_base64]);
                    }
                    return {result, operation_id};
                }
                // Only print/return of the actual capture object selects an image.
                // Keep explicit JSON.stringify and access to the original bytes intact.
                globalThis.print = (...items) => {
                    const snapshots = [];
                    function output(key, value) {
                        if (key !== "image_base64") return value;
                        const capture = captures.get(this);
                        if (!capture || this.source_id !== capture[0] || value !== capture[1]) return value;
                        snapshots.push(capture[0]);
                        return undefined;
                    }
                    writeLine(items.map(x => typeof x === 'string' ? x :
                        JSON.stringify(x, captures && output) ?? String(x)).join(' '));
                    // A failed serialization (for example a cycle) emits nothing.
                    if (snapshots.length) dispatch(JSON.stringify({snapshots}));
                };
                globalThis.tool = (name, args = {}) => call(name, args).result;
                globalThis.screen = args => {
                    const {result, operation_id} = call("screen", args);
                    if (result?.ok === true && !result.outcome_unknown && result.executed !== false) return result;
                    const reason = result?.error ?? (result?.waiting_for === "interface"
                        ? "Waiting for the Helix interface. Recheck the target after reconnecting."
                        : "Action was not confirmed.");
                    const verify = result?.outcome_unknown
                        ? ` Outcome unknown for ${operation_id}. Verify the result before retrying.` : "";
                    throw Object.assign(new Error(`screen ${args?.action}: ${reason}${verify}`), {operation_id, result});
                };
            })(dispatchTool);
            delete globalThis.dispatchTool;
            globalThis.sleep = ms => {
                if (!Number.isFinite(ms) || ms < 0) throw new RangeError("Use a non-negative delay in milliseconds.");
                Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
            };
            globalThis.console = { log: print, warn: print, error: print };
        "#)?;
        let code = format!("(async () => {{ 'use strict';\n{source}\n}})().then(value => {{ if (value !== undefined) print(value) }})");
        ctx.eval::<Promise, _>(code)
            .and_then(|promise| promise.finish::<()>())
            .catch(&ctx).map_err(|e| anyhow!("{e}"))
    })
}

fn shell(script: &str) -> Result<String> {
    ensure!(!script.contains('\0'), "NUL in Bash command");
    let (mut reader, writer) = io::pipe()?;
    let mut child = super::bash()
        .stdin(Stdio::piped())
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(script.as_bytes())?;
        stdin.write_all(&[0])?;
    }
    let mut output = Vec::new();
    reader.read_to_end(&mut output)?;
    let status = child.wait()?;
    let output = String::from_utf8_lossy(&output);
    ensure!(status.success(), "Bash {status}\n{output}");
    Ok(output.into_owned())
}
