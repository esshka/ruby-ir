//! Contracts shared by the worker, database and analysis. No project fixtures.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const IR_VERSION: u32 = 3;
pub const WIRE_VERSION: u32 = 3;

pub fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes.as_ref()))
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub struct Symbol(pub String);
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: usize,
}
impl Span {
    fn check(self, source: &str) -> Result<()> {
        ensure!(
            self.line > 0 && self.start <= self.end && source.get(self.start..self.end).is_some(),
            "invalid UTF-8 span"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Site {
    pub name: String,
    pub receiver: Option<String>,
    pub safe: bool,
    pub span: Span,
}
mod arena;
pub use arena::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Method {
    pub symbol: Symbol,
    pub span: Span,
    pub sites: Vec<Site>,
    pub arena: Arena,
    pub limitation: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Parsed {
    pub methods: Vec<Method>,
    /// Qualified names of classes, modules and assigned constants.
    pub constants: Vec<String>,
    pub diagnostics: Vec<String>,
}
impl Parsed {
    /// Keep the file in the snapshot, so its absence from answers has a reason.
    pub fn skipped(reason: &Rejected) -> Self {
        Self {
            methods: vec![],
            constants: vec![],
            diagnostics: vec![format!("{SKIPPED}{reason}")],
        }
    }
    pub fn validate(&self, src: &str) -> Result<()> {
        for m in &self.methods {
            m.validate()?;
            m.span.check(src)?;
            for c in &m.sites {
                c.span.check(src)?;
            }
            for e in &m.arena.exprs {
                e.span.check(src)?;
            }
        }
        Ok(())
    }
}
pub const SKIPPED: &str = "skipped: ";

/// One source cannot be lowered. The frontend can continue with other files.
#[derive(Debug)]
pub struct Rejected(pub String);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Rejected {}

#[derive(Debug, Serialize, Deserialize)]
pub struct Handshake {
    pub protocol: u32,
    pub ruby: String,
    pub prism: String,
}
#[derive(Serialize)]
pub struct Input<'a> {
    pub path: &'a str,
    pub text: &'a str,
}
pub trait Frontend {
    fn fingerprint(&self) -> &str;
    fn parse(&mut self, path: &str, text: &str) -> Result<Parsed>;
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Located {
    pub path: String,
    pub sha256: String,
    pub method: Method,
}
impl Located {
    pub fn key(&self) -> String {
        format!("{}@{}:{}", self.path, self.sha256, self.method.span.start)
    }
}
