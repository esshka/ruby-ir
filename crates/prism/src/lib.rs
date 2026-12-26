//! Batch Prism bridge. Only the adapter is embedded. Project Ruby is never executed.
use anyhow::{Context, Result, ensure};
use ir_core::{Frontend, Handshake, Input, Parsed, Rejected, WIRE_VERSION, digest};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
};
const WORKER: &str = concat!(include_str!("lower.rb"), "\n", include_str!("worker.rb"));
pub struct Prism {
    child: Child,
    reader: BufReader<ChildStdout>,
    fingerprint: String,
}
impl Prism {
    pub fn start() -> Result<Self> {
        let ruby = std::env::var_os("RUBY_IR_RUBY").unwrap_or_else(|| "ruby".into());
        let mut child = Command::new(ruby)
            // Without a locale Ruby reads stdin as US-ASCII and rejects UTF-8 source.
            .args(["-EUTF-8:UTF-8", "-e", WORKER])
            .env_remove("RUBYOPT")
            .env_remove("RUBYLIB")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("start Ruby with Prism")?;
        let reader = BufReader::new(child.stdout.take().context("worker stdout")?);
        let mut worker = Self {
            child,
            reader,
            fingerprint: String::new(),
        };
        let hello: Handshake = serde_json::from_str(&worker.line()?)?;
        ensure!(
            hello.protocol == WIRE_VERSION,
            "incompatible Prism protocol"
        );
        worker.fingerprint = format!(
            "ruby-{}:prism-{}:{}",
            hello.ruby,
            hello.prism,
            digest(WORKER)
        );
        Ok(worker)
    }
    fn line(&mut self) -> Result<String> {
        let mut s = String::new();
        ensure!(
            self.reader.read_line(&mut s)? > 0,
            "Prism worker exited; check ruby -rprism"
        );
        Ok(s)
    }
}
impl Frontend for Prism {
    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    fn parse(&mut self, path: &str, text: &str) -> Result<Parsed> {
        let mut s = serde_json::to_vec(&Input { path, text })?;
        s.push(b'\n');
        self.child
            .stdin
            .as_mut()
            .context("worker stdin")?
            .write_all(&s)?;
        let mut resp: serde_json::Value = serde_json::from_str(&self.line()?)?;
        if let Some(e) = resp.get("error") {
            let reason = e.as_str().unwrap_or("unknown error");
            return Err(Rejected(format!("Prism: {reason}")).into());
        }
        let parsed: Parsed = serde_json::from_value(resp["ok"].take())?;
        parsed.validate(text)?;
        Ok(parsed)
    }
}
impl Drop for Prism {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir_core::{ExprId, Op, ScopeId};

    #[test]
    fn invalid_edges_are_rejected_before_traversal() {
        let mut parser = Prism::start().unwrap();
        let m = parser
            .parse("a.rb", "def f(x); each { x }; end")
            .unwrap()
            .methods
            .remove(0);
        let mut bad = m.clone();
        bad.arena.scopes[0].body[0] = ExprId(usize::MAX);
        assert!(bad.validate().is_err());
        let mut bad = m.clone();
        bad.arena.scopes[1].parent = Some(ScopeId(1));
        assert!(bad.validate().is_err());
        let mut bad = m.clone();
        if let Op::Read { depth, .. } = &mut bad.arena.exprs[0].op {
            *depth = 0;
        }
        assert!(bad.validate().is_err());
        let mut bad = m;
        if let Op::Call { block, .. } = &mut bad.arena.exprs[2].op {
            *block = Some(ExprId(2));
        }
        assert!(bad.validate().is_err());
    }
}
