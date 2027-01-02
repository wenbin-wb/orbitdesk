use std::io;
use std::sync::Arc;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::protocol::McpProcessor;

pub async fn serve_stdio<R, W>(
    processor: Arc<McpProcessor>,
    mut reader: R,
    mut writer: W,
) -> io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let limit = processor.config().max_request_bytes;
    loop {
        match read_limited_line(&mut reader, limit).await? {
            LineRead::Eof => break,
            LineRead::TooLarge => {
                let dispatch = processor.too_large_dispatch();
                if let Some(response) = dispatch.response {
                    write_message(&mut writer, &response).await?;
                }
            }
            LineRead::Line(line) => {
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let dispatch = processor.dispatch_bytes(&line).await;
                if let Some(response) = dispatch.response {
                    write_message(&mut writer, &response).await?;
                }
            }
        }
    }
    processor.shutdown().await;
    Ok(())
}

pub async fn serve_standard_stdio(processor: Arc<McpProcessor>) -> io::Result<()> {
    let reader = BufReader::new(tokio::io::stdin());
    let writer = tokio::io::stdout();
    serve_stdio(processor, reader, writer).await
}

async fn write_message<W: AsyncWrite + Unpin>(writer: &mut W, message: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    writer.write_all(&bytes).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

enum LineRead {
    Eof,
    Line(Vec<u8>),
    TooLarge,
}

async fn read_limited_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> io::Result<LineRead> {
    let mut line = Vec::new();
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return if line.is_empty() && !exceeded {
                Ok(LineRead::Eof)
            } else if exceeded {
                Ok(LineRead::TooLarge)
            } else {
                Ok(LineRead::Line(line))
            };
        }
        if let Some(newline) = available.iter().position(|byte| *byte == b'\n') {
            let content = &available[..newline];
            if !exceeded {
                if line.len().saturating_add(content.len()) > limit {
                    exceeded = true;
                } else {
                    line.extend_from_slice(content);
                }
            }
            reader.consume(newline + 1);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return if exceeded {
                Ok(LineRead::TooLarge)
            } else {
                Ok(LineRead::Line(line))
            };
        }
        let consumed = available.len();
        if !exceeded {
            if line.len().saturating_add(consumed) > limit {
                exceeded = true;
                line.clear();
            } else {
                line.extend_from_slice(available);
            }
        }
        reader.consume(consumed);
    }
}
