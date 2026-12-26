//! One synchronous QuickJS call at a time, on a private socket for this job.
//! Script output and nested commands never share the protocol stream.
use anyhow::Result;
use serde_json::Value;
use std::{
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
    pin::Pin,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

pub struct ToolReply {
    pub operation_id: String,
    pub result: Result<Value>,
}

/// The service supplies the owner, revision, operation IDs and account bindings.
pub trait CodeTools: Send {
    /// Foreground scripts can return screen captures alongside their text.
    /// The caller resolves the selected IDs against this job's own captures.
    fn printed_snapshots(&mut self) -> Option<&mut Vec<String>> {
        None
    }

    /// A local bash() or patch() is about to run in this worker with this
    /// input. An error stops it. Pure JS and tool() callbacks never need a
    /// preimage of the caller's directory.
    fn before_local<'a>(
        &'a mut self,
        _name: &'a str,
        _input: &'a str,
        _cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn call<'a>(
        &'a mut self,
        name: String,
        args: Value,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = ToolReply> + Send + 'a>>;
}

pub(super) struct Bridge<'a> {
    socket: tokio::net::UnixStream,
    tools: &'a mut dyn CodeTools,
}

impl<'a> Bridge<'a> {
    pub fn connect(command: &mut Command, tools: &'a mut dyn CodeTools) -> Result<Self> {
        let (service, helper) = UnixStream::pair()?;
        service.set_nonblocking(true)?;
        let socket = tokio::net::UnixStream::from_std(service)?;
        command.arg(helper.as_raw_fd().to_string());
        // SAFETY: only fcntl runs after fork. The closure keeps the helper
        // endpoint alive through spawn and follows the normal descriptor seal.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(helper.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Self { socket, tools })
    }

    pub async fn serve(self, cancel: CancellationToken) -> io::Result<()> {
        let (reader, mut writer) = self.socket.into_split();
        let mut requests = BufReader::new(reader).lines();
        loop {
            let line = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                item = requests.next_line() => match item? {
                    Some(line) => line,
                    None => break,
                }
            };
            let mut response = if line.starts_with(r#"{"snapshots":"#) {
                let request: Value = serde_json::from_str(&line)?;
                if let Some(printed) = self.tools.printed_snapshots()
                    && let Some(ids) = request["snapshots"].as_array()
                {
                    printed.extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
                }
                b"true".to_vec()
            } else if line.starts_with(r#"{"local":"#) {
                let request: Value = serde_json::from_str(&line)?;
                let text = |index: usize| request["local"][index].as_str().unwrap_or_default();
                match self.tools.before_local(text(0), text(1), &cancel).await {
                    Ok(()) => serde_json::to_vec(&(true, ""))?,
                    Err(error) => serde_json::to_vec(&(false, error.to_string()))?,
                }
            } else {
                match serde_json::from_str::<(String, Value)>(&line) {
                    Ok((name, args)) => {
                        let images = name == "screen" && self.tools.printed_snapshots().is_some();
                        let reply = self.tools.call(name, args, &cancel).await;
                        match reply.result {
                            Ok(value) if images => {
                                serde_json::to_vec(&(true, value, reply.operation_id, true))?
                            }
                            Ok(value) => serde_json::to_vec(&(true, value, reply.operation_id))?,
                            Err(error) => {
                                serde_json::to_vec(&(false, error.to_string(), reply.operation_id))?
                            }
                        }
                    }
                    Err(error) => serde_json::to_vec(&(false, error.to_string()))?,
                }
            };
            response.push(b'\n');
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                written = writer.write_all(&response) => written?,
            }
        }
        Ok(())
    }
}
