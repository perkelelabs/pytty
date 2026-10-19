//! The client side, used by the `kukka` CLI.

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericFilePath, Stream};
use serde_json::Value;

use crate::protocol::{Command, PROTOCOL_VERSION, Request, Response};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("kukka is not running (no server at {path}): {source}")]
    NotRunning { path: PathBuf, source: io::Error },
    #[error("connection to kukka failed: {0}")]
    Io(#[from] io::Error),
    #[error("kukka sent an invalid response: {0}")]
    Protocol(String),
    /// The app refused the request.
    #[error("{0}")]
    Failed(String),
}

/// A connection to the running app.
pub struct Client {
    reader: BufReader<Stream>,
    next_id: u64,
}

impl Client {
    /// Connect to [`crate::socket_path`].
    pub fn connect() -> Result<Self, ClientError> {
        let path = crate::socket_path()
            .ok_or_else(|| ClientError::Io(io::Error::other("no home directory")))?;
        Self::connect_to(&path)
    }

    pub fn connect_to(path: &Path) -> Result<Self, ClientError> {
        let not_running = |source| ClientError::NotRunning {
            path: path.to_path_buf(),
            source,
        };
        let name = path
            .to_path_buf()
            .to_fs_name::<GenericFilePath>()
            .map_err(not_running)?;
        let stream = Stream::connect(name).map_err(not_running)?;
        Ok(Self {
            reader: BufReader::new(stream),
            next_id: 1,
        })
    }

    /// Send one command and wait for its result.
    pub fn call(&mut self, command: Command) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = Request {
            v: PROTOCOL_VERSION,
            id,
            command,
        };
        let mut line =
            serde_json::to_string(&request).map_err(|e| ClientError::Protocol(e.to_string()))?;
        line.push('\n');
        self.reader.get_mut().write_all(line.as_bytes())?;
        let mut answer = String::new();
        if self.reader.read_line(&mut answer)? == 0 {
            return Err(ClientError::Protocol("connection closed".into()));
        }
        let response: Response =
            serde_json::from_str(&answer).map_err(|e| ClientError::Protocol(e.to_string()))?;
        if response.id != id {
            return Err(ClientError::Protocol(format!(
                "answer to request {} instead of {id}",
                response.id
            )));
        }
        match (response.ok, response.result, response.error) {
            (true, result, _) => Ok(result.unwrap_or(Value::Null)),
            (false, _, error) => Err(ClientError::Failed(
                error.unwrap_or_else(|| "request failed".into()),
            )),
        }
    }
}
