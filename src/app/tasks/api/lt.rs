//! Only lt contacts the broker and the tracker. Keep stdout binary.
use std::process::{Output, Stdio};

use async_process::Command;
use futures::{AsyncWriteExt, FutureExt, executor::block_on};

use super::*;

#[derive(Debug)]
pub(super) struct Incomplete;
impl fmt::Display for Incomplete {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("lt did not return a complete response")
    }
}

pub(super) struct Response {
    status: StatusCode,
    pub(super) body: Vec<u8>,
    retry_after: Option<Duration>,
}

impl Api {
    fn command(&self) -> Result<Command> {
        #[cfg(test)]
        {
            let address = self.fixture.context("tests have no tracker")?;
            let mut cmd = Command::new("python3");
            cmd.arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/tasks_lt.py"
            ))
            .arg(address.to_string())
            .env("LT_DB", "must be removed");
            Ok(cmd)
        }
        #[cfg(not(test))]
        Ok(Command::new("/usr/local/bin/lt"))
    }

    pub(super) fn call_lt(
        &self,
        method: &Method,
        route: &str,
        body: Option<&Value>,
    ) -> Result<Response> {
        let mut cmd = self.command()?;
        cmd.env_remove("LT_DB")
            .args([
                "--actor",
                "pi-desktop",
                "api",
                method.as_str(),
                route,
                "--status",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if body.is_some() {
            cmd.args(["--data", "-"]).stdin(Stdio::piped());
        }
        let child = cmd.spawn().context("start /usr/local/bin/lt")?;
        let output =
            block_on(exchange(child, body, Duration::from_secs(30))).context(Incomplete)?;
        Response::decode(output)
    }
}

async fn exchange(
    mut child: async_process::Child,
    body: Option<&Value>,
    limit: Duration,
) -> Result<Output> {
    let input = async move {
        if let (Some(mut stdin), Some(body)) = (child.stdin.take(), body) {
            stdin.write_all(&serde_json::to_vec(body)?).await?;
        }
        Ok(child.output().await?)
    };
    futures::select! {
        result = input.fuse() => result,
        _ = async_io::Timer::after(limit).fuse() => bail!("lt timed out after {limit:?}"),
    }
}

impl Response {
    pub(super) fn status(&self) -> StatusCode {
        self.status
    }

    fn decode(output: Output) -> Result<Self> {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let line = stderr.trim_end_matches(['\r', '\n']);
        let report = match output.status.code() {
            Some(0) => line.strip_prefix("HTTP "),
            Some(1) => line.strip_prefix("Error: HTTP "),
            Some(4) => return Err(anyhow::anyhow!("lt: {line}").context(Incomplete)),
            _ => bail!("lt {}: {line}", output.status),
        };
        let report = report.with_context(|| format!("lt: {line}"))?;
        let code = report
            .split([' ', ':'])
            .next()
            .context("missing lt status")?;
        let status = StatusCode::from_bytes(code.as_bytes()).context("invalid lt status")?;
        ensure!(
            status.is_success() == output.status.success(),
            "inconsistent lt status: {line}"
        );
        let (retry_after, body) = if status.is_success() {
            (None, output.stdout)
        } else {
            parse_error(report)
        };
        Ok(Self {
            status,
            body,
            retry_after,
        })
    }

    pub(super) fn retry_wait(&self, attempt: u32) -> Option<Duration> {
        if !matches!(self.status.as_u16(), 429 | 502 | 503 | 504) {
            return None;
        }
        let wait = self.retry_after.unwrap_or_else(|| backoff(attempt));
        (wait <= LONGEST_RETRY_AFTER).then_some(wait)
    }
}

fn parse_error(report: &str) -> (Option<Duration>, Vec<u8>) {
    let (reason, message) = report.split_once(": ").unwrap_or((report, ""));
    if reason.ends_with(" (Retry-After")
        && let Some((delay, message)) = message.split_once("): ")
    {
        return (retry_delay(delay), message.as_bytes().to_vec());
    }
    (None, message.as_bytes().to_vec())
}

fn retry_delay(delay: &str) -> Option<Duration> {
    if let Ok(seconds) = delay.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(delay).ok()?;
    Some(
        (date.to_utc() - chrono::Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_refusal_is_permanent_and_keeps_the_reason() {
        use std::os::unix::process::ExitStatusExt;
        let refusal = Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: vec![],
            stderr: b"Error: cannot read settings\nCaused by:\n    secret lt: not registered\n"
                .to_vec(),
        };
        let error = Response::decode(refusal).err().unwrap();
        assert!(!error.is::<Incomplete>());
        assert!(error.to_string().contains("secret lt: not registered"));
    }

    #[test]
    fn lt_deadline_stops_a_stalled_child() {
        let child = Command::new("sleep")
            .arg("10")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let error = block_on(exchange(child, None, Duration::from_millis(50))).unwrap_err();
        assert!(error.to_string().contains("timed out"));
    }

    #[test]
    fn lt_retry_after_limits_reads_and_preserves_multiline_errors() {
        let (delay, message) =
            parse_error("503 Service Unavailable (Retry-After: 6): busy: now\ntry later");
        assert_eq!(message, b"busy: now\ntry later");
        let mut response = Response {
            status: StatusCode::SERVICE_UNAVAILABLE,
            body: message,
            retry_after: delay,
        };
        assert_eq!(response.retry_wait(1), None);
        response.retry_after = retry_delay("2");
        assert_eq!(response.retry_wait(1), Some(Duration::from_secs(2)));
        assert_eq!(
            retry_delay("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(Duration::ZERO)
        );
    }
}
