use anyhow::{Result, anyhow, ensure};
use rquickjs::{CatchResultExt, Context, Ctx, Exception, Function, Promise, Runtime};
use std::{
    io::{self, Read, Write},
    process::Stdio,
};

// QuickJS has no Node environment, native modules, filesystem or service
// bindings. Both local callbacks inherit the worker's exact OS policy.
pub fn run(source: &str) -> Result<()> {
    let runtime = Runtime::new()?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    runtime.set_max_stack_size(512 * 1024);
    let context = Context::full(&runtime)?;
    context.with(|ctx| -> Result<()> {
        let globals = ctx.globals();
        for (name, callback) in [("bash", shell as fn(&str) -> Result<String>),
            ("patch", super::local::patch)] {
            let operation = Function::new(ctx.clone(), move |context: Ctx<'_>, input: String| {
                callback(&input).map_err(|e| Exception::throw_message(&context, &format!("{e:#}")))
            })?;
            globals.set(name, operation)?;
        }
        globals.set("writeLine", Function::new(ctx.clone(), |line: String| println!("{line}"))?)?;
        ctx.eval::<(), _>(r#"
            globalThis.print = (...items) => writeLine(items.map(x =>
                typeof x === 'string' ? x : JSON.stringify(x) ?? String(x)).join(' '));
            globalThis.console = { log: print, warn: print, error: print };
        "#)?;
        let code = format!("(async () => {{ 'use strict';\n{source}\n}})().then(value => {{ if (value !== undefined) print(value) }})");
        ctx.eval::<Promise, _>(code)
            .and_then(|promise| promise.finish::<()>())
            .catch(&ctx).map_err(|e| anyhow!("{e}"))
    })
}

fn shell(script: &str) -> Result<String> {
    const LIMIT: u64 = 1024 * 1024;
    ensure!(
        script.len() <= LIMIT as usize && !script.contains('\0'),
        "Invalid Bash command"
    );
    let (reader, writer) = io::pipe()?;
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
    reader.take(LIMIT + 1).read_to_end(&mut output)?;
    if output.len() > LIMIT as usize {
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("Code Mode command output exceeds 1 MiB. Use a Bash job for large logs.");
    }
    let status = child.wait()?;
    let output = String::from_utf8_lossy(&output);
    ensure!(status.success(), "Bash {status}\n{output}");
    Ok(output.into_owned())
}
