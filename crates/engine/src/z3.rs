//! One local Z3 process per verification. The analysis library owns the
//! formula vocabulary; no Ruby text, paths or selectors enter the protocol.
use ir_analysis::design::verify::{Answer, Model, Solver};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

#[derive(Default)]
pub(super) struct Z3 {
    session: Option<Session>,
    transcript: Option<String>,
}
struct Session {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Session {
    fn request(&mut self, commands: &str) -> Result<String, String> {
        let input = self.child.stdin.as_mut().ok_or("solver_closed")?;
        writeln!(input, "{commands}\n(echo \"done\")").map_err(|_| "solver_write")?;
        input.flush().map_err(|_| "solver_write")?;
        let mut response = String::new();
        loop {
            let mut line = String::new();
            if self
                .output
                .read_line(&mut line)
                .map_err(|_| "solver_read")?
                == 0
            {
                return Err("solver_closed_or_timeout".into());
            }
            match line.trim() {
                "done" => return Ok(response.trim().to_string()),
                "timeout" => return Err("solver_timeout".into()),
                s if s.starts_with("(error") => return Err("solver_protocol_error".into()),
                _ => response.push_str(&line),
            }
            if response.len() > 1_000_000 {
                return Err("solver_output_budget".into());
            }
        }
    }
}

impl Z3 {
    pub fn new(export: bool) -> Self {
        Self {
            session: None,
            transcript: export.then(String::new),
        }
    }
    /// The replayable script, if export was requested and a query was sent.
    pub fn into_transcript(self) -> Option<String> {
        self.transcript.filter(|log| !log.is_empty())
    }
}
impl Solver for Z3 {
    fn label(&mut self, label: &str) {
        if let Some(log) = &mut self.transcript {
            log.push_str(&format!("; {label}\n"));
        }
    }
    fn load(&mut self, script: &str) -> Result<(), String> {
        if let Some(log) = &mut self.transcript {
            log.push_str(script);
        }
        let path = std::env::var_os("RUBY_IR_Z3").unwrap_or_else(|| "z3".into());
        let mut child = Command::new(path)
            .args(["-in", "-smt2", "-T:15"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "solver_unavailable")?;
        let output = BufReader::new(child.stdout.take().ok_or("solver_stdout")?);
        let mut session = Session { child, output };
        let reply = session.request(&format!("(set-option :timeout 1000)\n{script}"))?;
        if !reply.is_empty() {
            return Err("solver_setup_error".into());
        }
        self.session = Some(session);
        Ok(())
    }
    fn check(&mut self, formula: &str, names: &[String]) -> Result<Answer, String> {
        let session = self.session.as_mut().ok_or("solver_not_loaded")?;
        let status = session.request(&format!("(push 1)\n(assert {formula})\n(check-sat)"))?;
        if let Some(log) = &mut self.transcript {
            log.push_str(&format!(
                "(push 1)\n(assert {formula})\n(check-sat) ; {status}\n(pop 1)\n"
            ));
        }
        let answer = match status.as_str() {
            "unknown" => Answer::Unknown,
            "unsat" => Answer::Unsat,
            "sat" if names.is_empty() => Answer::Sat(Model::new()),
            "sat" => {
                let raw = session.request(&format!("(get-value ({}))", names.join(" ")))?;
                Answer::Sat(parse_values(&raw, names)?)
            }
            _ => return Err("unexpected_solver_status".into()),
        };
        session.request("(pop 1)")?;
        Ok(answer)
    }
}

// get-value is requested only for simple identifiers of sort Int or Bool.
fn parse_values(raw: &str, names: &[String]) -> Result<Model, String> {
    let text = raw.replace(['(', ')'], " ");
    let mut tokens = text.split_whitespace();
    let mut model = Model::new();
    for name in names {
        if tokens.next() != Some(name) {
            return Err("unexpected_model_key".into());
        }
        let token = tokens.next().ok_or("missing_model_value")?;
        let value = if token == "-" {
            format!("-{}", tokens.next().ok_or("invalid_integer")?)
        } else {
            token.into()
        };
        if !matches!(value.as_str(), "true" | "false") {
            let digits = value.strip_prefix('-').unwrap_or(&value);
            if digits.is_empty() || !digits.bytes().all(|x| x.is_ascii_digit()) {
                return Err("invalid_model_value".into());
            }
        }
        model.insert(name.clone(), value);
    }
    if tokens.next().is_some() {
        return Err("unexpected_model_suffix".into());
    }
    Ok(model)
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_and_boolean_model_values() {
        let names = ["v2".to_string(), "v8".to_string()];
        let m = parse_values("((v2 (- 3))\n (v8 false))", &names).unwrap();
        assert_eq!(m["v2"], "-3");
        assert_eq!(m["v8"], "false");
        assert!(parse_values("((v2 3) (v8 0.5))", &names).is_err());
    }
}
