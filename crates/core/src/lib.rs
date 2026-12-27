//! Contracts shared by the worker, database and analysis. No project fixtures.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const IR_VERSION: u32 = 4;
pub const WIRE_VERSION: u32 = 4;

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
    /// Changes with the text of the definition, not with its position.
    pub digest: String,
    pub sites: Vec<Site>,
    pub arena: Arena,
    pub limitation: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MentionKind {
    Send,
    Symbol,
    String,
}
/// A name that no call site of a method holds, such as `after_commit :sync` in a class body.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Mention {
    pub kind: MentionKind,
    /// The enclosing method, class or module. `Object` at the top level.
    #[serde(rename = "in")]
    pub within: String,
    pub name: String,
    /// Receiver of the send, or of the call that takes the literal.
    pub receiver: Option<String>,
    /// The call that takes the literal as an argument.
    pub via: Option<String>,
    pub line: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Parsed {
    pub methods: Vec<Method>,
    /// Qualified names of classes, modules and assigned constants.
    pub constants: Vec<String>,
    pub mentions: Vec<Mention>,
    pub diagnostics: Vec<String>,
}
impl Parsed {
    /// Keep the file in the snapshot, so its absence from answers has a reason.
    pub fn skipped(reason: &Rejected) -> Self {
        Self {
            methods: vec![],
            constants: vec![],
            mentions: vec![],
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
