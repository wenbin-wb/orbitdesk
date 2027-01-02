use std::time::{Duration, Instant};

use orbit_transport::{DirectTcpIpConnector as _, SshConnection};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::browser::browser_runtime;
use crate::{NativeRuntime, RuntimeError};

pub const MAX_AI_TOOL_COMMAND_BYTES: usize = 256 * 1024;
pub const MAX_AI_TOOL_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_AI_TOOL_TIMEOUT_SECS: u64 = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiToolCommandOutput {
    pub exit_status: Option<u32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub duration_ms: u64,
}

impl NativeRuntime {
    pub async fn run_ai_tool_command(
        &self,
        machine_id: &str,
        command: &str,
        timeout_secs: u64,
        max_output_bytes: usize,
        cancel: CancellationToken,
    ) -> Result<AiToolCommandOutput, RuntimeError> {
        validate_ai_tool_command(command)?;
        if !(1..=MAX_AI_TOOL_TIMEOUT_SECS).contains(&timeout_secs) {
            return Err(RuntimeError::InvalidArgument(format!(
                "AI 工具超时必须在 1 到 {MAX_AI_TOOL_TIMEOUT_SECS} 秒之间"
            )));
        }
        if !(256..=MAX_AI_TOOL_OUTPUT_BYTES).contains(&max_output_bytes) {
            return Err(RuntimeError::InvalidArgument(format!(
                "AI 工具输出上限必须在 256 到 {MAX_AI_TOOL_OUTPUT_BYTES} 字节之间"
            )));
        }

        let started = Instant::now();
        let deadline = started + Duration::from_secs(timeout_secs);
        let machine = self.machine_for(machine_id).await?;
        let config = self.resolved_ssh_config(&machine).await?;

        let connection = match timeout(
            remaining(deadline)?,
            SshConnection::connect(&config, cancel.clone()),
        )
        .await
        {
            Ok(result) => result?,
            Err(_) => {
                cancel.cancel();
                return Err(RuntimeError::InvalidArgument("AI 工具连接超时".to_owned()));
            }
        };
        let result = timeout(
            remaining(deadline)?,
            connection.run_command(command, cancel.clone(), max_output_bytes),
        )
        .await;
        if result.is_err() {
            cancel.cancel();
        }
        let _ = connection.close().await;
        let output = match result {
            Ok(result) => result?,
            Err(_) => {
                return Err(RuntimeError::InvalidArgument(
                    "AI 工具命令执行超时".to_owned(),
                ));
            }
        };
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        Ok(AiToolCommandOutput {
            exit_status: output.exit_status,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            stdout_truncated: output.stdout_truncated,
            stderr_truncated: output.stderr_truncated,
            duration_ms,
        })
    }

    pub fn run_ai_tool_command_blocking(
        &self,
        machine_id: &str,
        command: &str,
        timeout_secs: u64,
        max_output_bytes: usize,
        cancel: CancellationToken,
    ) -> Result<AiToolCommandOutput, RuntimeError> {
        browser_runtime()?.block_on(self.run_ai_tool_command(
            machine_id,
            command,
            timeout_secs,
            max_output_bytes,
            cancel,
        ))
    }
}

fn remaining(deadline: Instant) -> Result<Duration, RuntimeError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err(RuntimeError::InvalidArgument(
            "AI 工具命令执行超时".to_owned(),
        ))
    } else {
        Ok(remaining)
    }
}

fn validate_ai_tool_command(command: &str) -> Result<(), RuntimeError> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(RuntimeError::InvalidArgument(
            "AI 工具命令不能为空".to_owned(),
        ));
    }
    if command.len() > MAX_AI_TOOL_COMMAND_BYTES {
        return Err(RuntimeError::InvalidArgument(format!(
            "AI 工具命令超过 {MAX_AI_TOOL_COMMAND_BYTES} 字节上限"
        )));
    }
    if command.contains('\0') {
        return Err(RuntimeError::InvalidArgument(
            "AI 工具命令不能包含 NUL 字符".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_and_output_bounds_are_enforced_before_connecting() {
        assert!(validate_ai_tool_command("").is_err());
        assert!(validate_ai_tool_command("   ").is_err());
        assert!(validate_ai_tool_command("printf ok\0").is_err());
        assert!(validate_ai_tool_command(&"a".repeat(MAX_AI_TOOL_COMMAND_BYTES + 1)).is_err());
        assert!(validate_ai_tool_command("printf ok").is_ok());
        assert!(remaining(Instant::now()).is_err());
    }
}
