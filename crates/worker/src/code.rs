use anyhow::{Result, anyhow, ensure};
use rquickjs::{CatchResultExt, Context, Ctx, Exception, Function, Promise, Runtime};
use std::{
    io::{self, Read, Write},
    process::Stdio,
};

// QuickJS and its nested Bash commands run in the same worker process group.
pub fn run(source: &str) -> Result<()> {
    let runtime = Runtime::new()?;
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
